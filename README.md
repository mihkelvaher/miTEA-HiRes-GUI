# miTEA-HiRes GUI

Desktop app (macOS + Windows, Tauri 2 + React) for [miTEA-HiRes](https://github.com/EfiHerbst31/miTEA-HiRes).
Run microRNA activity analysis without the command line.

- **Drag & drop** dataset folders (single-cell txt/tsv/10X/pkl or Visium) into a project.
- **Checks before running.** The app inspects files and parameters using the same detection rules as miTEA-HiRes, so problems show up before a long run instead of partway through.
- **Projects.** Each project keeps its own inputs, outputs and logs in the workspace folder.
- **Recipes.** Save every parameter under a name and apply it to other datasets. You can also select several inputs and run them in one batch. Recipes can be exported and imported as JSON.
- **Command log panel.** Every command the app runs (environment setup, copies, analyses) appears with its exact command line, status and output. The log is saved per project.

## Develop

Prerequisites: Node 20+, pnpm, Rust (stable), [uv](https://docs.astral.sh/uv/), a C compiler (only to build
the xlmhg wheel), plus the [Tauri system prerequisites](https://tauri.app/start/prerequisites/).

```bash
pnpm install
pnpm fetch-uv        # downloads the pinned uv binary the app bundles (src-tauri/binaries/)
pnpm build-wheels    # builds a working xlmhg wheel for this platform (src-tauri/resources/wheels/)
pnpm tauri dev
```

Build installers (`.dmg`/`.app` on macOS, `.msi`/`.exe` on Windows; each built on its own OS, after the
two commands above). The GitHub Actions workflow `.github/workflows/build.yml` does this for Apple Silicon,
Intel Mac and Windows; pushing a `v*` tag creates a draft release.

```bash
pnpm tauri build
```

Backend unit tests (input inspection, validation, progress parsing):

```bash
cd src-tauri && cargo test
```

## End-user setup

Nothing to install and nothing to click. On first launch the app sets up its analysis engine by itself (a banner shows
progress, and failures offer *Try again*). It uses the bundled `uv` to download
a standalone Python 3.10 and install the pinned `mitea-hires` plus the bundled, working xlmhg wheel. All of it
goes into the app's own data folder, and an internet connection is needed once. An existing Python 3.8–3.10
can be used instead under *Settings → Advanced*.

## Workspace layout

```
<workspace>/
  recipes/<id>.json
  logs/commands.jsonl
  projects/<project>/
    project.json
    inputs/<input>.json     inputs/<input>/      (copied data = --data_path)
    runs/<run>.json
    outputs/<run>/<dataset_name>/                (results)
    logs/<run>.log          logs/commands.jsonl
```

See [docs/DECISIONS.md](docs/DECISIONS.md) for open decisions and the upstream gotchas the app handles.
