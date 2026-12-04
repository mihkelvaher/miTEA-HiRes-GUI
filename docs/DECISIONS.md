# Decisions and gotchas

This file tracks two things: decisions that still need an owner, and the upstream behaviour
(miTEA-HiRes 0.0.19) the GUI has to work around. Each item says what the app does **today**, so
any of them can be revisited.

Status: 🟡 open decision (a default is in place) · ✅ handled in the app · ⚠️ upstream problem (workaround or warning only)

---

## 1. Open decisions

| # | Decision | Default today | Options / notes |
|---|----------|---------------|-----------------|
| D1 | **How Python is provided** | ✅ Decided: the app bundles `uv` (pinned 0.13.13, checksum-verified at build time). On launch the app checks the engine and, if missing or broken, automatically downloads a standalone Python 3.10 into the app data folder, creates a private venv, and installs `mitea-hires==0.0.19` plus our prebuilt xlmhg wheel. Users need nothing pre-installed, only internet access once. An existing Python can still be used under *Advanced*. | Still open: a fully offline installer (bundle Python and all wheels, ~250 MB), and Windows on ARM (no wheel built; x64 emulation is untested). |
| D2 | **Copy vs reference dropped data** | 🟡 Copy into the project by default. A checkbox switches to reference-in-place. | Copying protects originals: upstream unzips `.gz` files and writes `<dataset>.pkl` into the data folder. It also doubles disk usage, and Visium plus raw matrices can be many GB. Alternatives: hard-links (same volume only, and Windows needs NTFS), or a per-run staging folder made of symlinks (on Windows, symlinks need Developer Mode). |
| D3 | **Workspace location** | 🟡 `~/Documents/miTEA-HiRes` (changeable). | On Windows, Documents is often OneDrive-synced, so multi-GB results would get uploaded. A non-synced default may be better. Detecting OneDrive or iCloud paths and warning about them is not done yet. |
| D4 | **Concurrency** | 🟡 One run at a time, in a global FIFO queue. | Upstream already uses every CPU by default. Possible option: allow N parallel runs when `cpus` is set. |
| D5 | **Deleting things** | 🟡 Removing an input deletes its *copied* data after a confirm. No UI exists to delete projects or runs. | Should deletes go to the OS trash instead (the `trash` crate)? Do we need run deletion and a disk-usage view? |
| D6 | **Recipe scope** | 🟡 Global, in `<workspace>/recipes`, exportable as JSON. | Should recipes also be per-project, or shareable via a team folder? Today a recipe stores every flag except data path, dataset name and results path, and records its data type and miTEA version to warn on mismatch. |
| D7 | **What “rerun” means** | 🟡 “Reuse” loads the params and input into the form. Nothing re-runs automatically. | One-click exact rerun? It would need the cached `.pkl` handling described in G1. |
| D8 | **Code signing / notarization** | 🟡 None. The CI workflow builds unsigned installers. | macOS Gatekeeper blocks unsigned apps, which needs an Apple Developer ID and notarization. Windows SmartScreen warns, which needs an OV/EV certificate. Both are needed before handing the app to non-technical users. |
| D9 | **Auto-update of the app / of miTEA-HiRes** | 🟡 Automatic setup pins `mitea-hires==0.0.19`, the version the validations were written against. *Advanced → Install / update* installs the latest. | Bump the pin deliberately after re-running the e2e test. App self-update (Tauri updater) is not set up. |
| D10 | **Upstream fixes vs GUI workarounds** | 🟡 Workarounds only. | Several gotchas below are easy upstream PRs: the full miR-list species check, `is not` string comparisons, the substring populations, and a `--no_cache` flag. Worth proposing them to the maintainers. |
| D11 | **Telemetry / crash reports** | 🟡 None. | Probably keep it that way, since this is research data. |
| D12 | **Result viewing in-app** | 🟡 Opens the HTML report and the results folder with OS apps. | Could embed the report and figures in the app. |
| D13 | **Unsaved Settings edits** | ✅ Decided: clicking outside a dialog does nothing. Dialogs close only via their own Cancel / Save / Close buttons. | — |

---

## 2. Upstream behaviour the GUI must handle

### Input / file detection
- **G1 ✅ Cached `.pkl` silently wins.** After a preprocessed single-cell run, upstream writes `<dataset_name>.pkl` into `data_path`. Every later run then loads **any** `.pkl` it finds first (`glob(...)[0]`). It ignores new files, the sample size and other changes. *App:* new `.pkl` files are moved into that run's output folder after each run. A `.pkl` already present is shown as a warning, and several `.pkl` files are an error.
- **G2 ✅ Input folder is modified.** Preprocessing unzips every `*.gz` next to the original. *App:* data is copied by default (D2), and referenced inputs show a warning.
- **G3 ✅ Only the top level is scanned** (single-cell). Matrices in sub-folders are ignored, and the app detects this.
- **G4 ✅ Format priority** is `pkl > txt > mtx > tsv`. Mixed formats are silently partially ignored, so the app warns.
- **G5 ✅ 10X single-cell naming** must be `PREFIX_anything.mtx` + `PREFIX_genes.tsv` + `PREFIX_barcodes.tsv`. A plain `matrix.mtx` (no prefix) or modern `features.tsv` naming fails deep inside the run. The app reports this with a rename hint. *Possible:* offer automatic renaming for copied inputs.
- **G6 ✅ Spatial detection** is driven only by a `filtered_feature_bc_matrix` folder. The app also checks for `matrix.mtx`, `features.tsv` (with 2+ columns) and `barcodes.tsv`, and for the `spatial` folder with position files. Visium HD parquet is not supported.
- **G7 ✅ Without preprocessing**, `.gz` files are *not* unzipped, so gz-only input fails, and more than one matrix of a type is an error.
- **G8 ✅ Multi-file sampling.** With N `.txt`/`.tsv` files, upstream samples `sample_size / N` columns **from each file** and crashes with "Cannot take a larger sample than population" when a file is smaller. The app reads headers and blocks this up front.
- **G9 ✅ Unsupported formats** (`.h5`, `.h5ad`, `.loom`, `.rds`, comma-separated `.csv`) are flagged.
- **G10 ⚠️ `.tsv` read with `on_bad_lines='skip'`.** Malformed rows vanish silently. The app shows an info note only.
- **G11 ⚠️ Memory.** Visium matrices are densified with `todense()`, and txt matrices load fully. The app shows a dense-size estimate. *Not done:* comparison with system RAM (needs `sysinfo`).
- **G12 🟡 Disk space** is not checked before copying or running. Add a free-space check of at least 2–3× the input size.
- **G13 ✅ OS junk files** (`.DS_Store`, `._*`, `Thumbs.db`) are skipped when copying and inspecting. They could otherwise match globs.

### Parameters
- **G14 ✅ miR list species check** upstream only looks at the **first** entry. The app checks every entry's prefix, and checks every name against the installed package's bundled miRTarBase list.
- **G15 ✅ Populations are matched as substrings and as regex** (`str.contains`). The app blocks labels where one contains the other, warns on regex metacharacters, and counts the cells that match each label from the headers or barcodes. Labels that match nothing are blocked.
- **G16 ✅ Data-type-specific flags.** `thresh` and `filter_spots` are spatial only; `populations`, `preprocess` and `sample_size` are single-cell only. The app hides or ignores them as appropriate and only passes the relevant flags.
- **G17 ✅ `dataset_name` becomes a file and folder name.** It is restricted to `[A-Za-z0-9._-]` and 80 characters, because of Windows `MAX_PATH`.
- **G18 ✅ `results_path` semantics.** Results land in `results_path/dataset_name`. The app passes `outputs/<run_id>` so runs never overwrite each other.
- **G19 ⚠️ `data_type is not 'spatial'`** uses identity instead of equality upstream. It works thanks to string interning, but is fragile (D10).

### Environment / process
- **G20 ✅ `numpy==1.23` means exactly 1.23.0**, which has wheels only for Python 3.8–3.10; on 3.11 numpy would have to compile from source. Automatic setup uses 3.10, and other versions are flagged.
- **G21 ✅ macOS GUI apps don't inherit the shell `PATH`**, so `python3` from conda or pyenv is not found. The app scans conda, pyenv, Homebrew and python.org locations explicitly.
- **G22 ✅ Windows Store `python.exe` stubs** (`WindowsApps`) open the Store and are skipped. `CREATE_NO_WINDOW` prevents console windows from popping up.
- **G23 ✅ User site-packages leaking in.** The app sets `PYTHONNOUSERSITE=1`, `PYTHONUNBUFFERED=1`, `PYTHONUTF8=1` and `MPLBACKEND=Agg`.
- **G24 ✅ Cancelling must kill multiprocessing workers.** On Unix the run gets its own process group, which receives SIGTERM and then SIGKILL after 5 s. On Windows the app uses `taskkill /T /F`. The window closing kills active runs.
- **G25 ✅ Progress** is parsed from tqdm `\r` updates during the microRNA loop. Loading, preprocessing and UMAP show “loading / preprocessing…” because they print no progress.
- **G26 ✅ App quits mid-run.** Runs left `running` or `queued` show as `interrupted` on next launch.
- **G27 ⚠️ Non-ASCII / OneDrive / network paths.** The app warns on non-ASCII paths only. Network drives (SMB) are slow for multiprocessing reads, and this is untested.
- **G28 🟡 Windows long paths (>260 chars).** Deep workspace, results and figure paths can exceed the limit. Python needs the `LongPathsEnabled` registry setting. Not detected yet.
- **G29 🟡 Antivirus on Windows** can lock freshly unzipped files and slow multiprocessing heavily. Untested.
- **G30 ⚠️ Reproducibility.** Upstream random sampling is unseeded (`seed=None`), so two runs on the same data with the same recipe give different cell subsets. Each run records the full command, its parameters and the miTEA-HiRes version, but results are still not bit-reproducible. Worth an upstream `--seed` flag.

### Found in end-to-end testing (2026-12-04, miTEA-HiRes 0.0.19, Python 3.10, macOS arm64)
- **G31 ✅ `python -m mitea_hires.main` crashes** with absl `DuplicateFlagError`. The package `__init__` imports `main`, and runpy then executes it a second time. *App:* it calls the console-script entry point via `python -c "from mitea_hires.main import main; main()"`.
- **G32 ✅ xlmhg is broken out of the box.** `pip install mitea-hires` builds xlmhg 2.5.4 from sdist, and its bundled C file (generated by an old Cython) no longer compiles. pip silently falls back to pure Python, which then crashes with `get_xlmhg_stat() takes from 3 to 4 positional arguments but 6 were given`. *App:* the probe checks for `xlmhg.mhg_cython`, runs are blocked until it is present, and environment setup includes a step that regenerates the C file with Cython <3 and rebuilds it. **This needs a C compiler** (Xcode CLT on macOS; on Windows, *MSVC Build Tools*, a ~6 GB install most users won't have). That makes D1 more pressing: ship pre-built xlmhg wheels per platform, or get xlmhg/upstream to publish them.
- **G33 ✅ tqdm progress counts cells/spots**, not microRNAs. The UI label says so.
- **G34 ✅ Confirmed:** `<dataset>.pkl` is written into the input folder after a preprocessed run (see G1). Output figures live in a folder named `activity maps`, with a space in the name.
- **G36 ✅ xlmhg imports `pkg_resources`**, which setuptools ≥ 81 removed, and fresh venvs get the newest setuptools. Setup pins `setuptools<81`, and the environment probe imports xlmhg for real so this is caught.
- **G37 ✅ The xlmhg C-extension problem (G32) is solved for users by prebuilt wheels.** CI builds them per platform (`scripts/build_xlmhg_wheel.py`) and the app bundles them. Rebuilding with a compiler is only a fallback, for platforms without a wheel.
- **G38 ✅ A truncated `.gz` hung inspection.** A cut-off download makes the gzip decoder return an error on every read, and the barcode reader skipped errors, so dropping such a folder never finished. Reads now stop at the first error and the file is reported as corrupted.
- **G39 ⚠️ Upstream silently "succeeds" on bad labels.** With `--miR_list=hsa-miR-nonexistent`, or `--populations` that match no cell id, 0.0.19 prints `Done.` and exits 0 with empty or meaningless results. *App:* both are blocked before the run (miRTarBase name check with a case-fix suggestion, population cell counts).
- **G40 ✅ `--cpus=0` means "all CPUs" upstream** (`cpus or cpu_count()`). The app rejects 0 even when the CPU count is unknown.
- **G41 🟡 Interrupted runs can leave a half-written `<dataset>.pkl`** in the data folder, because the app moves new `.pkl` files away only when a run ends. Inputs are now re-inspected when a run starts, so the cached-pkl warning shows, but the file is not removed. *Option:* move `.pkl` files newer than the run's start into its outputs when an interrupted run is detected.
- **G42 🟡 Unverified: the macOS file dialog may resolve symlinks**, so browsing to `venv/bin/python` could select the base interpreter instead of the venv. The Python path can now be typed (or a venv folder given) and every non-scanned choice is probed before it is saved.

### Found in adversarial UI testing (2026-12-04)
- **U1 ✅ Number fields.** An emptied threshold became `NaN` → `null`, which the backend rejects (and the draft kept it across restarts); `1e5` cells became `1`; letters became `0`. Number fields now keep the typed text, show an inline error and block Run / Save recipe until fixed. Old drafts are repaired on load.
- **U2 ✅ Comparative mode with blank labels** used to run in Total mode silently. It is now an error.
- **U3 ✅ Drops.** The same folder twice, two Visium samples at once (merged into one folder), a folder that contains the workspace (copied into itself), symlink loops (endless walk/copy), and partial failure (inputs added but not shown) are handled. Duplicate checks compare real paths.
- **U4 ✅ Setup.** A second click, a second Settings window, or closing Settings mid-setup could start two installs into one folder or lose the new interpreter. Only one setup runs at a time, it is shown again when Settings is reopened, the backend selects the interpreter when it finishes, and setup and runs exclude each other.
- **U5 ✅ Runs.** Run double-click, Stop double-click or Stop on a just-finished run, removing an input with an active run, moving the workspace with active runs, and a run cancelled between leaving the queue and starting are handled.
- **U6 ✅ Recipes.** Updating a recipe deleted in the sidebar recreated it; cancelling the description prompt still saved; old or partial recipe files failed on missing fields; recipe files from a newer app are now refused with a clear message.

- **G43 ✅ Engine setup was a manual step that Save skipped.** Clicking Save without "Set up automatically" left no Python, so the badge stayed red. Save also wrote back a stale interpreter path, which could undo a setup that finished meanwhile. *Now:* the backend checks the engine at launch. It uses the selected interpreter, else the app's own environment, else installs automatically. Save never touches Python. Switching Python is a separate, validated action under Advanced.
- **G44 ✅ Spatial position files.** Upstream reads only `tissue_positions_list.csv`, `tissue_positions.csv`, then any `*.txt`, then any `*.json` in `spatial`, and only after the whole computation. Inspection used to accept any csv/json, including `scalefactors_json.json` (present in every Space Ranger folder), so parquet-only Visium HD data passed. It now mirrors upstream and reports gzipped position files.
- **G45 ✅ Upstream file discovery is case-sensitive on macOS/Linux** (`glob('*.txt')`), so `A.TXT` is invisible to it. Without preprocessing nothing is unzipped, including `<prefix>_genes.tsv.gz` / `_barcodes.tsv.gz` next to a plain `.mtx`. Both are now flagged before the run.
- **G46 ✅ (fix untested on Windows) Dropped paths are canonicalized**, which on Windows gives verbatim `\\?\C:\...` paths. They are stored as the original paths and, for referenced inputs, passed as `--data_path`. Python's `glob` treats the `?` as a wildcard character in some versions; `util::simplify_path` now strips the `\\?\` prefix for drive paths under 260 characters (as the `dunce` crate does). Copied inputs were never affected.
- **G47 🟡 Moving the workspace races with Start.** `set_settings` refuses while runs are active, but a Start that lands between that check and the switch queues runs in the old workspace; the worker then looks for them in the new one and they show as interrupted. Rare (needs two windows or a very quick double action); fixing it means holding the queue lock across the settings save, or storing the workspace with each queued run.
- **G35 ✅ Dev-only:** the default Tauri template port 1420 collided with another local Tauri project, which loaded this frontend against its own backend and failed with "Command … not found". Dev port is now 1437.

---

## 3. Not built yet (candidate next steps)
- Offline installer variant (D1).
- Disk-space and RAM checks (G11, G12).
- Auto-rename fixes for 10X naming (G5).
- Deleting runs and projects, and disk usage per project (D5).
- Signed installers and CI builds for macOS (arm64 + x64) and Windows (D8).
- Opening the report in-app (D12).
