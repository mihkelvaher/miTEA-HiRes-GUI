# miTEA-HiRes GUI

Desktop app (macOS + Windows, Tauri 2 + React) for [miTEA-HiRes](https://github.com/EfiHerbst31/miTEA-HiRes).
Run microRNA activity analysis without the command line.

- **Drag & drop** dataset folders (single-cell txt/tsv/10X/pkl or Visium) into a project.
- **Checks before running.** The app inspects files and parameters using the same detection rules as miTEA-HiRes, so problems show up before a long run instead of partway through.
- **Projects.** Each project keeps its own inputs, outputs and logs in the workspace folder.
- **Recipes.** Save every parameter under a name and apply it to other datasets. You can also select several inputs and run them in one batch. Recipes can be exported and imported as JSON.
- **Command log panel.** Every command the app runs (environment setup, copies, analyses) appears with its exact command line, status and output. The log is saved per project.

## Develop

Prerequisites: Node 20+, pnpm, Rust (stable), plus the [Tauri system prerequisites](https://tauri.app/start/prerequisites/).

```bash
pnpm install
pnpm tauri dev
```

Build installers (`.dmg`/`.app` on macOS, `.msi`/`.exe` on Windows; each built on its own OS):

```bash
pnpm tauri build
```

Backend unit tests (input inspection, validation, progress parsing):

```bash
cd src-tauri && cargo test
```

## Runtime requirement

miTEA-HiRes needs **Python 3.8–3.11**, because it pins numpy 1.23 and pandas 1.5.2. On first launch the
Settings dialog lists detected interpreters. It can create a private environment from one of them and
install `mitea-hires` into it.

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
