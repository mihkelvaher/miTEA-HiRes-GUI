//! Inspection of dropped datasets and validation of run parameters.
//!
//! Mirrors the file-detection rules of miTEA-HiRes (`utils.py`) so that problems
//! surface before a multi-hour run instead of minutes into it. Everything here
//! reads only file names, headers and barcode lists — never whole matrices.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use flate2::read::MultiGzDecoder;

use crate::models::*;
use crate::util::{human_bytes, is_junk, walk_files};

const SPATIAL_COUNTS: &str = "filtered_feature_bc_matrix";
const SPATIAL_COORDS: &str = "spatial";

fn open_maybe_gz(path: &Path) -> std::io::Result<Box<dyn BufRead>> {
    let f = File::open(path)?;
    if path.extension().map(|x| x == "gz").unwrap_or(false) {
        Ok(Box::new(BufReader::new(MultiGzDecoder::new(f))))
    } else {
        Ok(Box::new(BufReader::new(f)))
    }
}

/// First line of a (possibly gzipped) text file, capped at 64 MB.
fn first_line(path: &Path) -> Option<String> {
    let r = open_maybe_gz(path).ok()?;
    let mut line = String::new();
    r.take(64 * 1024 * 1024).read_line(&mut line).ok()?;
    Some(line.trim_end_matches(['\r', '\n']).to_string())
}

/// First tab-separated column of every line. `None` if the file cannot be read to the end
/// (e.g. a corrupted .gz): a read error must not be skipped, because a broken decoder keeps
/// returning errors and the loop would never end.
fn first_column_values(path: &Path, limit: usize) -> Option<Vec<String>> {
    let r = open_maybe_gz(path).ok()?;
    let mut out = vec![];
    for l in r.lines().take(limit) {
        out.push(l.ok()?.split('\t').next().unwrap_or("").to_string());
    }
    Some(out)
}

/// Base name with `.gz` stripped, plus its data extension (txt/tsv/mtx/pkl/csv...).
fn split_ext(name: &str) -> (String, String) {
    let n = name.strip_suffix(".gz").unwrap_or(name);
    match n.rfind('.') {
        Some(i) => (n[..i].to_string(), n[i + 1..].to_lowercase()),
        None => (n.to_string(), String::new()),
    }
}

/// Look for `<dir>/<stem>` or `<dir>/<stem>.gz`.
fn find_plain_or_gz(dir: &Path, stem: &str) -> Option<PathBuf> {
    let p = dir.join(stem);
    if p.is_file() {
        return Some(p);
    }
    let gz = dir.join(format!("{stem}.gz"));
    gz.is_file().then_some(gz)
}

pub fn inspect(root: &Path) -> InputSummary {
    let mut issues = vec![];
    let all = walk_files(root);
    let files: Vec<FileInfo> = all
        .iter()
        .filter(|(p, _)| !is_junk(&p.file_name().unwrap_or_default().to_string_lossy()))
        .map(|(p, s)| FileInfo {
            rel_path: p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/"),
            size: *s,
        })
        .collect();
    let total_bytes = files.iter().map(|f| f.size).sum();

    if !root.is_dir() {
        issues.push(Issue::err("input", format!("{} is not a folder.", root.display())));
    }
    if root.to_string_lossy().chars().any(|c| !c.is_ascii()) {
        issues.push(Issue::warn(
            "input",
            "Path contains non-ASCII characters. Some Python/Windows setups fail on these; \
             consider a plain ASCII folder name.",
        ));
    }

    let mut summary = InputSummary {
        data_type: "unknown".into(),
        format: "none".into(),
        files,
        total_bytes,
        matrix_count: 0,
        columns_per_matrix: vec![],
        has_cached_pkl: false,
        issues: vec![],
    };

    if root.join(SPATIAL_COUNTS).is_dir() {
        inspect_spatial(root, &mut summary, &mut issues);
    } else {
        inspect_single_cell(root, &mut summary, &mut issues);
    }
    summary.issues = issues;
    summary
}

/// Whether 'spatial' holds a file upstream's `get_spatial_coors` tries: exactly
/// tissue_positions_list.csv or tissue_positions.csv, else any *.txt, else any *.json.
/// Other csv names are never read. scalefactors_json.json is in every Space Ranger
/// 'spatial' folder and is not a position file, so it must not count (it made
/// parquet-only Visium HD folders pass, failing only after hours of computing).
fn has_coords_file(names: &[String]) -> bool {
    names.iter().any(|n| {
        // glob('*.txt') skips hidden files such as macOS '._x.txt'.
        !n.starts_with('.')
            && (n == "tissue_positions_list.csv"
                || n == "tissue_positions.csv"
                || n.ends_with(".txt")
                || (n.ends_with(".json") && n != "scalefactors_json.json"))
    })
}

fn inspect_spatial(root: &Path, s: &mut InputSummary, issues: &mut Vec<Issue>) {
    s.data_type = "spatial".into();
    s.format = "visium".into();
    s.matrix_count = 1;
    let counts = root.join(SPATIAL_COUNTS);

    let matrix = find_plain_or_gz(&counts, "matrix.mtx");
    let features = find_plain_or_gz(&counts, "features.tsv");
    let barcodes = find_plain_or_gz(&counts, "barcodes.tsv");
    if matrix.is_none() {
        issues.push(Issue::err("input", "filtered_feature_bc_matrix/matrix.mtx(.gz) is missing."));
    }
    if features.is_none() {
        if find_plain_or_gz(&counts, "genes.tsv").is_some() {
            issues.push(Issue::err(
                "input",
                "Found genes.tsv but miTEA-HiRes expects features.tsv for Visium data \
                 (Space Ranger ≥ 1.0 naming). Rename it to features.tsv(.gz).",
            ));
        } else {
            issues.push(Issue::err("input", "filtered_feature_bc_matrix/features.tsv(.gz) is missing."));
        }
    } else if let Some(f) = &features {
        let cols = first_line(f).map(|l| l.split('\t').count()).unwrap_or(0);
        if cols < 2 {
            issues.push(Issue::err(
                "input",
                "features.tsv must have at least 2 tab-separated columns (gene id, gene name).",
            ));
        }
    }
    let n_spots = barcodes.as_ref().and_then(|b| first_column_values(b, usize::MAX)).map(|v| v.len());
    match &barcodes {
        None => issues.push(Issue::err("input", "filtered_feature_bc_matrix/barcodes.tsv(.gz) is missing.")),
        Some(_) => {
            if n_spots.is_none() {
                issues.push(Issue::err("input", "filtered_feature_bc_matrix/barcodes.tsv could not be read (corrupted .gz?)."));
            }
            s.columns_per_matrix.push(("filtered_feature_bc_matrix".into(), n_spots))
        }
    }
    if root.join("raw_feature_bc_matrix").is_dir() {
        issues.push(Issue::info(
            "input",
            "raw_feature_bc_matrix is present but ignored; only filtered_feature_bc_matrix is used.",
        ));
    }

    let spatial = root.join(SPATIAL_COORDS);
    if !spatial.is_dir() {
        issues.push(Issue::err(
            "input",
            "The 'spatial' folder (tissue positions) is missing next to filtered_feature_bc_matrix. \
             Activity maps cannot be drawn without it.",
        ));
    } else {
        let names: Vec<String> = fs::read_dir(&spatial)
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        if !has_coords_file(&names) {
            let msg = if names.iter().any(|n| n.starts_with("tissue_positions") && n.ends_with(".gz")) {
                "The tissue position file in 'spatial' is gzipped; miTEA-HiRes does not unzip it. Unzip it first."
            } else if names.iter().any(|n| n.ends_with(".parquet")) {
                "Only parquet tissue positions found (Visium HD). miTEA-HiRes reads csv/txt/json only."
            } else {
                "No tissue position file found in 'spatial' (tissue_positions_list.csv, tissue_positions.csv, \
                 a .txt or a .json file)."
            };
            issues.push(Issue::err("input", msg));
        }
    }

    if let (Some(n), Some(f)) = (n_spots, &features) {
        let genes = first_column_values(f, usize::MAX).map(|v| v.len()).unwrap_or(0);
        let dense = (genes as u64) * (n as u64) * 8;
        issues.push(Issue::info(
            "input",
            format!(
                "{genes} genes × {n} spots. The matrix is densified in memory (~{}); ensure enough RAM.",
                human_bytes(dense)
            ),
        ));
    }
}

fn inspect_single_cell(root: &Path, s: &mut InputSummary, issues: &mut Vec<Issue>) {
    s.data_type = "scRNAseq".into();
    // miTEA-HiRes globs only the top level of data_path.
    let mut by_ext: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut top_names = vec![];
    let mut upper_ext = vec![];
    if let Ok(rd) = fs::read_dir(root) {
        for ent in rd.flatten() {
            let p = ent.path();
            let name = ent.file_name().to_string_lossy().to_string();
            if is_junk(&name) || !p.is_file() {
                continue;
            }
            top_names.push(name.clone());
            let (_, ext) = split_ext(&name);
            // Upstream finds files with glob('*.txt') etc., which matches the extension
            // case-sensitively except on Windows: 'A.TXT' is invisible to it on macOS/Linux.
            let n = name.strip_suffix(".gz").unwrap_or(&name);
            if !cfg!(windows) && ["txt", "tsv", "mtx", "pkl"].contains(&ext.as_str()) && !n.ends_with(&format!(".{ext}")) {
                upper_ext.push(name.clone());
                continue;
            }
            by_ext.entry(ext).or_default().push(p);
        }
    }
    let nested_data = s.files.iter().any(|f| {
        f.rel_path.contains('/') && ["txt", "tsv", "mtx", "pkl"].contains(&split_ext(&f.rel_path).1.as_str())
    });

    if root.join(SPATIAL_COORDS).is_dir() {
        issues.push(Issue::warn(
            "input",
            "A 'spatial' folder exists but 'filtered_feature_bc_matrix' does not, so this will be \
             treated as single-cell data. Add filtered_feature_bc_matrix for spatial mode.",
        ));
    }
    if by_ext.keys().any(|k| k == "h5" || k == "h5ad" || k == "loom" || k == "rds") {
        issues.push(Issue::err(
            "input",
            "h5 / h5ad / loom / rds files are not supported. Export to 10X mtx or a tab-separated txt matrix.",
        ));
    }
    if by_ext.contains_key("csv") && !by_ext.contains_key("txt") && !by_ext.contains_key("tsv") {
        issues.push(Issue::err(
            "input",
            "Comma-separated .csv matrices are not read. Save as tab-separated .txt (genes × cells).",
        ));
    }

    let pkl = by_ext.get("pkl").cloned().unwrap_or_default();
    let txt = by_ext.get("txt").cloned().unwrap_or_default();
    let mtx = by_ext.get("mtx").cloned().unwrap_or_default();
    let tsv: Vec<PathBuf> = by_ext.get("tsv").cloned().unwrap_or_default();

    let (format, chosen): (&str, Vec<PathBuf>) = if !pkl.is_empty() {
        ("pkl", pkl.clone())
    } else if !txt.is_empty() {
        ("txt", txt.clone())
    } else if !mtx.is_empty() {
        ("mtx", mtx.clone())
    } else if !tsv.is_empty() {
        ("tsv", tsv.clone())
    } else {
        ("none", vec![])
    };
    s.format = format.into();
    if !upper_ext.is_empty() {
        upper_ext.sort();
        let msg = format!(
            "miTEA-HiRes only finds lower-case extensions (.txt, .tsv, .mtx, .pkl), so it would not see: {}. Rename them.",
            upper_ext.join(", ")
        );
        issues.push(if format == "none" { Issue::err("input", msg) } else { Issue::warn("input", msg) });
    }

    // miTEA-HiRes unzips .gz to "<name without .gz>"; a plain and a gz copy count once.
    let unique: HashSet<String> = chosen
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().trim_end_matches(".gz").to_string())
        .collect();
    s.matrix_count = unique.len();

    if format == "none" {
        let msg = if nested_data {
            "No data files at the top level. miTEA-HiRes does not look into sub-folders: drop the \
             folder that directly contains the matrices."
        } else if by_ext.keys().any(|k| ["zip", "tar", "tgz", "7z", "rar", "bz2", "xz"].contains(&k.as_str())) {
            "Only an archive (.zip / .tar / ...) was found. Extract it first, then drop the extracted folder."
        } else {
            "No supported matrix found (.txt, .tsv, .mtx with _genes/_barcodes, or .pkl, optionally .gz)."
        };
        issues.push(Issue::err("input", msg));
        return;
    }

    let others: Vec<&str> = [("txt", &txt), ("mtx", &mtx)]
        .iter()
        .filter(|(k, v)| *k != format && !v.is_empty())
        .map(|(k, _)| *k)
        .collect();
    if format == "pkl" {
        s.has_cached_pkl = true;
        issues.push(Issue::warn(
            "input",
            "A .pkl file is present. miTEA-HiRes always prefers .pkl (it is treated as already \
             preprocessed) and ignores every other matrix and the sample size for loading.",
        ));
        if pkl.len() > 1 {
            issues.push(Issue::err(
                "input",
                "More than one .pkl file: miTEA-HiRes would pick one arbitrarily. Keep only one.",
            ));
        }
    } else if !others.is_empty() {
        issues.push(Issue::warn(
            "input",
            format!(
                "Mixed formats: only the .{format} files are used; .{} files are ignored.",
                others.join(", .")
            ),
        ));
    }

    match format {
        "txt" | "tsv" => {
            for p in &chosen {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                let header = first_line(p);
                let cols = header.as_ref().map(|h| h.split('\t').count().saturating_sub(1));
                if header.is_none() {
                    let what = if name.ends_with(".gz") { "not a valid .gz file or corrupted" } else { "not readable as text" };
                    issues.push(Issue::err("input", format!("{name}: could not read the first line ({what}).")));
                }
                if let Some(h) = &header {
                    if !h.contains('\t') {
                        issues.push(Issue::err(
                            "input",
                            format!("{name}: header has no tab characters; the matrix must be tab-separated."),
                        ));
                    }
                }
                s.columns_per_matrix.push((name, cols));
            }
            if format == "tsv" {
                issues.push(Issue::info(
                    "input",
                    ".tsv matrices are read with on_bad_lines='skip': malformed rows are dropped silently.",
                ));
            }
        }
        "mtx" => {
            for p in &chosen {
                let fname = p.file_name().unwrap().to_string_lossy().to_string();
                let (stem, _) = split_ext(&fname);
                if !stem.contains('_') {
                    issues.push(Issue::err(
                        "input",
                        format!(
                            "{fname}: 10X single-cell files must share a prefix, e.g. SAMPLE_matrix.mtx, \
                             SAMPLE_genes.tsv, SAMPLE_barcodes.tsv. Rename the three files."
                        ),
                    ));
                    s.columns_per_matrix.push((fname, None));
                    continue;
                }
                let prefix = &stem[..stem.rfind('_').unwrap()];
                let genes = find_plain_or_gz(root, &format!("{prefix}_genes.tsv"));
                let barcodes = find_plain_or_gz(root, &format!("{prefix}_barcodes.tsv"));
                if genes.is_none() {
                    let hint = if find_plain_or_gz(root, &format!("{prefix}_features.tsv")).is_some() {
                        format!(" Found {prefix}_features.tsv: rename it to {prefix}_genes.tsv.")
                    } else {
                        String::new()
                    };
                    issues.push(Issue::err("input", format!("{fname}: missing {prefix}_genes.tsv(.gz).{hint}")));
                } else if let Some(g) = &genes {
                    if first_line(g).map(|l| l.split('\t').count()).unwrap_or(0) < 2 {
                        issues.push(Issue::err(
                            "input",
                            format!("{prefix}_genes.tsv needs 2 columns (gene id, gene symbol); column 2 is used."),
                        ));
                    }
                }
                let n = barcodes.as_ref().and_then(|b| first_column_values(b, usize::MAX)).map(|v| v.len());
                if barcodes.is_none() {
                    issues.push(Issue::err("input", format!("{fname}: missing {prefix}_barcodes.tsv(.gz).")));
                } else if n.is_none() {
                    issues.push(Issue::err("input", format!("{prefix}_barcodes.tsv: could not be read (corrupted .gz?).")));
                }
                s.columns_per_matrix.push((fname, n));
            }
        }
        _ => {}
    }

    if top_names.iter().any(|n| n.ends_with(".gz")) {
        issues.push(Issue::info(
            "input",
            "Compressed .gz files will be unzipped next to the originals on first run (needs extra disk space).",
        ));
    }
}

/// Cell / spot identifiers of every matrix (for population checks). `None` if unreadable (e.g. pkl).
pub fn cell_ids(root: &Path, summary: &InputSummary) -> Option<Vec<String>> {
    let mut out = vec![];
    match summary.format.as_str() {
        "txt" | "tsv" => {
            for (name, _) in &summary.columns_per_matrix {
                let line = first_line(&root.join(name))?;
                out.extend(line.split('\t').skip(1).map(|s| s.trim_matches('"').to_string()));
            }
        }
        "mtx" => {
            for (name, _) in &summary.columns_per_matrix {
                let (stem, _) = split_ext(name);
                let prefix = &stem[..stem.rfind('_')?];
                let b = find_plain_or_gz(root, &format!("{prefix}_barcodes.tsv"))?;
                out.extend(first_column_values(&b, usize::MAX)?);
            }
        }
        _ => return None,
    }
    Some(out)
}

static MIR_CACHE: Mutex<Option<(String, HashMap<String, HashSet<String>>)>> = Mutex::new(None);

/// microRNA names known to the installed package (read from its bundled miRTarBase CSVs).
fn known_mirs(mitea_dir: &str, species: &str) -> Option<HashSet<String>> {
    let mut guard = MIR_CACHE.lock().ok()?;
    if guard.as_ref().map(|(d, _)| d != mitea_dir).unwrap_or(true) {
        *guard = Some((mitea_dir.to_string(), HashMap::new()));
    }
    let cache = &mut guard.as_mut()?.1;
    if let Some(set) = cache.get(species) {
        return Some(set.clone());
    }
    let file = if species == "mus_musculus" { "mmu_MTI_filtered.csv" } else { "hsa_MTI_filtered.csv" };
    let r = open_maybe_gz(&Path::new(mitea_dir).join("miRTarBase").join(file)).ok()?;
    let mut lines = r.lines();
    let header = lines.next()?.ok()?;
    let idx = header.split(',').position(|h| h == "miRNA")?;
    let set: HashSet<String> = lines
        .map_while(Result::ok)
        .filter_map(|l| l.split(',').nth(idx).map(|s| s.to_string()))
        .collect();
    cache.insert(species.to_string(), set.clone());
    Some(set)
}

/// Names Windows refuses as file or folder names, with or without an extension.
const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn validate_dataset_name(name: &str) -> Vec<Issue> {
    let mut v = vec![];
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.trim().is_empty() {
        v.push(Issue::err("datasetName", "Dataset name is required."));
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        v.push(Issue::err(
            "datasetName",
            "Use only letters, digits, '-', '_' and '.' (it becomes part of file names).",
        ));
    } else if name.starts_with('.') || name.ends_with('.') {
        v.push(Issue::err(
            "datasetName",
            "The dataset name cannot start or end with '.' (it becomes a folder name).",
        ));
    } else if name.len() > 80 {
        v.push(Issue::err("datasetName", "Keep the dataset name under 80 characters (Windows path limits)."));
    } else if WINDOWS_RESERVED.contains(&stem.as_str()) {
        v.push(Issue::err("datasetName", format!("'{name}' is a reserved file name on Windows. Pick another name.")));
    }
    v
}

pub fn validate(
    params: &RunParams,
    dataset_name: &str,
    input: Option<&InputSet>,
    env: Option<&PythonEnv>,
) -> Vec<Issue> {
    let mut v = validate_dataset_name(dataset_name);

    // --- environment
    match env {
        None => v.push(Issue::err("env", "No Python environment selected. Open Settings → Python.")),
        Some(env) if env.error.is_some() => {
            v.push(Issue::err("env", format!("Python environment unusable: {}", env.error.clone().unwrap())))
        }
        Some(env) if env.mitea_version.is_none() => {
            v.push(Issue::err("env", "miTEA-HiRes is not installed in the selected Python environment."))
        }
        Some(env) if !env.xlmhg_compiled => v.push(Issue::err(
            "env",
            "xlmhg's compiled extension is missing; miTEA-HiRes crashes with its pure-Python fallback. \
             Settings → Python → “Install / update miTEA-HiRes” rebuilds it (needs a C compiler).",
        )),
        Some(env) if !env.version_ok => v.push(Issue::warn(
            "env",
            format!(
                "Python {} detected. miTEA-HiRes pins numpy 1.23 / pandas 1.5.2, (numpy 1.23.0 has wheels only for Python 3.8–3.10).",
                env.version.clone().unwrap_or_default()
            ),
        )),
        _ => {}
    }

    // --- enums
    if !SPECIES.contains(&params.species.as_str()) {
        v.push(Issue::err("species", format!("Species must be one of {}.", SPECIES.join(", "))));
    }
    if !MIR_FIGURES.contains(&params.mir_figures.as_str()) {
        v.push(Issue::err("mirFigures", format!("Figures must be one of {}.", MIR_FIGURES.join(", "))));
    }
    if params.mir_figures == "all" {
        v.push(Issue::warn(
            "mirFigures",
            "'all' draws one map per microRNA (hundreds of figures): slow and large on disk.",
        ));
    }

    // --- microRNA list
    let prefix = if params.species == "mus_musculus" { "mmu-" } else { "hsa-" };
    let mut seen = HashSet::new();
    for m in &params.mir_list {
        let m = m.trim();
        if m.is_empty() {
            continue;
        }
        if !seen.insert(m.to_string()) {
            v.push(Issue::warn("mirList", format!("{m} is listed twice.")));
        }
        if !m.starts_with(prefix) {
            v.push(Issue::err(
                "mirList",
                format!("{m} does not start with '{prefix}' for species {}.", params.species),
            ));
        }
        if m.contains(',') || m.contains(' ') {
            v.push(Issue::err("mirList", format!("'{m}' contains a comma or space.")));
        }
    }
    if let Some(dir) = env.and_then(|e| e.mitea_dir.as_deref()) {
        if let Some(known) = known_mirs(dir, &params.species) {
            let unknown: Vec<&str> = params
                .mir_list
                .iter()
                .map(|m| m.trim())
                .filter(|m| m.starts_with(prefix) && !known.contains(*m))
                .collect();
            if !unknown.is_empty() {
                // Names are case-sensitive (hsa-miR-16-5p, not hsa-mir-16-5p): suggest the right spelling.
                let fixes: Vec<String> = unknown
                    .iter()
                    .filter_map(|m| known.iter().find(|k| k.eq_ignore_ascii_case(m)).map(|k| format!("{m} → {k}")))
                    .take(8)
                    .collect();
                let hint = if fixes.is_empty() { String::new() } else { format!(" Did you mean: {}?", fixes.join(", ")) };
                v.push(Issue::err(
                    "mirList",
                    format!(
                        "Not in the bundled miRTarBase targets (no targets → cannot be scored): {}{}{hint}",
                        unknown.iter().take(8).copied().collect::<Vec<_>>().join(", "),
                        if unknown.len() > 8 { format!(" and {} more", unknown.len() - 8) } else { String::new() }
                    ),
                ));
            }
        }
    }
    if !params.mir_list.is_empty() && params.mir_figures == "top_100" && params.mir_list.len() < 100 {
        v.push(Issue::info("mirFigures", "Fewer than 100 microRNAs selected; all of them will be drawn."));
    }

    // --- numbers
    if !(params.thresh > 0.0 && params.thresh < 1.0) {
        v.push(Issue::err("thresh", "Activity threshold must be between 0 and 1 (exclusive)."));
    }
    if params.sample_size == 0 {
        v.push(Issue::err("sampleSize", "Sample size must be at least 1."));
    }
    // Upstream treats --cpus=0 as "all CPUs" (`cpus or cpu_count()`), which is not what 0 suggests.
    if params.cpus == Some(0) {
        v.push(Issue::err("cpus", "CPUs must be at least 1 (leave empty for all)."));
    }
    if let (Some(c), Some(max)) = (params.cpus, env.and_then(|e| e.cpu_count)) {
        if c > max {
            v.push(Issue::warn("cpus", format!("Only {max} CPUs available; {c} requested.")));
        }
    }

    // --- populations (shape)
    let pops: Vec<String> = params.populations.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    // A non-empty list means Comparative mode was chosen, even if the labels are still blank;
    // otherwise blank labels would silently run in Total mode.
    if !params.populations.is_empty() {
        if pops.len() != 2 {
            v.push(Issue::err("populations", "Comparative mode needs both population labels filled in."));
        } else {
            if pops[0] == pops[1] {
                v.push(Issue::err("populations", "The two population labels must differ."));
            } else if pops[0].contains(&pops[1]) || pops[1].contains(&pops[0]) {
                v.push(Issue::err(
                    "populations",
                    "One label contains the other (e.g. 'CTRL' and 'CTRL2'): cells would be assigned to the \
                     wrong population because matching is by substring.",
                ));
            }
            if pops.iter().any(|p| p.chars().any(|c| ".^$*+?{}[]\\|()".contains(c))) {
                v.push(Issue::warn(
                    "populations",
                    "Labels are matched as regular expressions; characters like . * + ( ) [ ] change meaning.",
                ));
            }
            if pops.iter().any(|p| p.contains(',')) {
                v.push(Issue::err("populations", "Labels cannot contain commas."));
            }
        }
    }

    // --- dataset-dependent checks
    let Some(input) = input else {
        return v;
    };
    let s = &input.summary;
    let root = Path::new(&input.data_path);
    if !root.is_dir() {
        v.push(Issue::err("input", format!("Data folder no longer exists: {}", input.data_path)));
        return v;
    }
    v.extend(s.issues.iter().filter(|i| i.level == Level::Error).cloned());

    let defaults = RunParams::default();
    if s.data_type == "spatial" {
        if !pops.is_empty() {
            v.push(Issue::warn("populations", "Populations are ignored for spatial data."));
        }
        if params.sample_size != defaults.sample_size || !params.preprocess {
            v.push(Issue::info("sampleSize", "Preprocess / sample size only apply to single-cell data."));
        }
        if let (Some(f), Some((_, Some(n)))) = (params.filter_spots, s.columns_per_matrix.first()) {
            if f > 0 && *n > 0 {
                v.push(Issue::info("filterSpots", format!("Spots with fewer than {f} total reads will be dropped.")));
            }
        }
    } else {
        if params.filter_spots.is_some() {
            v.push(Issue::info("filterSpots", "Spot filtering only applies to spatial data; ignored."));
        }
        if (params.thresh - defaults.thresh).abs() > f64::EPSILON {
            v.push(Issue::info("thresh", "The activity threshold only applies to spatial data; ignored."));
        }

        let gz_only = s.format != "pkl"
            && s.columns_per_matrix.iter().all(|(n, _)| n.ends_with(".gz") && !root.join(n.trim_end_matches(".gz")).exists());
        if !params.preprocess {
            if s.matrix_count > 1 {
                v.push(Issue::err(
                    "preprocess",
                    format!("{} .{} files found: without preprocessing only a single matrix is allowed.", s.matrix_count, s.format),
                ));
            }
            if gz_only && !s.columns_per_matrix.is_empty() {
                v.push(Issue::err(
                    "preprocess",
                    "Files are gzipped and are only unzipped when preprocessing is on. Enable preprocessing or unzip them.",
                ));
            } else if s.format == "mtx" {
                // The matrix is plain, but upstream also opens <prefix>_genes.tsv and
                // <prefix>_barcodes.tsv by their plain names; .gz copies are not unzipped.
                for (name, _) in &s.columns_per_matrix {
                    let (stem, _) = split_ext(name);
                    let Some(i) = stem.rfind('_') else { continue };
                    for part in ["genes", "barcodes"] {
                        let plain = format!("{}_{part}.tsv", &stem[..i]);
                        if !root.join(&plain).is_file() && root.join(format!("{plain}.gz")).is_file() {
                            v.push(Issue::err(
                                "preprocess",
                                format!("{plain} is only gzipped, and .gz files are only unzipped when preprocessing is on. \
                                         Enable preprocessing or unzip it."),
                            ));
                        }
                    }
                }
            }
            if let Some((_, Some(n))) = s.columns_per_matrix.first() {
                if *n > DEFAULT_SAMPLE_SIZE as usize {
                    v.push(Issue::warn(
                        "preprocess",
                        format!("{n} cells without sampling: computation may take very long. Consider preprocessing."),
                    ));
                }
            }
        } else if s.matrix_count > 1 && (s.format == "txt" || s.format == "tsv") {
            let per_file = params.sample_size as usize / s.matrix_count;
            if per_file == 0 && params.sample_size > 0 {
                v.push(Issue::err(
                    "sampleSize",
                    format!(
                        "Sample size {} split over {} files is 0 cells per file. Use at least {}.",
                        params.sample_size, s.matrix_count, s.matrix_count
                    ),
                ));
            }
            for (name, cols) in &s.columns_per_matrix {
                if let Some(c) = cols {
                    if *c < per_file {
                        v.push(Issue::err(
                            "sampleSize",
                            format!(
                                "{name} has ~{c} cells but {per_file} would be sampled from each of the {} files \
                                 (sample size ÷ files). Lower the sample size to ≤ {}.",
                                s.matrix_count,
                                c * s.matrix_count
                            ),
                        ));
                    }
                }
            }
        }
        if params.preprocess && s.has_cached_pkl {
            v.push(Issue::warn(
                "sampleSize",
                "A cached .pkl is in the input folder: it will be loaded instead of the raw matrices.",
            ));
        }

        // populations vs actual cell ids
        if pops.len() == 2 && !v.iter().any(|i| i.field == "populations" && i.level == Level::Error) {
            match cell_ids(root, s) {
                None => v.push(Issue::info(
                    "populations",
                    "Cell ids could not be read (e.g. .pkl input); population labels were not checked.",
                )),
                Some(ids) => {
                    let a = ids.iter().filter(|c| c.contains(&pops[0])).count();
                    let b = ids.iter().filter(|c| c.contains(&pops[1]) && !c.contains(&pops[0])).count();
                    let other = ids.len() - a - b;
                    for (label, n) in [(&pops[0], a), (&pops[1], b)] {
                        if n == 0 {
                            v.push(Issue::err(
                                "populations",
                                format!(
                                    "No cell id contains '{label}'. Example id: '{}'. Append the population to each \
                                     cell id, e.g. AACAATGTGCTCCGAG_{label}.",
                                    ids.first().cloned().unwrap_or_default()
                                ),
                            ));
                        }
                    }
                    if a > 0 && b > 0 {
                        let lvl = if other > 0 { Level::Warning } else { Level::Info };
                        v.push(Issue {
                            level: lvl,
                            field: "populations".into(),
                            message: format!("{}: {a} cells, {}: {b} cells, unmatched ('Other'): {other}.", pops[0], pops[1]),
                        });
                    }
                }
            }
        }
    }

    if input.mode == "referenced" {
        v.push(Issue::warn(
            "input",
            "Data is referenced in place: miTEA-HiRes will write unzipped files and a cached .pkl into the original folder.",
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mitea-gui-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(p: &Path, s: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::File::create(p).unwrap().write_all(s.as_bytes()).unwrap();
    }

    fn input(root: &Path) -> InputSet {
        InputSet {
            id: "x".into(),
            name: "x".into(),
            original_paths: vec![],
            mode: "copied".into(),
            data_path: root.to_string_lossy().into(),
            added: String::new(),
            summary: inspect(root),
        }
    }

    #[test]
    fn txt_populations_and_sampling() {
        let d = tmpdir("txt");
        write(&d.join("a.txt"), "\tc1_CTRL\tc2_CTRL\tc3_DIS\ngeneA\t1\t2\t3\n");
        write(&d.join("b.txt"), "\tc4_DIS\tc5_DIS\ngeneA\t1\t2\n");
        let inp = input(&d);
        assert_eq!(inp.summary.format, "txt");
        assert_eq!(inp.summary.matrix_count, 2);
        let mut p = RunParams::default();
        p.populations = vec!["CTRL".into(), "DIS".into()];
        let issues = validate(&p, "ds", Some(&inp), None);
        assert!(issues.iter().any(|i| i.field == "sampleSize" && i.level == Level::Error));
        assert!(issues.iter().any(|i| i.message.contains("CTRL: 2 cells")));
        p.populations = vec!["CTRL".into(), "CTRL2".into()];
        let issues = validate(&p, "ds", Some(&inp), None);
        assert!(issues.iter().any(|i| i.message.contains("contains the other")));
    }

    #[test]
    fn mtx_needs_prefix_and_genes() {
        let d = tmpdir("mtx");
        write(&d.join("matrix.mtx"), "%%MatrixMarket\n");
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.message.contains("share a prefix")));
        let d = tmpdir("mtx2");
        write(&d.join("S1_matrix.mtx"), "%%MatrixMarket\n");
        write(&d.join("S1_features.tsv"), "g1\tA\n");
        write(&d.join("S1_barcodes.tsv"), "b1\nb2\n");
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.message.contains("rename it to S1_genes.tsv")));
    }

    #[test]
    fn spatial_detection() {
        let d = tmpdir("spatial");
        write(&d.join("filtered_feature_bc_matrix/matrix.mtx"), "x");
        write(&d.join("filtered_feature_bc_matrix/features.tsv"), "g\tG\n");
        write(&d.join("filtered_feature_bc_matrix/barcodes.tsv"), "b1\nb2\n");
        let s = inspect(&d);
        assert_eq!(s.data_type, "spatial");
        assert!(s.issues.iter().any(|i| i.message.contains("'spatial' folder")));
    }

    #[test]
    fn spatial_coordinate_files_match_upstream() {
        let d = tmpdir("coords");
        write(&d.join("filtered_feature_bc_matrix/matrix.mtx"), "x");
        write(&d.join("filtered_feature_bc_matrix/features.tsv"), "g\tG\n");
        write(&d.join("filtered_feature_bc_matrix/barcodes.tsv"), "b1\n");
        let coord_err = |d: &Path| inspect(d).issues.into_iter().any(|i| i.level == Level::Error && i.message.contains("tissue position"));
        // Visium HD: parquet positions plus the scalefactors json every 'spatial' folder has.
        write(&d.join("spatial/tissue_positions.parquet"), "x");
        write(&d.join("spatial/scalefactors_json.json"), "{}");
        assert!(coord_err(&d), "scalefactors_json.json is not a position file");
        // A csv under another name is never read upstream.
        write(&d.join("spatial/positions.csv"), "x");
        assert!(coord_err(&d));
        write(&d.join("spatial/tissue_positions.csv.gz"), "x");
        assert!(inspect(&d).issues.iter().any(|i| i.message.contains("gzipped")));
        write(&d.join("spatial/tissue_positions.csv"), "x");
        assert!(!coord_err(&d));
    }

    #[cfg(not(windows))]
    #[test]
    fn upper_case_extensions_are_invisible_upstream() {
        let d = tmpdir("upper");
        write(&d.join("A.TXT"), "\tc1\ng\t1\n");
        let s = inspect(&d);
        assert_eq!(s.format, "none");
        assert!(s.issues.iter().any(|i| i.level == Level::Error && i.message.contains("A.TXT")), "{:?}", s.issues);
        write(&d.join("b.txt"), "\tc1\ng\t1\n");
        let s = inspect(&d);
        assert_eq!((s.format.as_str(), s.matrix_count), ("txt", 1));
        assert!(s.issues.iter().any(|i| i.level == Level::Warning && i.message.contains("A.TXT")));
    }

    #[test]
    fn mtx_without_preprocessing_needs_plain_companions() {
        let d = tmpdir("mtx-nopre");
        write(&d.join("S_matrix.mtx"), "%%MatrixMarket\n");
        write(&d.join("S_genes.tsv.gz"), "g\tG\n");
        write(&d.join("S_barcodes.tsv"), "b1\n");
        let inp = input(&d);
        let mut p = RunParams::default();
        p.preprocess = false;
        let v = validate(&p, "ds", Some(&inp), None);
        assert!(v.iter().any(|i| i.level == Level::Error && i.message.contains("S_genes.tsv is only gzipped")), "{v:?}");
        p.preprocess = true;
        let v = validate(&p, "ds", Some(&inp), None);
        assert!(!v.iter().any(|i| i.message.contains("only gzipped")), "{v:?}");
    }

    #[test]
    fn mir_prefix_and_name() {
        let mut p = RunParams::default();
        p.mir_list = vec!["mmu-miR-1".into()];
        let v = validate(&p, "bad name", None, None);
        assert!(v.iter().any(|i| i.field == "mirList"));
        assert!(v.iter().any(|i| i.field == "datasetName"));
    }

    #[test]
    fn corrupted_gz_is_reported_not_hung() {
        let d = tmpdir("badgz");
        write(&d.join("a.txt.gz"), "this is not gzip data at all");
        let s = inspect(&d);
        assert_eq!(s.format, "txt");
        assert!(s.issues.iter().any(|i| i.level == Level::Error && i.message.contains("corrupted")), "{:?}", s.issues);
        let d = tmpdir("badgz-mtx");
        write(&d.join("S_matrix.mtx"), "%%MatrixMarket\n");
        write(&d.join("S_genes.tsv"), "g\tG\n");
        write(&d.join("S_barcodes.tsv.gz"), "garbage");
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.message.contains("could not be read")), "{:?}", s.issues);
        // A truncated .gz (interrupted download) makes the decoder return errors forever;
        // reading barcodes used to skip errors and never finish.
        let mut enc = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        for i in 0..50_000 {
            writeln!(enc, "AAAC{i:06}-1").unwrap();
        }
        let gz = enc.finish().unwrap();
        fs::write(d.join("S_barcodes.tsv.gz"), &gz[..gz.len() / 2]).unwrap();
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.message.contains("could not be read")), "{:?}", s.issues);
    }

    #[test]
    fn archives_and_empty_folders() {
        let d = tmpdir("zip");
        write(&d.join("data.zip"), "PK");
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.message.contains("Extract it first")));
        let d = tmpdir("empty");
        let s = inspect(&d);
        assert!(s.issues.iter().any(|i| i.level == Level::Error));
        let s = inspect(&d.join("does-not-exist"));
        assert!(s.issues.iter().any(|i| i.message.contains("not a folder")));
    }

    #[test]
    fn dataset_names() {
        for bad in ["", " ", "a b", "a/b", "..", ".", ".hidden", "name.", "CON", "nul.txt", "x😀", &"a".repeat(81)] {
            assert!(!validate_dataset_name(bad).is_empty(), "{bad:?} should be rejected");
        }
        for ok in ["ds", "my-data_1.v2", "CONTROL", "con1"] {
            assert!(validate_dataset_name(ok).is_empty(), "{ok:?} should be accepted");
        }
    }

    #[test]
    fn numbers_and_populations() {
        let errs = |p: &RunParams, field: &str| {
            validate(p, "ds", None, None).into_iter().any(|i| i.field == field && i.level == Level::Error)
        };
        let mut p = RunParams::default();
        p.cpus = Some(0);
        assert!(errs(&p, "cpus"), "cpus=0 means 'all' upstream; must be rejected even without an env");
        p.cpus = None;
        p.thresh = 0.0;
        assert!(errs(&p, "thresh"));
        p.thresh = f64::NAN;
        assert!(errs(&p, "thresh"));
        p.thresh = 1e-5;
        assert!(!errs(&p, "thresh"));
        // Comparative mode chosen but labels left blank must not silently run in Total mode.
        p.populations = vec!["".into(), " ".into()];
        assert!(errs(&p, "populations"));
        p.populations = vec!["A".into(), "".into()];
        assert!(errs(&p, "populations"));
        p.populations = vec!["A,B".into(), "C".into()];
        assert!(errs(&p, "populations"));
        p.populations = vec!["A".into(), "B".into()];
        assert!(!errs(&p, "populations"));
        p.sample_size = 0;
        assert!(errs(&p, "sampleSize"));
    }

    #[test]
    fn sample_size_smaller_than_file_count() {
        let d = tmpdir("persplit");
        write(&d.join("a.txt"), "\tc1\tc2\ng\t1\t2\n");
        write(&d.join("b.txt"), "\tc3\tc4\ng\t1\t2\n");
        write(&d.join("c.txt"), "\tc5\tc6\ng\t1\t2\n");
        let inp = input(&d);
        let mut p = RunParams::default();
        p.sample_size = 2;
        let v = validate(&p, "ds", Some(&inp), None);
        assert!(v.iter().any(|i| i.message.contains("0 cells per file")), "{v:?}");
        p.sample_size = 6;
        let v = validate(&p, "ds", Some(&inp), None);
        assert!(!v.iter().any(|i| i.field == "sampleSize" && i.level == Level::Error), "{v:?}");
    }

    #[test]
    fn mirs_case_hint_and_dedupe() {
        let d = tmpdir("mirs");
        write(&d.join("miRTarBase/hsa_MTI_filtered.csv"), "miRTarBase ID,miRNA,Target\nM1,hsa-miR-16-5p,G\n");
        let env = PythonEnv { mitea_dir: Some(d.to_string_lossy().into()), ..Default::default() };
        let mut p = RunParams::default();
        p.mir_list = vec!["hsa-mir-16-5p".into(), "hsa-miR-16-5p".into(), "hsa-miR-16-5p".into()];
        let v = validate(&p, "ds", None, Some(&env));
        assert!(v.iter().any(|i| i.message.contains("hsa-mir-16-5p → hsa-miR-16-5p")), "{v:?}");
        assert!(v.iter().any(|i| i.message.contains("listed twice")));
        let inp = InputSet { summary: InputSummary { data_type: "scRNAseq".into(), ..inspect(&d) }, ..input(&d) };
        let args = crate::runner::mitea_args(&inp, "ds", Path::new("/out"), &p);
        assert!(args.contains(&"--miR_list=hsa-mir-16-5p,hsa-miR-16-5p".to_string()), "{args:?}");
    }

    #[test]
    fn old_recipe_files_load_with_defaults() {
        let r: Recipe = serde_json::from_str(r#"{"name":"old","params":{"species":"mus_musculus"}}"#).unwrap();
        assert_eq!(r.params.species, "mus_musculus");
        assert_eq!(r.params.sample_size, DEFAULT_SAMPLE_SIZE);
        assert_eq!(r.schema, 1);
        // NaN from an empty number field serializes as null: rejected, not silently defaulted.
        assert!(serde_json::from_str::<RunParams>(r#"{"thresh":null}"#).is_err());
    }
}
