use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;

pub type Res<T> = Result<T, String>;

pub fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

pub fn now() -> String {
    chrono::Local::now().to_rfc3339()
}

pub fn new_id() -> String {
    // Sortable, filesystem-safe: 20261204-153012-ab12cd
    let short = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), &short[..6])
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Res<T> {
    let s = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    serde_json::from_str(&s).map_err(|err| format!("{}: {err}", path.display()))
}

/// Write via temp file + rename so a crash never leaves half-written JSON.
/// Each call uses its own temp file: two threads saving the same record at once
/// (e.g. an input re-inspected by start_runs while the worker saves it) must not
/// write into, or rename away, each other's temp file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(e)?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let body = serde_json::to_string_pretty(value).map_err(e)?;
    if let Err(err) = fs::write(&tmp, body).and_then(|_| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e(err));
    }
    Ok(())
}

/// Append one line with a single write, so lines appended at the same time by several
/// threads (worker, setup, copies) cannot interleave inside one JSONL record.
pub fn append_line(path: &Path, line: &str) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(e)?;
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path).map_err(e)?;
    f.write_all(format!("{line}\n").as_bytes()).map_err(e)
}

/// Quote one argument for display as a POSIX / PowerShell-ish command line.
pub fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,@+%".contains(c));
    if safe {
        arg.to_string()
    } else if cfg!(windows) {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

pub fn shell_join(prog: &str, args: &[String]) -> String {
    std::iter::once(shell_quote(prog))
        .chain(args.iter().map(|a| shell_quote(a)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Turn a free-form name into a folder/file-safe slug.
pub fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { "untitled".into() } else { s.chars().take(60).collect() }
}

pub fn dir_size(path: &Path) -> u64 {
    walk_files(path).iter().map(|(_, s)| *s).sum()
}

/// Recursively list files (path, size). Symlinks are followed, but each real
/// directory is visited once, so symlink loops cannot make this run forever.
pub fn walk_files(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if !seen.insert(fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone())) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            let Ok(meta) = fs::metadata(&p) else { continue };
            if meta.is_dir() {
                stack.push(p);
            } else {
                out.push((p, meta.len()));
            }
        }
    }
    out.sort();
    out
}

/// Copy a folder recursively, skipping OS junk files. Symlinks are followed (the
/// data behind them is copied), but a directory that is already being copied
/// (a symlink loop) is skipped instead of recursing forever.
pub fn copy_dir(src: &Path, dst: &Path) -> Res<()> {
    copy_dir_inner(src, dst, &mut vec![])
}

fn copy_dir_inner(src: &Path, dst: &Path, stack: &mut Vec<PathBuf>) -> Res<()> {
    let real = fs::canonicalize(src).map_err(|err| format!("{}: {err}", src.display()))?;
    if stack.contains(&real) {
        return Ok(());
    }
    stack.push(real);
    fs::create_dir_all(dst).map_err(e)?;
    for ent in fs::read_dir(src).map_err(|err| format!("{}: {err}", src.display()))?.flatten() {
        let p = ent.path();
        let name = ent.file_name();
        if is_junk(&name.to_string_lossy()) {
            continue;
        }
        let target = dst.join(&name);
        if p.is_dir() {
            copy_dir_inner(&p, &target, stack)?;
        } else if p.is_file() {
            fs::copy(&p, &target).map_err(|err| format!("copy {}: {err}", p.display()))?;
        }
        // Anything else (broken symlink, socket, ...) is skipped.
    }
    stack.pop();
    Ok(())
}

/// OS metadata files that must never be treated as data.
pub fn is_junk(name: &str) -> bool {
    name == ".DS_Store" || name == "Thumbs.db" || name == "desktop.ini" || name.starts_with("._")
}

pub fn human_bytes(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", units[i])
}

/// Windows `canonicalize` returns verbatim `\\?\C:\...` paths, which Python's glob and
/// many tools mishandle. Drop the prefix for plain drive paths short enough not to need it
/// (as the `dunce` crate does); leave `\\?\UNC\...` and other forms alone.
pub fn simplify_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
        if drive && rest.len() < 260 && !rest.contains(r"\.\") && !rest.contains(r"\..\") {
            return PathBuf::from(rest);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    #[test]
    fn verbatim_drive_paths_are_simplified() {
        use super::simplify_path;
        use std::path::PathBuf;
        assert_eq!(simplify_path(PathBuf::from(r"\\?\C:\data\x")), PathBuf::from(r"C:\data\x"));
        assert_eq!(simplify_path(PathBuf::from(r"\\?\UNC\srv\share")), PathBuf::from(r"\\?\UNC\srv\share"));
        assert_eq!(simplify_path(PathBuf::from("/Users/a/b")), PathBuf::from("/Users/a/b"));
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(simplify_path(PathBuf::from(&long)), PathBuf::from(&long));
    }

    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mitea-gui-util-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_terminate() {
        let d = tmpdir("loop");
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/b/x.txt"), "hi").unwrap();
        // Two loops, which would grow exponentially without loop detection.
        std::os::unix::fs::symlink(&d, d.join("a/b/up")).unwrap();
        std::os::unix::fs::symlink(d.join("a"), d.join("a/b/up2")).unwrap();
        // Dangling link: skipped.
        std::os::unix::fs::symlink(d.join("nope"), d.join("a/dangling")).unwrap();
        let files = walk_files(&d);
        assert_eq!(files.len(), 1);
        let dst = tmpdir("loop-copy");
        copy_dir(&d, &dst.join("c")).unwrap();
        assert!(dst.join("c/a/b/x.txt").is_file());
        assert_eq!(walk_files(&dst).len(), 1);
    }

    #[test]
    fn concurrent_json_writes_and_appends() {
        let d = tmpdir("concurrent");
        let json = d.join("rec.json");
        let log = d.join("log.jsonl");
        let line = format!("{{\"pad\":\"{}\"}}", "x".repeat(2000));
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let (json, log, line) = (json.clone(), log.clone(), line.clone());
                std::thread::spawn(move || {
                    for i in 0..50 {
                        // A shared temp file made these fail ("No such file") or mix bodies.
                        write_json(&json, &vec![t * 1000 + i; 200]).unwrap();
                        append_line(&log, &line).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let v: Vec<u32> = read_json(&json).unwrap();
        assert_eq!(v.len(), 200);
        let text = fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 400);
        assert!(text.lines().all(|l| l == line));
        // No temp files left behind.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
    }

    #[test]
    fn copy_skips_junk() {
        let d = tmpdir("junk");
        fs::write(d.join(".DS_Store"), "x").unwrap();
        fs::write(d.join("._a.txt"), "x").unwrap();
        fs::write(d.join("a.txt"), "x").unwrap();
        let dst = tmpdir("junk-copy");
        copy_dir(&d, &dst.join("c")).unwrap();
        assert_eq!(walk_files(&dst.join("c")).len(), 1);
    }
}
