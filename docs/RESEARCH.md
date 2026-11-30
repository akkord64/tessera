# Competitive research — macOS multi-pane file managers

Researched 2026-11-28. Prices and versions come from vendor pages and 2026 roundups (sources at the bottom); several roundups are written by competing vendors, so pane counts and prices vary slightly between sources.

## The field

| App | Model | Panes | Remote | Price | Status |
|---|---|---|---|---|---|
| **QSpace Pro** | Native (Cocoa), closed | 1–4 panes, 12 layouts, tabs per pane | Paid extension: FTP, SFTP, WebDAV, SMB, NFS, AFP, S3, Dropbox, OneDrive, GDrive | $29.99 list (often $13.99), extensions extra | Active: 7.0.4, macOS 10.15+ |
| **ForkLift 4** | Native, closed | 2 panes + tabs | Built in: SFTP, FTP, WebDAV, S3, SMB, cloud; folder sync | $19.95 (1 yr updates) | Active: 4.7.7 (Oct 2026), macOS 14.6+ |
| **Path Finder 26** | Native, closed | Dual pane, shelves | Limited | ~$30/yr subscription | Active |
| **Marta** | Native Swift, free | Dual pane | Archives, little remote | Free | Stalled: 0.8.2, last release July 2024 |
| **Commander One** | Native, freemium | Dual pane | Pro tier: FTP/SFTP/cloud/S3 | Free / Pro paid | Active |
| **Nimble Commander** | Native, open source | Dual pane, Norton-style | SFTP/FTP/WebDAV/Dropbox | Free | Active |
| **COSMIC Files** | Rust + Iced, Linux | Tabs, split | Network via GVfs | Free | Linux only; proof Rust file managers ship |

No GPUI-based file manager turned up in search. The niche is open.

## QSpace Pro — the parity checklist

This is the feature surface we have to match or beat.

**Layout and navigation**
- Split one window into up to 4 independent panes across 12 preset layouts; each pane has its own path, view mode, sort and tabs.
- Tabs per pane: pin, drag a tab to a pane edge to split, move tabs between windows, reopen closed tab.
- Tab Groups (save and restore a pane's tabs) and Workspaces (save the whole layout with every path).
- Maximize or minimize one pane.
- Interactive breadcrumb address bar with typed paths and autocomplete; back and forward history.
- Sidebar of locations and favorites with custom groups.

**Views**
- List, Columns and Icons views; File Provider (iCloud, cloud drives) download progress shown inline.
- Side preview pane that can edit text and Markdown.

**Operations**
- Copy and move by drag between panes; create files from templates.
- **Sync Select:** select items in one pane by comparing with the other (matching, unique, newer, different, selected-on-other-side).
- Folder compare and sync.
- File hashes: MD5, SHA-1/224/256/384/512, CRC32, with compare.
- Open the current folder in a terminal or editor of your choice.

**Search**
- Filter-as-you-type within a pane; global search through the Spotlight index.

**Extensions (paid)**
- Archiver: browse rar, zip, 7z, tar, gz, bz2, xz, lzma, lz4 as folders.
- Server connections: 20+ protocols and clouds, drag and drop between remote and local.
- Stash Shelf: collect files from local, remote, web or clipboard, then copy, move, rename, hash or share them.
- Advanced batch rename with rule stacking, regex and live preview.

**Customization**
- Toolbars, context menus, hotkeys, sidebar groups, colors and icons; one-click Windows keybindings.

## Where the field is weak — our openings

1. **Speed on huge folders.** Cocoa table views struggle at 100k+ entries and with live updates. A GPU-rendered, virtualized list that stays at 120 fps on a million-entry folder is a visible, demoable win.
2. **Keyboard and command palette.** Only Marta is keyboard-first, and it's stalled. A Zed-style command palette, fuzzy jump-to-anything (nucleo) and an optional modal keymap is an unclaimed space for power users.
3. **Free-form tiling.** QSpace caps at 4 panes in presets. Zed-style arbitrary splits (any number, any direction) with saved workspaces goes past it.
4. **Remote included, not upsold.** QSpace and Commander One charge extra. OpenDAL gives us S3, SFTP, WebDAV, GDrive, OneDrive and Dropbox through one Rust API.
5. **A real transfer engine.** Queued, pausable, resumable copies with conflict rules and verified checksums. Every competitor treats this as a progress dialog.
6. **Integrated terminal pane** that follows the active pane's folder (Marta has it; QSpace only launches an external one).
7. **Scriptability.** A small, safe scripting or plugin layer for custom actions (Marta has Lua; QSpace has none).

## Technology landscape

**GPUI (Zed's UI framework)**
- Zed announced on 2026-11-23 that GPUI is moving to its own repo (`zed-industries/gpui`) with a fresh crates.io release "in the following weeks". The last crates.io `gpui` is 0.2.2 (Oct 2025); version and feature set of the new release are not announced.
- Longbridge's **GPUI Kit** (formerly gpui-component, Apache-2.0) is the most complete widget set: virtualized tables with resizable and sortable columns tested to hundreds of thousands of rows, virtual lists with variable row heights, tree view, dock layouts, a code editor, themes. Latest `gpui-component` 0.10.0 (2026-11-16) pins `gpui-pre =0.3.12`. Its README already shows 0.12, so check crates.io before pinning.
- ⚠️ Mixing GPUI sources (gpui-pre, git, a fork) loads two copies of the crate and types stop matching. Pick one source and pin it.
- macOS rendering is Metal; GPUI is what Zed ships on macOS, so text, IME and HiDPI are production-grade.

**macOS integration we need (via `objc2` crates)**
- File events: FSEvents (`notify` crate or direct `fsevent-sys`).
- Thumbnails and icons: `QLThumbnailGenerator`, `NSWorkspace.icon(forFile:)`; Quick Look panel via `QLPreviewPanel`.
- Spotlight search: `NSMetadataQuery`.
- Finder tags and colors: `com.apple.metadata:_kMDItemUserTags` xattr / `NSURLTagNamesKey`.
- Trash with Put Back: `NSFileManager.trashItem`.
- Drag and drop to and from Finder and other apps: `NSPasteboard` file URLs (GPUI handles inbound file drops; outbound drag is a risk to probe).
- File Provider / iCloud status: `NSURLUbiquitousItem*` resource keys.
- Full Disk Access prompt and permission handling; direct distribution with notarization (App Store sandbox would cripple a file manager).

**Rust crates worth building on**
- `jwalk` or `ignore` for parallel directory walks; `nucleo` for fuzzy matching (from Helix).
- `opendal` for remote and cloud backends; `russh` for SFTP if OpenDAL's SFTP falls short; SMB through macOS's own mount (`NetFS`) rather than a Rust SMB client.
- `compress-tools` (libarchive) for browsing archives; `zip`, `sevenz-rust` as pure-Rust fallbacks.
- `trash`, `blake3`, `sha2`, `md-5`, `crc32fast` for hashing; `syntect` or tree-sitter for text preview; `image` for raster preview.
- `alacritty_terminal` for an embedded terminal pane (Zed uses it).

## Sources

- [QSpace official site](https://qspace.awehunt.com/en-us/index.html)
- [QSpace changelog](https://qspace.awehunt.com/en-us/changelog.html)
- [QSpace on the App Store](https://apps.apple.com/us/app/qspace/id1469774098?mt=12)
- [Shuffle: best Finder alternatives 2026](https://www.shuffleapp.co/blog/best-finder-alternatives-macos)
- [FloqFiles: best Finder alternatives 2026](https://floqfiles.dullware.com/blog/best-finder-alternatives-mac/)
- [Pizazoo: 12 apps compared](https://pizazoo.com/blog/finder-alternatives-mac/)
- [ForkLift on Wikipedia](https://en.wikipedia.org/wiki/ForkLift_(file_manager))
- [Commander One on Wikipedia](https://en.wikipedia.org/wiki/Commander_One)
- [How-To Geek: best Finder alternatives](https://www.howtogeek.com/best-finder-alternatives-for-mac/)
- [AlphaSignal: Zed breaks GPUI out of its monorepo](https://alphasignal.ai/news/zed-breaks-gpui-out-of-its-editor-monorepo-into-a-standalone-rust-package)
- [gpui-component on lib.rs](https://lib.rs/crates/gpui-component)
- [GPUI Kit on GitHub](https://github.com/longbridge/gpui-kit)
