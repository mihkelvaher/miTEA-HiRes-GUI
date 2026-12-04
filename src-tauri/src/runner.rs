//! Running external commands: streaming output to the UI and to log files,
//! progress parsing, cancellation (whole process tree) and the run queue.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::models::*;
use crate::python::python_env;
use crate::store::{move_file, Store};
use crate::util::*;

#[derive(Default)]
pub struct Jobs {
    pub pids: Mutex<HashMap<String, u32>>,
    pub cancelled: Mutex<HashSet<String>>,
    /// (project_id, run_id) waiting to run. Runs execute one at a time because
    /// miTEA-HiRes already uses every CPU.
    pub queue: Mutex<VecDeque<(String, String)>>,
    pub wake: Condvar,
    /// Run taken off the queue by the worker, from the moment it is popped until it
    /// ends (it has no pid yet while its files are being prepared).
    pub current: Mutex<Option<String>>,
    /// Environment setup in progress (its job id). Setup and runs exclude each other:
    /// setup recreates the interpreter that runs use.
    pub setup: Mutex<Option<String>>,
}

impl Jobs {
    /// Ids of runs that are queued or executing right now.
    pub fn active_runs(&self) -> Vec<String> {
        let mut v: Vec<String> = self.queue.lock().unwrap().iter().map(|(_, r)| r.clone()).collect();
        v.extend(self.current.lock().unwrap().clone());
        v
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OutputEvent<'a> {
    job_id: &'a str,
    line: &'a str,
    stream: &'a str,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent<'a> {
    job_id: &'a str,
    percent: f64,
    label: &'a str,
}

/// Parse a tqdm line such as " 45%|████▌     | 318/706 [00:12<00:15, 25.3it/s]".
pub fn parse_tqdm(line: &str) -> Option<f64> {
    let i = line.find("%|")?;
    let num: String = line[..i].chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let num: String = num.chars().rev().collect();
    num.parse().ok()
}

pub fn log_command(app: &AppHandle, store: &Store, entry: &CommandEntry) {
    if let Ok(line) = serde_json::to_string(entry) {
        let _ = append_line(&store.command_log(entry.project_id.as_deref()), &line);
    }
    let _ = app.emit("command-log", entry);
}

/// Spawn `cmd`, stream stdout/stderr line by line (splitting tqdm `\r` updates),
/// write a timestamped log, and return the exit code (None if killed by signal).
pub fn run_streaming(app: &AppHandle, jobs: &Arc<Jobs>, job_id: &str, mut cmd: Command, log: &Path) -> Res<Option<i32>> {
    python_env(&mut cmd);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
    // Open the log before spawning: failing after the spawn would leave the process
    // running with nobody waiting for it.
    let log = Arc::new(Mutex::new(
        std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(e)?,
    ));
    let mut child = spawn_tracked(jobs, job_id, &mut cmd)?;
    let mut handles = vec![];
    for (stream, reader) in [
        ("stdout", Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>),
        ("stderr", Box::new(child.stderr.take().unwrap()) as Box<dyn Read + Send>),
    ] {
        let app = app.clone();
        let log = log.clone();
        let job = job_id.to_string();
        handles.push(thread::spawn(move || {
            let mut r = BufReader::new(reader);
            let mut buf = Vec::new();
            let mut byte = [0u8; 4096];
            let mut last_logged_pct = -10.0;
            let flush = |raw: &[u8], last: &mut f64| {
                let line = String::from_utf8_lossy(raw).trim_end().to_string();
                if line.is_empty() {
                    return;
                }
                if let Some(pct) = parse_tqdm(&line) {
                    let _ = app.emit("job-progress", ProgressEvent { job_id: &job, percent: pct, label: &line });
                    // Keep the log readable: one tqdm line per 5%.
                    if pct - *last < 5.0 && pct < 100.0 {
                        return;
                    }
                    *last = pct;
                }
                let _ = app.emit("job-output", OutputEvent { job_id: &job, line: &line, stream });
                use std::io::Write;
                let ts = chrono::Local::now().format("%H:%M:%S");
                let _ = writeln!(log.lock().unwrap(), "[{ts}] {line}");
            };
            loop {
                let n = match r.read(&mut byte) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                for &b in &byte[..n] {
                    if b == b'\n' || b == b'\r' {
                        flush(&buf, &mut last_logged_pct);
                        buf.clear();
                    } else {
                        buf.push(b);
                    }
                }
            }
            flush(&buf, &mut last_logged_pct);
        }));
    }
    let status = child.wait().map_err(e)?;
    for h in handles {
        let _ = h.join();
    }
    jobs.pids.lock().unwrap().remove(job_id);
    Ok(status.code())
}

/// Spawn `cmd` in its own process group and register its pid under `job_id`.
fn spawn_tracked(jobs: &Jobs, job_id: &str, cmd: &mut Command) -> Res<std::process::Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // so cancel can kill multiprocessing workers too
    }
    let child = cmd.spawn().map_err(|err| format!("failed to start: {err}"))?;
    jobs.pids.lock().unwrap().insert(job_id.to_string(), child.id());
    // A Stop that came in after the worker's last check but before the pid was known
    // found nothing to kill; honour it now. cancel_current sets the flag before it
    // looks up the pid, so at least one of the two sees the other.
    if jobs.cancelled.lock().unwrap().contains(job_id) {
        kill_tree(child.id());
    }
    Ok(child)
}

/// Stop the run the worker has taken off the queue, whether or not its process has
/// started yet. Returns false if `run_id` is not that run (already finished).
pub fn cancel_current(jobs: &Jobs, run_id: &str) -> bool {
    if jobs.current.lock().unwrap().as_deref() != Some(run_id) {
        return false;
    }
    jobs.cancelled.lock().unwrap().insert(run_id.to_string());
    let pid = jobs.pids.lock().unwrap().get(run_id).copied();
    if let Some(pid) = pid {
        kill_tree(pid);
    }
    true
}

/// Kill the whole process tree of a running job.
pub fn kill_tree(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
        let p = pid as i32;
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(5));
            libc::kill(-p, libc::SIGKILL);
        });
    }
    #[cfg(windows)]
    {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"]);
        crate::python::hide_console(&mut c);
        let _ = c.status();
    }
}

pub const ENTRY: &str = "import sys; sys.argv[0] = 'mitea-hires'; from mitea_hires.main import main; main()";

pub fn mitea_args(input: &InputSet, dataset_name: &str, results_path: &Path, p: &RunParams) -> Vec<String> {
    // `python -m mitea_hires.main` fails upstream (absl DuplicateFlagError: the package
    // __init__ imports main, then runpy executes it again as __main__). Call the
    // console-script entry point instead; works for every interpreter/venv layout.
    let mut a = vec![
        "-c".into(),
        ENTRY.into(),
        format!("--data_path={}", input.data_path),
        format!("--dataset_name={dataset_name}"),
        format!("--results_path={}", results_path.display()),
        format!("--species={}", p.species),
        format!("--miR_figures={}", p.mir_figures),
    ];
    let mut seen = HashSet::new();
    let mirs: Vec<&str> = p.mir_list.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && seen.insert(*s)).collect();
    if !mirs.is_empty() {
        a.push(format!("--miR_list={}", mirs.join(",")));
    }
    if input.summary.data_type == "spatial" {
        a.push(format!("--thresh={}", p.thresh));
        if let Some(f) = p.filter_spots {
            a.push(format!("--filter_spots={f}"));
        }
    } else {
        a.push(if p.preprocess { "--preprocess".into() } else { "--nopreprocess".into() });
        a.push(format!("--sample_size={}", p.sample_size));
        let pops: Vec<&str> = p.populations.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if pops.len() == 2 {
            a.push(format!("--populations={}", pops.join(",")));
        }
    }
    if let Some(c) = p.cpus {
        a.push(format!("--cpus={c}"));
    }
    if p.debug {
        a.push("--debug".into());
    }
    a
}

/// Translate common Python failures into something a non-programmer can act on.
pub fn error_hint(log: &Path, exit: Option<i32>) -> Option<String> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let tail: Vec<&str> = text.lines().rev().take(300).collect();
    let has = |s: &str| tail.iter().any(|l| l.contains(s));
    if let Some(l) = tail.iter().find(|l| l.contains("UsageError:")) {
        return Some(l.split("UsageError:").nth(1).unwrap_or(l).trim().to_string());
    }
    if let Some(l) = tail.iter().find(|l| l.contains("Flags parsing error:")) {
        return Some(format!(
            "miTEA-HiRes rejected a setting: {}",
            l.split("Flags parsing error:").nth(1).unwrap_or(l).trim()
        ));
    }
    if has("get_xlmhg_stat() takes") {
        return Some("xlmhg's C extension is missing. Settings → Python → “Install / update miTEA-HiRes” rebuilds it.".into());
    }
    if has("Cannot take a larger sample than population") {
        return Some("Sample size is larger than the number of cells in one of the files. Lower the sample size.".into());
    }
    if has("MemoryError") || matches!(exit, Some(137) | Some(-9)) || (exit.is_none() && cfg!(unix)) {
        return Some("The process ran out of memory or was killed. Try fewer cells (sample size), fewer CPUs, or a machine with more RAM.".into());
    }
    if has("ModuleNotFoundError") || has("No module named") {
        return Some("A Python package is missing. Re-install miTEA-HiRes from Settings → Python.".into());
    }
    if has("Problem loading spatial coordinates") {
        return Some("Tissue position file in 'spatial' was not recognised by miTEA-HiRes.".into());
    }
    if has("FileNotFoundError") || has("No such file or directory") {
        return Some("A required input file was not found. Check the file names in the input folder.".into());
    }
    if has("PermissionError") {
        return Some("Permission denied writing a file. Check the workspace / input folder is writable.".into());
    }
    if has("No space left on device") {
        return Some("Disk is full.".into());
    }
    tail.iter().find(|l| l.contains("Error") || l.contains("Exception")).map(|l| l.trim().to_string())
}

fn top_level_files(dir: &Path) -> HashSet<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default()
}

/// Re-inspect an input's folder after a run. The record is read again rather than
/// reusing the copy loaded when the run started: a rename made during a run that
/// took hours must not be undone. A removed input is not brought back.
fn refresh_input_summary(store: &Store, pid: &str, input_id: &str, data_dir: &Path) {
    if let Ok(mut input) = store.get_input(pid, input_id) {
        input.summary = crate::inspect::inspect(data_dir);
        let _ = store.save_input(pid, &input);
    }
}

/// Execute one queued run to completion.
pub fn execute_run(app: &AppHandle, jobs: &Arc<Jobs>, store: &Store, python: &str, pid: &str, rid: &str) {
    let Ok(mut run) = store.get_run(pid, rid) else { return };
    let Ok(input) = store.get_input(pid, &run.input_id) else {
        run.status = "failed".into();
        run.ended = Some(now());
        run.error_hint = Some("Input set no longer exists.".into());
        let _ = store.save_run(&run);
        let _ = app.emit("run-updated", &run);
        return;
    };
    // Cancelled between leaving the queue and starting the process.
    if jobs.cancelled.lock().unwrap().remove(&run.id) {
        run.status = "cancelled".into();
        run.ended = Some(now());
        let _ = store.save_run(&run);
        let _ = app.emit("run-updated", &run);
        return;
    }
    run.status = "running".into();
    run.started = Some(now());
    let _ = store.save_run(&run);
    let _ = app.emit("run-updated", &run);

    let mut entry = CommandEntry {
        id: run.id.clone(),
        project_id: Some(pid.into()),
        kind: "run".into(),
        label: format!("miTEA-HiRes · {} ({})", run.dataset_name, run.input_name),
        command: shell_join(python, &run.command),
        cwd: Some(store.project_dir(pid).to_string_lossy().into()),
        status: "running".into(),
        started: now(),
        ended: None,
        exit_code: None,
        log_file: Some(run.log_file.clone()),
    };
    log_command(app, store, &entry);

    let data_dir = PathBuf::from(&input.data_path);
    let before = top_level_files(&data_dir);
    let log = PathBuf::from(&run.log_file);
    let _ = append_line(&log, &format!("$ {}\n", entry.command));

    let mut cmd = Command::new(python);
    cmd.args(&run.command).current_dir(store.project_dir(pid));
    let result = run_streaming(app, jobs, &run.id, cmd, &log);

    let cancelled = jobs.cancelled.lock().unwrap().remove(&run.id);
    run.ended = Some(now());
    match result {
        Ok(code) => {
            run.exit_code = code;
            // A Stop that arrives just as the process exits cleanly does not undo a success.
            run.status = if code == Some(0) {
                "succeeded".into()
            } else if cancelled {
                "cancelled".into()
            } else {
                "failed".into()
            };
            if run.status == "failed" {
                run.error_hint = error_hint(&log, code);
            }
        }
        Err(err) => {
            run.status = "failed".into();
            run.error_hint = Some(err.clone());
            let _ = append_line(&log, &err);
        }
    }

    // miTEA-HiRes caches '<dataset>.pkl' inside data_path and silently prefers it on
    // later runs, ignoring new sample sizes. Move any new pkl into this run's outputs.
    for f in top_level_files(&data_dir).difference(&before) {
        if f.extension().map(|x| x == "pkl").unwrap_or(false) {
            let dst = PathBuf::from(&run.results_dir).join(f.file_name().unwrap());
            if move_file(f, &dst).is_ok() {
                let _ = append_line(&log, &format!("[gui] moved cached {} to run outputs", f.display()));
            }
        }
    }
    refresh_input_summary(store, pid, &input.id, &data_dir);

    let out_root = PathBuf::from(&run.results_dir);
    run.outputs = walk_files(&out_root)
        .into_iter()
        .map(|(p, _)| p.strip_prefix(&out_root).unwrap_or(&p).to_string_lossy().replace('\\', "/"))
        .collect();
    run.progress = if run.status == "succeeded" { Some(100.0) } else { run.progress };
    let _ = store.save_run(&run);
    let _ = app.emit("run-updated", &run);

    entry.status = run.status.clone();
    entry.ended = run.ended.clone();
    entry.exit_code = run.exit_code;
    log_command(app, store, &entry);
}

/// Background worker draining the run queue one run at a time.
pub fn spawn_worker<F>(app: AppHandle, jobs: Arc<Jobs>, ctx: F)
where
    F: Fn() -> (Store, Option<String>) + Send + 'static,
{
    thread::spawn(move || loop {
        let (pid, rid) = {
            let mut q = jobs.queue.lock().unwrap();
            while q.is_empty() {
                q = jobs.wake.wait(q).unwrap();
            }
            let next = q.pop_front().unwrap();
            *jobs.current.lock().unwrap() = Some(next.1.clone());
            next
        };
        let (store, python) = ctx();
        match python {
            Some(python) => execute_run(&app, &jobs, &store, &python, &pid, &rid),
            None => {
                if let Ok(mut run) = store.get_run(&pid, &rid) {
                    run.status = "failed".into();
                    run.error_hint = Some("No Python environment selected.".into());
                    run.ended = Some(now());
                    let _ = store.save_run(&run);
                    let _ = app.emit("run-updated", &run);
                }
            }
        }
        *jobs.current.lock().unwrap() = None;
        jobs.cancelled.lock().unwrap().remove(&rid);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn hints_from_real_upstream_errors() {
        let d = std::env::temp_dir().join(format!("mitea-hint-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("run.log");
        let hint = |text: &str, code: Option<i32>| {
            std::fs::write(&log, text).unwrap();
            super::error_hint(&log, code).unwrap_or_default()
        };
        // Lines as written by miTEA-HiRes 0.0.19 (captured by calling the CLI with bad input).
        assert_eq!(
            hint("[21:37:18] Traceback (most recent call last):\n[21:37:18] mitea_hires.utils.UsageError: species is homo_sapiens but some of the microRNAs in the list do not belong to humans.\n", Some(1)),
            "species is homo_sapiens but some of the microRNAs in the list do not belong to humans."
        );
        assert!(hint("[x] ValueError: Cannot take a larger sample than population when 'replace=False'\n", Some(1)).contains("Lower the sample size"));
        assert!(hint("FATAL Flags parsing error: flag --sample_size=abc: invalid literal for int() with base 10: 'abc'\n", Some(1))
            .contains("--sample_size=abc"));
        assert!(hint("", Some(137)).contains("out of memory"));
        assert_eq!(super::error_hint(&d.join("missing.log"), Some(1)), None);
    }

    #[cfg(unix)]
    #[test]
    fn stop_before_the_process_starts_is_honoured() {
        let jobs = super::Jobs::default();
        *jobs.current.lock().unwrap() = Some("r".into());
        // Stop arrives while the run is current but has no pid yet. It used to be
        // dropped: the process started anyway and ran to completion.
        assert!(super::cancel_current(&jobs, "r"));
        assert!(!super::cancel_current(&jobs, "other"));
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("30");
        let t = std::time::Instant::now();
        let mut child = super::spawn_tracked(&jobs, "r", &mut cmd).unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn rename_during_run_is_kept() {
        let d = std::env::temp_dir().join(format!("mitea-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let store = crate::store::Store::new(&d);
        store.ensure().unwrap();
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("a.txt"), "\tc1\ng\t1\n").unwrap();
        let input = crate::models::InputSet {
            id: "i".into(), name: "old".into(), original_paths: vec![], mode: "copied".into(),
            data_path: data.to_string_lossy().into(), added: String::new(),
            summary: crate::inspect::inspect(std::path::Path::new("/nonexistent")),
        };
        store.save_input("p", &input).unwrap();
        let mut renamed = input.clone();
        renamed.name = "new".into();
        store.save_input("p", &renamed).unwrap();
        super::refresh_input_summary(&store, "p", "i", &data);
        let got = store.get_input("p", "i").unwrap();
        assert_eq!(got.name, "new");
        assert_eq!(got.summary.format, "txt");
    }

    #[test]
    fn tqdm() {
        assert_eq!(super::parse_tqdm(" 45%|████▌     | 318/706 [00:12<00:15]"), Some(45.0));
        assert_eq!(super::parse_tqdm("100%|██████████| 706/706"), Some(100.0));
        assert_eq!(super::parse_tqdm("I1204 Using 8 cpus."), None);
    }
}

/// End-to-end check against a real Python with mitea-hires installed:
/// `MITEA_PYTHON=/path/to/python MITEA_DATA=/path/to/dataset cargo test e2e -- --ignored --nocapture`
#[cfg(test)]
mod e2e {
    use super::*;

    #[test]
    #[ignore]
    fn e2e_cli() {
        let py = std::env::var("MITEA_PYTHON").expect("MITEA_PYTHON");
        let data = PathBuf::from(std::env::var("MITEA_DATA").expect("MITEA_DATA"));
        let out = std::env::temp_dir().join(format!("mitea-e2e-{}", std::process::id()));
        let input = InputSet {
            id: "i".into(), name: "e2e".into(), original_paths: vec![], mode: "copied".into(),
            data_path: data.to_string_lossy().into(), added: now(), summary: crate::inspect::inspect(&data),
        };
        let mut p = RunParams::default();
        p.sample_size = 200;
        p.populations = vec!["CTRL".into(), "DIS".into()];
        p.mir_list = std::env::var("MITEA_MIRS").map(|s| s.split(',').map(String::from).collect()).unwrap_or_default();
        let env = crate::python::probe(&py, Path::new("/nonexistent"));
        let issues = crate::inspect::validate(&p, "e2e", Some(&input), Some(&env));
        for i in &issues { println!("{:?} [{}] {}", i.level, i.field, i.message); }
        assert!(!issues.iter().any(|i| i.level == Level::Error));
        let args = mitea_args(&input, "e2e", &out, &p);
        println!("$ {}", shell_join(&py, &args));
        let mut cmd = Command::new(&py);
        cmd.args(&args);
        python_env(&mut cmd);
        let st = cmd.status().unwrap();
        assert!(st.success());
        let files = walk_files(&out.join("e2e"));
        println!("{} output files, e.g. {:?}", files.len(), files.iter().take(5).collect::<Vec<_>>());
        assert!(files.iter().any(|(f, _)| f.extension().map(|x| x == "html").unwrap_or(false)));
    }
}
