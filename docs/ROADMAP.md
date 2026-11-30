# Tessera roadmap

Working name: **Tessera** (a mosaic of panes). Rename freely.

Each milestone ends with a usable build and named exit checks. The order retires the biggest risks first: GPUI stability and native macOS integration come before features.

## M0 · Spike: prove the stack (1–2 weeks)

Throwaway code whose only job is to answer the risky questions.

- Pin one GPUI source (the new standalone `gpui` if it has shipped, else `gpui-pre` via GPUI Kit) and build a window on Metal.
- Virtualized list of a 1,000,000-entry synthetic folder.
- Outbound drag of a file from a GPUI view into Finder, and inbound drop from Finder.
- Quick Look panel opened on the selected file through `objc2`.
- FSEvents watcher updating the list live while 10k files are created.

**Exit:** scrolls the 1M list at a steady 60 fps on the M4 (frame timer; 60 confirmed 2026-11-29, 120 dropped by the maintainer), drag both ways works, Quick Look opens, live update lands within 200 ms. Any failure gets a written workaround or a stack change before M1.

## M1 · One great pane (3–4 weeks)

- Core crate split: `tessera-fs` (listing, watching, metadata), `tessera-ops` (operations), `tessera-ui` (GPUI views), `tessera-app`.
- List view with sortable, resizable columns (name, size, kind, modified, tags); icons and thumbnails from the system, cached.
- Breadcrumb address bar with typed paths and autocomplete; back, forward, up.
- Sidebar: favorites, volumes, iCloud, recent.
- Filter-as-you-type, hidden-file toggle, selection model (range, toggle, select by pattern).
- Open, Open With, reveal in Finder, copy path.

**Exit:** daily-drivable for browsing a home folder; 100k-entry folder opens in under 300 ms.

## M2 · Panes, tabs, layouts (3 weeks): QSpace parity on layout

- Arbitrary tiling splits (horizontal and vertical, any count), keyboard focus moves between panes.
- Tabs per pane: pin, reorder, drag to another pane or window, drag to an edge to split, reopen closed.
- QSpace-style preset layouts (all 12) as one-key shortcuts.
- Maximize and restore one pane.
- Workspaces and tab groups: save and restore everything, restored on launch.
- Columns and Icons views alongside List.

**Exit:** every QSpace layout reproducible; a 6-pane workspace survives quit and relaunch exactly.

## M3 · The transfer engine (3–4 weeks)

- Copy, move, duplicate, rename, new folder, new file from templates, Trash with Put Back, permanent delete behind a confirm.
- Background job queue: pause, resume, cancel, reorder; per-job progress and speed; survives one failing file.
- Conflict rules (skip, replace, keep both, replace if newer) set once per job.
- Optional checksum verification after copy (BLAKE3).
- Undo for rename, move and trash.
- Preserves xattrs, tags, ACLs and resource forks (`copyfile(3)`).

**Exit:** copying 50 GB of mixed files matches Finder's speed within 10 % and verifies byte for byte; a pulled USB drive mid-copy fails one job cleanly without crashing.

## M4 · Preview and search (2–3 weeks)

- Side preview pane: images, PDF, text and code with syntax colors, Markdown; editable text and Markdown.
- Quick Look on Space.
- Spotlight search (`NSMetadataQuery`) scoped to a pane or global; fuzzy jump-to-folder from recent and frecency history.
- Command palette listing every action.

**Exit:** Space previews any common type; a global search returns first results in under 500 ms.

## M5 · Power tools (4 weeks): beat QSpace's paid extras

- Sync Select (matching, unique, newer, different, selected-on-other-side).
- Folder compare and one- or two-way sync with a dry-run preview.
- Batch rename: stacked rules, regex, counters, dates, case, live preview, undo.
- Hashes: MD5, SHA family, CRC32, BLAKE3, with compare.
- Archives browsed as folders (libarchive), create zip and 7z.
- Shelf: a drop zone collecting files from anywhere, with bulk actions.
- Finder tags: view, filter, add and remove.

**Exit:** each feature checked against its QSpace counterpart on the same test folders.

## M6 · Remote and cloud (4 weeks): included, not upsold

- Connections through OpenDAL: SFTP, FTP, WebDAV, S3 and compatible, Google Drive, OneDrive, Dropbox.
- SMB, NFS and AFP through macOS mounting (`NetFS`), so they act like local volumes.
- Saved connections with secrets in the macOS Keychain, never on disk.
- Remote panes use the same transfer engine, with resume.
- File Provider and iCloud download status in every view.

**Exit:** copy a 5 GB folder from the Proxmox lab over SFTP and to an S3 bucket, pause and resume both, verify checksums.

## M7 · Make it yours (3 weeks)

- Keymaps: macOS default, Windows-style, and an optional modal (vim-like) mode; every action rebindable.
- Themes (light, dark, custom), toolbar and context-menu editor.
- Embedded terminal pane that follows the active folder (`alacritty_terminal`). **Built 2026-11-29** as a fixed-size text panel; colors, resize, scrollback, selection and paste are not done.
- Custom actions: run a shell command or script on the selection, with placeholders.
- Plugin layer decision (WASM vs Lua) made here, not earlier. **Decided 2026-11-29: WASM**, on measured containment (see `docs/PLUGINS.md`); building the host API is not started.

## M8 · Ship (2–3 weeks)

- Signed and notarized direct download, Sparkle-style auto-update, crash reporting.
- Full Disk Access onboarding, VoiceOver pass, localization scaffold.
- Performance suite in CI: 1M-entry scroll, 100k open, 50 GB copy.

## Rough total

About 8–9 months part-time to M8; M0 to M2 (a usable multi-pane browser) in roughly 2 months.

## Standing risks

- ⚠️ **GPUI churn.** The standalone split is weeks old and unversioned. Pin exactly one source and keep GPUI behind `tessera-ui` so the core crates never import it.
- **Accessibility.** GPUI's VoiceOver support is thinner than AppKit's; budget real time in M8.
- **Outbound drag and Quick Look** need AppKit glue that GPUI does not provide; M0 proves both.
- **Sandbox.** The App Store sandbox blocks a real file manager, so plan on direct distribution only.
