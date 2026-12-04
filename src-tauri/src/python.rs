//! Finding and probing Python interpreters that can run miTEA-HiRes.
//!
//! GUI apps on macOS do not inherit the login shell's PATH, so we scan the
//! usual install locations (conda, pyenv, Homebrew, python.org, Windows `py`)
//! instead of relying on `python3` resolving.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::models::PythonEnv;

const PROBE: &str = r#"
import json, sys, os
out = {"version": "%d.%d.%d" % sys.version_info[:3], "executable": sys.executable, "cpu": os.cpu_count()}
try:
    from importlib.metadata import version
except Exception:
    version = None
for mod, key in (("numpy", "numpy"), ("pandas", "pandas")):
    try:
        out[key] = version(mod) if version else None
    except Exception:
        out[key] = None
try:
    import importlib.util
    spec = importlib.util.find_spec("mitea_hires")
    if spec and spec.origin:
        out["mitea_dir"] = os.path.dirname(spec.origin)
        try:
            out["mitea"] = version("mitea_hires") if version else "unknown"
        except Exception:
            out["mitea"] = "unknown"
except Exception as e:
    out["mitea_error"] = str(e)
try:
    import warnings
    warnings.simplefilter("ignore")
    import xlmhg.mhg_cython  # also fails if pkg_resources (setuptools<81) is missing
    out["xlmhg_c"] = True
except Exception:
    out["xlmhg_c"] = False
print("__MITEA_PROBE__" + json.dumps(out))
"#;

pub fn managed_venv_python(app_data: &Path) -> PathBuf {
    let venv = app_data.join("python-env");
    if cfg!(windows) { venv.join("Scripts").join("python.exe") } else { venv.join("bin").join("python") }
}

pub fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Environment for every Python child: unbuffered output, UTF-8 on Windows,
/// and no user site-packages leaking in from ~/.local.
pub fn python_env(cmd: &mut Command) {
    cmd.env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env("MPLBACKEND", "Agg")
        .env("PYTHONNOUSERSITE", "1");
    hide_console(cmd);
}

pub fn probe(python: &str, app_data: &Path) -> PythonEnv {
    let mut env = PythonEnv {
        path: python.to_string(),
        managed: Path::new(python) == managed_venv_python(app_data),
        ..Default::default()
    };
    let mut cmd = Command::new(python);
    cmd.arg("-c").arg(PROBE);
    python_env(&mut cmd);
    let out = match cmd.output() {
        Ok(o) => o,
        Err(err) => {
            env.error = Some(format!("cannot start: {err}"));
            return env;
        }
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(json) = stdout.lines().find_map(|l| l.strip_prefix("__MITEA_PROBE__")) else {
        env.error = Some(format!(
            "probe failed (exit {:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
        ));
        return env;
    };
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|x| x.to_string());
    env.version = s("version");
    env.mitea_version = s("mitea");
    env.mitea_dir = s("mitea_dir");
    env.numpy = s("numpy");
    env.pandas = s("pandas");
    env.xlmhg_compiled = v.get("xlmhg_c").and_then(|x| x.as_bool()).unwrap_or(false);
    env.cpu_count = v.get("cpu").and_then(|x| x.as_u64()).map(|x| x as u32);
    env.version_ok = env
        .version
        .as_deref()
        .and_then(|ver| {
            let mut it = ver.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
            Some((it.next()?, it.next()?))
        })
        .map(|(maj, min)| maj == 3 && (8..=10).contains(&min))
        .unwrap_or(false);
    env
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Candidate interpreter paths, most likely-useful first. Not probed yet.
pub fn candidates(app_data: &Path) -> Vec<String> {
    let mut out: Vec<PathBuf> = vec![managed_venv_python(app_data)];
    let exe = if cfg!(windows) { "python.exe" } else { "bin/python" };

    if let Some(h) = home() {
        for base in ["miniforge3", "mambaforge", "miniconda3", "anaconda3", "opt/anaconda3", "opt/miniconda3", ".conda"] {
            let root = h.join(base);
            out.push(root.join(exe));
            if let Ok(rd) = std::fs::read_dir(root.join("envs")) {
                for e in rd.flatten() {
                    out.push(e.path().join(exe));
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(h.join(".pyenv/versions")) {
            for e in rd.flatten() {
                out.push(e.path().join("bin/python"));
            }
        }
        if cfg!(windows) {
            if let Ok(rd) = std::fs::read_dir(h.join("AppData/Local/Programs/Python")) {
                for e in rd.flatten() {
                    out.push(e.path().join("python.exe"));
                }
            }
        }
    }
    if !cfg!(windows) {
        for v in ["3.11", "3.10", "3.9", "3.8"] {
            out.push(PathBuf::from(format!("/opt/homebrew/bin/python{v}")));
            out.push(PathBuf::from(format!("/usr/local/bin/python{v}")));
            out.push(PathBuf::from(format!("/Library/Frameworks/Python.framework/Versions/{v}/bin/python3")));
        }
        out.push(PathBuf::from("/opt/homebrew/bin/python3"));
        out.push(PathBuf::from("/usr/local/bin/python3"));
        out.push(PathBuf::from("/usr/bin/python3"));
    }
    // Whatever is on PATH (works when launched from a terminal / on Windows).
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["python3", "python", "python3.11", "python3.10", "python3.9"] {
                let p = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
                out.push(p);
            }
        }
    }

    let mut seen = std::collections::HashSet::new();
    out.into_iter()
        .filter(|p| p.is_file())
        // Windows Store alias stubs open the Store instead of running Python.
        .filter(|p| !p.to_string_lossy().contains("WindowsApps"))
        // Do not canonicalize: a venv's python is a symlink to its base interpreter,
        // but runs with different site-packages.
        .map(|p| p.to_string_lossy().to_string())
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

/// Rebuild xlmhg's C extension from its sdist. The sdist ships a C file generated by an
/// old Cython that no longer compiles against current CPython headers, and the pure-Python
/// fallback crashes inside miTEA-HiRes. Needs a C compiler (Xcode CLT / MSVC Build Tools).
pub const FIX_XLMHG: &str = r#"
import glob, os, subprocess, sys, tarfile, tempfile
pip = [sys.executable, "-m", "pip"]
try:
    from importlib.metadata import version
    ver = version("xlmhg")
except Exception:
    ver = "2.5.4"
def run(args):
    print("$ " + " ".join(args), flush=True)
    subprocess.check_call(args)
run(pip + ["install", "cython<3", "setuptools<81", "wheel"])
tmp = tempfile.mkdtemp(prefix="xlmhg-")
run(pip + ["download", "--no-deps", "--no-binary", ":all:", "xlmhg==" + ver, "-d", tmp])
tar = glob.glob(os.path.join(tmp, "xlmhg-*.tar.gz"))[0]
with tarfile.open(tar) as t:
    t.extractall(tmp)
src = [d for d in glob.glob(os.path.join(tmp, "xlmhg-*")) if os.path.isdir(d)][0]
stale = os.path.join(src, "xlmhg", "mhg_cython.c")
if os.path.exists(stale):
    os.remove(stale)
run(pip + ["install", "--no-deps", "--no-build-isolation", "--force-reinstall", src])
import importlib
importlib.invalidate_caches()
import xlmhg.mhg_cython
print("xlmhg C extension OK", flush=True)
"#;
