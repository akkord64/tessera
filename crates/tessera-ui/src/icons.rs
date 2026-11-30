//! File and folder icons from the Nerd Fonts glyph set, which bundles the icon fonts people
//! reach for: Font Awesome, Devicons, Seti-UI, Octicons and Font Logos. Each glyph is a private-use
//! code point drawn with a Nerd Font installed on the Mac; when none is installed the view falls
//! back to plain glyphs (see `find_font`).
use tessera_fs::Entry;

/// A glyph and the color to draw it in (0xRRGGBB, independent of the theme: icon colors carry
/// meaning, like a blue folder or a yellow script).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icon {
    pub glyph: char,
    pub color: u32,
}

const fn ic(glyph: char, color: u32) -> Icon {
    Icon { glyph, color }
}

const FOLDER: u32 = 0x6CA6F2;
const CODE: u32 = 0x8BD5CA;
const DOC: u32 = 0xA6ADC8;
const MEDIA: u32 = 0xF5C2E7;
const ARCHIVE: u32 = 0xFAB387;
const WARN: u32 = 0xF9E2AF;

/// Picks the installed font to draw icons with, if any. `names` is every installed family.
/// The glyph-only "Symbols Nerd Font" files are skipped on purpose: GPUI refuses a font that has
/// no letter `m` (found by running the app), so only the patched text fonts (Hack, JetBrains
/// Mono, Fira Code… "Nerd Font") work. The monospaced variant is preferred for even glyph cells.
pub fn find_font(names: &[String]) -> Option<String> {
    let mut nerd: Vec<&String> = names.iter().filter(|n| n.contains("Nerd Font") && !n.contains("Symbols")).collect();
    nerd.sort_by_key(|n| (!n.ends_with("Mono"), n.len()));
    nerd.first().map(|n| (*n).clone())
}

/// The icon for a row. Folders are told apart by name (Downloads, .git, node_modules…), files by
/// extension, then by well-known whole names (Dockerfile, Makefile, LICENSE…).
pub fn icon_for(e: &Entry) -> Icon {
    let name = e.name.to_string_lossy();
    let lower = name.to_lowercase();
    if e.is_dir() {
        return folder_icon(&lower);
    }
    if e.kind == tessera_fs::Kind::Symlink {
        return ic('\u{f0c1}', CODE); // fa link
    }
    if let Some(i) = by_name(&lower) {
        return i;
    }
    let ext = std::path::Path::new(&lower).extension().and_then(|x| x.to_str()).unwrap_or("");
    by_extension(ext).unwrap_or_else(|| if lower.starts_with('.') { ic('\u{f013}', DOC) } else { ic('\u{f15b}', DOC) })
}

fn folder_icon(lower: &str) -> Icon {
    match lower {
        ".git" => ic('\u{f1d3}', 0xF38BA8),          // fa git
        "node_modules" => ic('\u{e718}', 0xA6E3A1),  // dev nodejs
        "desktop" => ic('\u{f108}', FOLDER),         // fa desktop
        "downloads" => ic('\u{f019}', FOLDER),       // fa download
        "documents" => ic('\u{f15c}', FOLDER),       // fa file_text
        "pictures" | "photos" => ic('\u{f03e}', FOLDER), // fa picture
        "music" => ic('\u{f001}', FOLDER),           // fa music
        "movies" | "videos" => ic('\u{f008}', FOLDER), // fa film
        "applications" => ic('\u{f135}', FOLDER),    // fa rocket
        "library" => ic('\u{f02d}', FOLDER),         // fa book
        "public" => ic('\u{f0ac}', FOLDER),          // fa globe
        "src" | "source" | "sources" => ic('\u{f121}', FOLDER), // fa code
        "target" | "build" | "dist" | "out" => ic('\u{f487}', 0x9399B2), // oct package
        "docs" | "doc" => ic('\u{f02d}', FOLDER),
        "tests" | "test" | "spec" => ic('\u{f0c3}', FOLDER), // fa flask
        _ => ic('\u{f07b}', FOLDER),                 // fa folder
    }
}

fn by_name(lower: &str) -> Option<Icon> {
    Some(match lower {
        "dockerfile" | "docker-compose.yml" | "docker-compose.yaml" | "compose.yaml" => ic('\u{e7b0}', 0x74C7EC), // dev docker
        "makefile" | "cmakelists.txt" | "justfile" => ic('\u{f085}', WARN),                                   // fa cogs
        "license" | "licence" | "copying" => ic('\u{f0e3}', DOC),                                            // fa legal
        "readme" | "readme.md" | "readme.txt" => ic('\u{f48a}', 0x89B4FA),                                    // oct book
        ".gitignore" | ".gitattributes" | ".gitmodules" => ic('\u{e702}', 0xF38BA8),                          // dev git
        "cargo.toml" | "cargo.lock" => ic('\u{e7a8}', 0xFAB387),                                             // dev rust
        "package.json" | "package-lock.json" | "yarn.lock" | "pnpm-lock.yaml" => ic('\u{e71e}', 0xA6E3A1),   // dev npm
        ".ds_store" => ic('\u{f179}', DOC),                                                                  // fa apple
        ".zshrc" | ".bashrc" | ".profile" | ".zprofile" | ".bash_profile" => ic('\u{f489}', 0xA6E3A1),       // oct terminal
        _ => return None,
    })
}

fn by_extension(ext: &str) -> Option<Icon> {
    Some(match ext {
        // Source code: Devicons, Seti-UI and Font Awesome
        "rs" => ic('\u{e7a8}', 0xFAB387),
        "py" | "pyw" => ic('\u{e73c}', 0xF9E2AF),
        "js" | "mjs" | "cjs" => ic('\u{e74e}', 0xF9E2AF),
        "ts" | "tsx" => ic('\u{e628}', 0x89B4FA),
        "jsx" => ic('\u{e7ba}', 0x74C7EC),
        "html" | "htm" => ic('\u{e736}', 0xFAB387),
        "css" => ic('\u{e749}', 0x89B4FA),
        "scss" | "sass" => ic('\u{e74b}', 0xF5C2E7),
        "go" => ic('\u{e626}', 0x74C7EC),
        "java" | "jar" => ic('\u{e738}', 0xF38BA8),
        "rb" => ic('\u{e739}', 0xF38BA8),
        "php" => ic('\u{e73d}', 0xB4BEFE),
        "swift" => ic('\u{e755}', 0xFAB387),
        "c" | "h" => ic('\u{e61e}', 0x89B4FA),
        "cpp" | "cc" | "hpp" | "cxx" => ic('\u{e61d}', 0x89B4FA),
        "lua" => ic('\u{e620}', 0x89B4FA),
        "sh" | "zsh" | "bash" | "fish" | "command" => ic('\u{f489}', 0xA6E3A1),
        "vim" => ic('\u{e62b}', 0xA6E3A1),
        "sql" | "db" | "sqlite" | "sqlite3" => ic('\u{f1c0}', CODE),
        // Data and config
        "json" | "jsonc" => ic('\u{e60b}', WARN),
        "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg" | "plist" | "env" => ic('\u{e615}', 0x9399B2),
        "xml" | "svg" => ic('\u{f1c9}', 0xFAB387),
        "csv" | "tsv" => ic('\u{f1c3}', 0xA6E3A1),
        "lock" => ic('\u{f023}', 0x9399B2),
        // Documents
        "md" | "markdown" | "mdx" => ic('\u{e73e}', 0x89B4FA),
        "txt" | "log" | "rtf" => ic('\u{f15c}', DOC),
        "pdf" => ic('\u{f1c1}', 0xF38BA8),
        "doc" | "docx" | "pages" | "odt" => ic('\u{f1c2}', 0x89B4FA),
        "xls" | "xlsx" | "numbers" | "ods" => ic('\u{f1c3}', 0xA6E3A1),
        "ppt" | "pptx" | "key" | "odp" => ic('\u{f1c4}', 0xFAB387),
        "epub" | "mobi" => ic('\u{f02d}', DOC),
        // Media
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "bmp" | "tiff" | "ico" | "raw" => ic('\u{f1c5}', MEDIA),
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "aiff" => ic('\u{f1c7}', MEDIA),
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" => ic('\u{f1c8}', MEDIA),
        "ttf" | "otf" | "woff" | "woff2" => ic('\u{f031}', DOC),
        // Archives and disk images
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" => ic('\u{f1c6}', ARCHIVE),
        "dmg" | "iso" | "img" => ic('\u{f0a0}', ARCHIVE),
        // Apple and system
        "app" => ic('\u{f179}', 0xB4BEFE),
        "pkg" => ic('\u{f487}', ARCHIVE),
        "exe" | "msi" => ic('\u{e70f}', 0x74C7EC),
        "pem" | "crt" | "cer" | "p12" | "pub" | "asc" | "gpg" | "age" => ic('\u{f084}', WARN),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use tessera_fs::{Entry, Kind};

    fn entry(name: &str, kind: Kind) -> Entry {
        Entry { name: OsString::from(name), path: name.into(), kind, size: 0, modified: None, hidden: name.starts_with('.') }
    }

    #[test]
    fn folders_files_and_special_names_get_their_own_icons() {
        assert_eq!(icon_for(&entry("Downloads", Kind::Dir)).glyph, '\u{f019}');
        assert_eq!(icon_for(&entry("random", Kind::Dir)).glyph, '\u{f07b}');
        assert_eq!(icon_for(&entry(".git", Kind::Dir)).glyph, '\u{f1d3}');
        assert_eq!(icon_for(&entry("main.rs", Kind::File)).glyph, '\u{e7a8}');
        assert_eq!(icon_for(&entry("PHOTO.JPG", Kind::File)).glyph, '\u{f1c5}', "extensions are case-blind");
        assert_eq!(icon_for(&entry("Dockerfile", Kind::File)).glyph, '\u{e7b0}', "whole names win over extensions");
        assert_eq!(icon_for(&entry("mystery", Kind::File)).glyph, '\u{f15b}');
        assert_eq!(icon_for(&entry(".secretrc", Kind::File)).glyph, '\u{f013}', "unknown dotfiles read as config");
        assert_eq!(icon_for(&entry("link", Kind::Symlink)).glyph, '\u{f0c1}');
    }

    #[test]
    fn every_icon_is_a_private_use_glyph_so_it_cannot_be_mistaken_for_text() {
        for ext in ["rs", "py", "js", "ts", "md", "pdf", "zip", "png", "mp3", "mp4", "json", "toml", "sh", "dmg"] {
            let g = by_extension(ext).unwrap().glyph as u32;
            assert!((0xE000..=0xF8FF).contains(&g), "{ext} uses U+{g:04X}");
        }
    }

    #[test]
    fn the_icon_font_is_found_by_preference() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(find_font(&names(&["Menlo", "Hack Nerd Font", "Hack Nerd Font Mono"])), Some("Hack Nerd Font Mono".into()));
        assert_eq!(
            find_font(&names(&["Symbols Nerd Font Mono", "Hack Nerd Font Mono"])),
            Some("Hack Nerd Font Mono".into()),
            "the glyph-only Symbols font has no letters and GPUI cannot load it"
        );
        assert_eq!(find_font(&names(&["Menlo", "Helvetica"])), None, "no Nerd Font: the view falls back to plain glyphs");
    }
}
