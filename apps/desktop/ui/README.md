# Evidence Vault desktop UI

Vite + React + TypeScript (strict), no UI kit. Talks to Rust only through `src/api.ts`; every
IPC type is in `src/ipc-types.ts` with the Rust type it mirrors.

```sh
npm install
npm run dev        # http://127.0.0.1:5174 (mock backend when not inside Tauri)
npm run build      # tsc + vite build into dist/
npm run test       # vitest: api mock, reducers, time-zone dates, contrast
npm run lint       # tsc --noEmit + contrast check
npm run contrast   # prints every token pair's contrast ratio in all three looks
node scripts/screenshots.ts   # with dev running: docs/screens/phase2/<look>-<screen>.png
```

## Mock backend (`src/mock/`)

Used automatically when `window.__TAURI_INTERNALS__` is absent. Fictional data only: a
3,000-item timeline (2,860 messages + 140 documents), slow fake jobs with progress.

- Any passphrase or backup password works except the word `wrong`.
- "My iPhone" is an encrypted backup; "Old iPhone" is not; Messages on this Mac asks for
  Full Disk Access.
- `?screen=first|open|home|import|documents|timeline|exhibit|settings` opens that screen
  (the sample case unlocked); `&look=docket|chambers|plain`; `&items=20000` for a bigger case.

## Notes for the Tauri side

- Commands take snake_case argument names: use `#[tauri::command(rename_all = "snake_case")]`.
- Errors reject with `{ code, message }` (`ErrorCode` in `ipc-types.ts`).
- The UI calls `getCurrentWindow().setTitle()` (discreet mode) and the dialog plugin's `open()`,
  and listens to `onDragDropEvent`; the capability file needs `core:window:allow-set-title`,
  `dialog:allow-open` and the default webview event permissions.
- Dev URL `http://127.0.0.1:5174`, built files in `dist/` (relative base).
