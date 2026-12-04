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
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(e)?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(value).map_err(e)?;
    fs::write(&tmp, body).map_err(e)?;
    fs::rename(&tmp, path).map_err(e)
}

pub fn append_line(path: &Path, line: &str) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(e)?;
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path).map_err(e)?;
    writeln!(f, "{line}").map_err(e)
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

/// Recursively list files (path, size). Symlinks are followed only for files.
pub fn walk_files(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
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

pub fn copy_dir(src: &Path, dst: &Path) -> Res<()> {
    fs::create_dir_all(dst).map_err(e)?;
    for ent in fs::read_dir(src).map_err(e)?.flatten() {
        let p = ent.path();
        let name = ent.file_name();
        if is_junk(&name.to_string_lossy()) {
            continue;
        }
        let target = dst.join(&name);
        if p.is_dir() {
            copy_dir(&p, &target)?;
        } else {
            fs::copy(&p, &target).map_err(|err| format!("copy {}: {err}", p.display()))?;
        }
    }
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
