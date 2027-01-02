# Performance measurements

## Current desktop app (1.0.0)

The current app is the `desktop/` egui window with WhatsApp handled by a
bundled Node.js/Baileys bridge. On Windows it runs as two processes:
`whats-rs.exe` plus its `node.exe` child, so compare their combined total with
a single-process client.

### Measured on Windows (synthetic, offline)

- **Build:** release binary from `main` (`e06934c`), built with
  `cargo build --locked --release --bin whats-rs`; bridge built from `bridge/`
  with `npm run build` using Node.js 26.3.1 and Baileys 7.3.1.
- **Machine:** Windows 11 x64 (`10.0.26300.0`), Rust 1.96.0, Node.js 26.3.1.
- **State:** idle, unpaired empty `DAK_DATA` profile: window ready, bridge
  started and waiting for a link, no chat history, no call active. Synthetic
  and offline; no WhatsApp account was linked.
- **Method:** three fresh runs. After the window and bridge were ready, waited
  ten seconds and took five samples one second apart through PowerShell
  (`WorkingSet64`, `PrivateMemorySize64` and the `Working Set - Private`
  performance counter). The table is the median of the three run medians
  (combined private working set across runs: 137.5–146.1 MiB).

| Metric (MiB) | `whats-rs.exe` | `node.exe` bridge | Combined |
|---|---:|---:|---:|
| Private working set (Task Manager "Memory") | 85.2 | 54.4 | **139.7** |
| Working set (includes shared / file-backed pages) | 136.1 | 101.1 | 237.5 |
| Private bytes (committed) | 159.4 | 319.3 | 478.1 |

### Compared with ZapFast

whats-rs's interface is imported from [ZapFast](https://github.com/crmne/zapfast),
which runs its WhatsApp engine (`whatsapp-rust`) inside the same Rust process.
whats-rs runs WhatsApp in the Node.js/Baileys child process instead, so its
total is the sum of both processes.

ZapFast's published benchmarks (Arch Linux,
Hyprland, 1280 × 800, linked account with real chats, median of four paired
runs, 15 September 2026) report **150.0 MB** idle PSS (143.1 MiB) for ZapFast
0.13.1 and about **200 MB** idle for 0.16. That is a different OS, metric (PSS
vs Windows working set/private working set) and profile state (linked chats vs
our empty unpaired profile), so this is a ballpark rather than a like-for-like
benchmark. Our synthetic combined private working set (about 140 MiB) is in
the same range as ZapFast's published idle figures; our combined working set
including shared pages is higher (about 238 MiB). Linked history, media and
calls add memory to both apps.

`Private working set` is the number Windows Task Manager shows in its Memory
column and the most useful figure for comparing desktop clients on Windows.
Numbers vary with Windows version, display scale, theme, open chats, history
size and connection state.

## First client (1.0.0-rc, removed after 1.0.0)

> These numbers are from the first client (`1.0.0-rc`), which was removed after
> 1.0.0. They do not describe the current app.

whats-rs is built to stay light. These are real measurements from the
standalone Windows executable, not estimates.

## Test setup

- **Build:** `dist\whats-rs.exe` produced by `packaging\package.ps1` (53.5 MB,
  compressed embedded runtime).
- **Machine:** Windows x64 desktop, Rust 1.96, Node.js 26.3.1, Baileys 7.3.0.
- **State:** IDLE — window ready, local database opened, bundled bridge started
  and waiting for a WhatsApp link. No chat history loaded, no call active.
- **Method:** the executable was copied to a clean temporary folder and launched
  with an empty `DAK_DATA` profile, then measured through PowerShell after six
  seconds of idle time. Only the `whats-rs` process and the Node process whose
  path lives under that temporary profile were counted.

## Results

| Metric | Native app (`whats-rs`) | Bundled bridge (`node.exe`) | Combined |
|---|---:|---:|---:|
| Private working set (Task Manager "Memory") | 11.7 MB | 51.9 MB | **63.6 MB** |
| Working set (includes shared / file-backed pages) | 77.1 MB | 96.6 MB | 173.7 MB |
| Private bytes (committed) | 12.6 MB | 317.0 MB | — |
| Executable size on disk | — | — | **53.5 MB** |

The native app's private working set is about **12 MB**. Most of its 77 MB total
working set is the compressed embedded runtime mapped from the executable while
it is unpacked on first launch; Windows can discard those pages under memory
pressure. The Node bridge reports a larger working set than its private working
set for the same reason (shared V8/JIT and binary pages).

`Private working set` is the number Windows Task Manager shows in its Memory
column, and the most useful figure for comparing desktop clients.

> The calls feature adds a native WebRTC library (`node-datachannel`) to the
> bridge. Idle numbers above have no call active; an active voice or video call
> will naturally use more memory for media and video frames.

## Why it stays small

- **No Chromium or Electron.** The interface is Rust with `iced` and the CPU
  `tiny-skia` renderer. The custom `vendor/iced_tiny_skia` patch also redraws
  only regions that changed, which cuts CPU work while scrolling and typing.
- **Bounded bridge runtime.** The Node process runs with
  `--max-semi-space-size=1 --optimize-for-size --max-old-space-size=256`, and
  the app keeps a single bridge connection per profile.
- **Bounded UI caches.** Decoded avatars are capped (96 entries), group faces
  are limited to recent writers, QR decoding and image decoding are bounded, and
  the chat page keeps at most 1,500 nearby rows in memory at once.
- **SQLite on disk.** History is not held in RAM; pages and search results are
  streamed from `dak.db`.
- **Compressed single-file bundle.** Node, the bridge and its helpers are stored
  as one DEFLATE archive inside the `.exe` instead of an installer directory.

## Reproduce

```powershell
.\packaging\package.ps1
.\packaging\smoke.ps1   # prints working set for both processes
```

For detailed counters, measure the `whats-rs` process and the bundled `node`
child while the app is idle. Numbers vary with Windows version, theme, open
chats, history size and connection state.
