# Tessera help

Press F1 (or ⌘/) any time to open this screen. Esc closes it. Tab switches between this guide
and the keyboard shortcut map; typing on the map filters it. Every action is also in the command
palette, ⌘⇧P.

## The window

- Left: the sidebar. Favorites and your own bookmarks, Volumes, and the shelf (the drop zone).
- Middle: one or more panes, each with its own tabs, path bar and columns.
- Bottom: the status line. It shows item counts, progress of copies and moves, and messages.

## Mouse

- Click a row to select it. ⌘-click adds or removes one. Shift-click selects a range.
- Double-click opens a folder or a file. A file opens in its default app.
- Right-click a row for its menu: Open, Open With…, Quick Look, Reveal in Finder, Copy Path,
  Compute Hashes, Add to Shelf (the drop zone), Rename, Compress, Add to Favorites, Move to Trash.
  Right-click empty space in a pane for New Folder, Show or Hide Hidden Files, Reload and more.
- Drag rows to the other pane to move them (hold ⌥ to copy), to the sidebar shelf to hold them,
  or out of the window into another app. Drop files from Finder onto a pane or the shelf.
- Click a part of the path bar (the breadcrumb at the top of a pane) to go straight to that
  folder. Click the empty end of the bar to type or paste any path.
- Click a column title to sort by it; click again to reverse.

## Folders in the list

- The arrow beside a folder (or ⌘⌥→) opens it in place: its items show indented underneath.
- With an open folder under the cursor, New Folder (⌘⇧N), New File (⌘N) and pasting from the shelf
  go inside that folder instead of the one you are viewing.
- ⌘N asks for a name; any extension works, and an existing file is never overwritten.
- ⌘⇧S works out the size of the selected items (folders included) and shows it in the Size column.

## Columns

- Drag the left edge of a column title to resize it; the width is saved.
- Right-click the column header (or run "Choose Columns…") to tick which columns show: Modified,
  Created, Accessed, Kind, Size, Extension, Permissions, Tags and Path. "Reset Columns to Default"
  puts back Modified, Kind and Size.
- Name is always first and takes the room that is left. When a pane is too narrow, columns drop
  out from the right so Name never shrinks below about 220 px.
- Click a title to sort by it (Name, Modified, Kind, Size and Extension sort; the others show data
  only). The choice and widths live in `config.json` as `columns` and `column_widths`.

## Saved views

A saved view is a named filter on the folder you are looking at. Create one with "New Saved View…"
(palette) and type `Name: rules`, for example:

    Recent PDFs: ext is pdf AND modified within 14d
    Big files: size > 100mb
    Photos or videos: ext is jpg OR ext is mov

Rules are `name` (contains, excludes, starts, ends, is), `kind` (is folder, file, link), `ext` (is),
`size` (>, <, >=, <= with kb, mb, gb), `modified` (within or older, with h, d, w) and `tag` (has).
Join them with all AND or all OR. The prompt shows what is wrong as you type. Saved views list under
Views in the sidebar: click one to apply it to the active pane, right-click to remove it. A chip
beside the path shows the active view; click it, or run "Clear Saved View", to see everything again.
A view filters the folder being shown; it does not search below it. Views are stored in
`config.json` as `views`, so you can edit them by hand.

## The window

The window resizes like any Mac window; panes and columns reflow. The built-in terminal panel keeps
a fixed size.

## When a name already exists

Copying or moving onto a name that is already there stops and shows both files side by side:
folder, kind, size, dates and a preview. Press S to skip, K to keep both, O to overwrite, Esc to
abort everything, and A first to apply your answer to every remaining clash.

## Jobs and panes

The Jobs button (⌘⌥J) at the bottom right lists every copy, move and transfer with progress and a
Cancel button. The 1 2 3 4 buttons beside it set how many panes sit side by side.

## Favorites and bookmarks

- ⌘⇧B adds the folder under the cursor (or the current folder) to your bookmarks.
- Bookmarks appear in the sidebar under Bookmarks, are saved between launches, and a right-click
  on one removes it.
- "Add Folder to Sidebar Category…" (palette) files a folder under a heading you name, for
  example "Clients" or "2026 Shoots". The heading appears in the sidebar; a new name makes a new
  one, and a heading with no folders left disappears.

## Settings

Open Settings with ⌘, . Settings that stick between launches:

- Hidden files: ⌘⇧. shows or hides them in every pane and tab, and the choice is remembered.
- Theme: ⌘⌥⇧T cycles System, Dark, Light and your own themes (`themes.json`).
- Keymap: ⌘⌥⇧K cycles macOS, Windows and Vim keys.
- Archive browsing: the palette entry "Archive Browsing" switches between listing an archive and
  unpacking a temporary copy.

All of them live in one readable file, `config.json`, in `~/Library/Application Support/Tessera/`:
`show_hidden`, `theme`, `keymap`, `archive_browsing` ("unpack" or "listing"), `window_opacity`
(0.5 to 1.0), `corner_radius` (0 to 16), your `bookmarks` and your own sidebar `categories`.
Run "Open Config File" from the palette to edit it by hand, then "Reload Config" to apply it
without restarting. A mistake in the file is reported on the status line and the file is never
overwritten while it is broken. Older installs that kept one file per setting are imported the
first time. Window transparency and corner roundness also step through levels from the palette
("Window Transparency", "Corner Roundness").

The shelf stays in `shelf.json` and recent folders in `jump.json`.

## Icons

File and folder icons come from the Nerd Fonts glyph set (Font Awesome, Devicons, Seti-UI,
Octicons and Font Logos). Install any Nerd Font, for example `brew install --cask
font-symbols-only-nerd-font`, and restart Tessera. Without one, plain symbols are used.

## Panes, tabs and layouts

Split with ⌘D (right) or ⌘⇧D (down), or pick a layout from the palette (grid, columns, rows and
mixed). ⌘T opens a tab, ⌘W closes it, ⌘⇧T reopens the last closed one. Tabs can be dragged
between panes.

## Files

Copy to the other pane with F5, move with F6 (or drag). Rename, batch rename, new folder, trash
and undo are in the palette. Compute Hashes reports MD5, SHA-1, SHA-256 and BLAKE3.
Compress to Zip with Password writes an AES-256 zip.

## Search, compare and sync

⌘F filters the current folder as you type. ⌘⇧F searches below it and lists the hits. Compare
Folders (⌘⌥D) marks what differs between two panes, and Sync copies it, with a confirmation first.

## Servers

Add a saved SFTP, WebDAV or S3 connection from the palette, then Connect. A remote folder opens
in a pane like a local one. Secrets are kept in the Keychain.

## Terminal

⌘` opens kitty in the current folder. ⌘⇧` toggles a small built-in terminal panel that follows
the folder; ⌃` moves the keys between it and the panes.

## Custom actions

`custom-actions.json` beside the workspace file adds your own commands to the palette and keys.
File names reach them as arguments, never as shell code.
