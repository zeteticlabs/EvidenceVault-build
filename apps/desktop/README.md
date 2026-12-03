# Evidence Vault desktop app

Tauri 2 app: the React front end is in `ui/`, the Rust backend in `src-tauri/` (crate
`evidence-vault-desktop`, library `desktop`).

## Build

```sh
npm install                     # Tauri CLI
npm --prefix ui install
npm --prefix ui run build
CARGO_TARGET_DIR=../../target-desktop npx tauri build --debug --bundles app
```

The `.app` lands in `target-desktop/debug/bundle/macos/Evidence Vault.app`.

Windows: built, tested and packaged only on GitHub Actions (`.github/workflows/windows.yml`,
branch `windows-port` or a manual run). The per-user NSIS installer (no admin, unsigned: see
`INSTALL-WINDOWS.md` for the SmartScreen step) is the run's `evidence-vault-windows-installer`
artifact. On Windows the assistant runs llama.cpp on the CPU only (AVX2); app data lives under
`%LOCALAPPDATA%\app.evidencevault.desktop`.
`npx tauri dev` runs the Vite dev server (`ui`, port 5174) inside the window.

## Backend layout

- `core.rs`: app state (one unlocked vault, source sessions, jobs, auto-lock, settings).
  No Tauri types, so `tests/flow.rs` drives the whole flow directly.
- `commands.rs`: one thin `#[tauri::command(rename_all = "snake_case")]` per command in
  `ui/src/ipc-types.ts`, run on a blocking worker.
- `types.rs`: IPC shapes, matching `ui/src/ipc-types.ts` field for field.
- `sources.rs`, `documents.rs`, `export.rs`, `review.rs`: mapping onto the library crates.
  The source and export logic is copied from `apps/cli` (not shared yet).

## Where it keeps things

- `settings.json` in the app config folder: settings, recent case folders and names, and the
  number of exhibits per case. No secrets.
- Private work folders (decrypted backup copies) under the app's local data folder `work/`.
  They are deleted when a source closes, when the case locks, and at quit. Anything left
  there after a crash is deleted at the next launch.

## Security

- The CSP allows no remote origins, and navigation is pinned to the app's own pages.
- The webview may use only the app's commands, the dialog's `open`, `set_title` and events.
  It has no fs, shell or opener permission.
- Devtools are on in debug builds only.
- Passphrases are wrapped in `SecretString` when they arrive, and the incoming `String` is
  zeroized.
