# Tessera

A keyboard-first, multi-pane file manager for macOS, written in Rust on [GPUI](https://www.gpui.rs/)
(Metal). Several folders in one window, tabs in every pane, a command palette for every action, and
copies that are verified byte for byte.

> **Status: alpha.** It runs and is tested, but it is young software that moves files. Read
> [What is not proven](#what-is-not-proven) before trusting it with data you cannot replace.
> macOS 15 or later, Apple silicon is the only hardware it has been run on.

## What it does

- **Panes and tabs.** 1 to 4 panes with 12 layouts, tabs in each pane, a workspace that comes back
  after a relaunch, a pane-count switcher.
- **Lists that scale.** A synthetic 1,000,000-row folder scrolls at a steady 60 fps in the spike;
  100,000 entries list in about 210 ms warm.
- **Columns.** Name plus any of Modified, Created, Accessed, Kind, Size, Extension, Permissions,
  Tags and Path. Drag a column border to resize, right-click the header to choose. Widths and the
  choice are saved. Folders can be opened in place in the list.
- **Saved views.** Named filters such as `Recent PDFs: ext is pdf AND modified within 14d`, listed
  in the sidebar.
- **Safe copying.** A job engine with pause, resume, cancel and per-file failure isolation; optional
  BLAKE3 verify; `clonefile` fast path; xattrs and Finder tags kept. A name clash stops and shows
  both files side by side (skip, keep both, overwrite, apply to all).
- **Tools.** Hashes (eight algorithms), batch rename with stacked rules and undo, folder compare and
  sync (dry run first), search below a folder, filter by name or tag.
- **Archives.** Zip, tar, tar.gz; AES-256 zips with a password; a listing-only mode that reads an
  archive's index without unpacking.
- **Remote panes.** SFTP, WebDAV and S3 through OpenDAL, with secrets kept in the Keychain. Uploads
  and downloads run through the same job engine and resume.
- **Shelf, favorites, Open With, Quick Look, built-in terminal panel** (and a shortcut to open kitty).
- **Keymap schemes** (macOS, Windows, Vim), custom actions, themes and one readable
  `config.json` for every setting.

Press **F1** in the app for the guide and the full shortcut map, or read
[docs/HELP.md](docs/HELP.md) and [docs/SHORTCUTS.md](docs/SHORTCUTS.md).

## Build and run

You need macOS 15+, Xcode with the Metal toolchain, and a current stable Rust.

```bash
cargo build --release -p tessera-app
target/release/tessera [folder]          # run it
scripts/bundle.sh                        # build target/bundle/Tessera.app and code-sign it
cargo test --workspace                   # the test suite
```

`scripts/bundle.sh` signs with `$SIGN_IDENTITY`, else a "Developer ID Application" certificate, else an
"Apple Development" one. A Development signature runs on your own Mac only. To notarize, store a
`notarytool` profile and set `NOTARY_PROFILE`; that path exists in the script but has never been run.

File and folder icons use a [Nerd Font](https://www.nerdfonts.com/) if one is installed (for example
Hack Nerd Font Mono); without one it falls back to plain symbols. Settings live in
`~/Library/Application Support/Tessera/config.json`.

## Layout of the code

| Crate | Role |
|---|---|
| `tessera-fs` | Directory listing, natural sort, FSEvents watcher |
| `tessera-ops` | Job engine: copy, move, delete, verify, remote transfer trait |
| `tessera-core` | Panes, layout, actions and keymaps, config, columns, views (no UI) |
| `tessera-tools` | Hashes, batch rename, compare and sync, tags |
| `tessera-archive` | Zip and tar, passwords |
| `tessera-remote`, `tessera-secrets` | OpenDAL remote access; Keychain-backed connections |
| `tessera-term` | PTY terminal backend |
| `tessera-ui`, `tessera-app` | GPUI views and the binary (the only crates that depend on GPUI) |

Decisions, acceptance criteria and a dated progress log are in [ISA.md](ISA.md); the roadmap is in
[docs/ROADMAP.md](docs/ROADMAP.md), competitor research in [docs/RESEARCH.md](docs/RESEARCH.md).

## What is not proven

Honest list, from the project's own log:

- Real SFTP and S3 servers have not been tested; the remote engine is tested against OpenDAL's
  filesystem service.
- Copy throughput against Finder, cold-cache listing time and drag-and-drop with Finder are not
  measured or only tested through a headless test platform.
- The app is not notarized and has no auto-update; VoiceOver and localization are not done.
- Only some screens were checked by eye on a real display; the rest are covered by window tests that
  do not rasterize pixels.
- Most interface text is English only and hard-coded.

## Contributing

Issues and pull requests are welcome. Run `cargo test --workspace` before sending one, add a test
for behaviour you change, and keep GPUI out of every crate except `tessera-ui` and `tessera-app`
(`scripts/check-gpui-deps.sh` checks this). Tessera is not affiliated with QSpace, ForkLift, Cosmil
or any other file manager mentioned in the research notes.

## License

[MIT](LICENSE). GPUI and the other dependencies keep their own licenses; they have not been audited
as a set (`cargo deny` has not been run).
