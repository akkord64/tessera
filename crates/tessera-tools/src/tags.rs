//! Finder tags: read, add and remove, stored exactly as Finder stores them, in the
//! `com.apple.metadata:_kMDItemUserTags` extended attribute as a binary property list of
//! strings, each `Name` or `Name\n<color index>`.
use std::{io, path::Path};

const ATTR: &str = "com.apple.metadata:_kMDItemUserTags";

/// Finder's label colors by the index stored after the newline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    None,
    Gray,
    Green,
    Purple,
    Blue,
    Yellow,
    Red,
    Orange,
}

impl Color {
    pub fn index(self) -> u8 {
        match self {
            Color::None => 0,
            Color::Gray => 1,
            Color::Green => 2,
            Color::Purple => 3,
            Color::Blue => 4,
            Color::Yellow => 5,
            Color::Red => 6,
            Color::Orange => 7,
        }
    }

    pub fn from_index(i: u8) -> Color {
        match i {
            1 => Color::Gray,
            2 => Color::Green,
            3 => Color::Purple,
            4 => Color::Blue,
            5 => Color::Yellow,
            6 => Color::Red,
            7 => Color::Orange,
            _ => Color::None,
        }
    }

    /// The color a standard tag name implies (Finder's built-in tags), if it is one.
    pub fn for_name(name: &str) -> Color {
        match name.trim().to_lowercase().as_str() {
            "gray" | "grey" => Color::Gray,
            "green" => Color::Green,
            "purple" => Color::Purple,
            "blue" => Color::Blue,
            "yellow" => Color::Yellow,
            "red" => Color::Red,
            "orange" => Color::Orange,
            _ => Color::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub color: Color,
}

impl Tag {
    /// A tag by name; the standard color names (Red, Blue, ...) get their Finder color.
    pub fn named(name: &str) -> Tag {
        let name = name.trim().to_string();
        let color = Color::for_name(&name);
        Tag { name, color }
    }

    fn to_stored(&self) -> String {
        if self.color == Color::None { self.name.clone() } else { format!("{}\n{}", self.name, self.color.index()) }
    }

    fn from_stored(s: &str) -> Tag {
        match s.rsplit_once('\n') {
            Some((name, idx)) => Tag { name: name.to_string(), color: Color::from_index(idx.trim().parse().unwrap_or(0)) },
            None => Tag { name: s.to_string(), color: Color::None },
        }
    }
}

fn other<E: std::error::Error + Send + Sync + 'static>(e: E) -> io::Error {
    io::Error::other(e)
}

/// The tags on a file or folder, in Finder's order. No tags (or no attribute) is an empty list.
pub fn read_tags(path: &Path) -> io::Result<Vec<Tag>> {
    let Some(bytes) = xattr::get(path, ATTR)? else { return Ok(vec![]) };
    let strings: Vec<String> = plist::from_bytes(&bytes).map_err(other)?;
    Ok(strings.iter().map(|s| Tag::from_stored(s)).collect())
}

/// Replaces all tags. An empty list removes the attribute, as Finder does.
pub fn write_tags(path: &Path, tags: &[Tag]) -> io::Result<()> {
    if tags.is_empty() {
        return match xattr::remove(path, ATTR) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(93) => Ok(()), // ENOATTR: nothing to remove
            Err(e) => Err(e),
        };
    }
    let strings: Vec<String> = tags.iter().map(Tag::to_stored).collect();
    let mut buf = Vec::new();
    plist::to_writer_binary(&mut buf, &strings).map_err(other)?;
    xattr::set(path, ATTR, &buf)
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Adds a tag unless one with that name (any case) is already there. Returns whether it was added.
pub fn add_tag(path: &Path, tag: &Tag) -> io::Result<bool> {
    let mut tags = read_tags(path)?;
    if tags.iter().any(|t| same_name(&t.name, &tag.name)) {
        return Ok(false);
    }
    tags.push(tag.clone());
    write_tags(path, &tags)?;
    Ok(true)
}

/// Removes the tag with that name (any case). Returns whether one was removed.
pub fn remove_tag(path: &Path, name: &str) -> io::Result<bool> {
    let tags = read_tags(path)?;
    let kept: Vec<Tag> = tags.iter().filter(|t| !same_name(&t.name, name)).cloned().collect();
    if kept.len() == tags.len() {
        return Ok(false);
    }
    write_tags(path, &kept)?;
    Ok(true)
}

/// Whether a file carries a tag of that name (any case).
pub fn has_tag(path: &Path, name: &str) -> bool {
    read_tags(path).map(|t| t.iter().any(|t| same_name(&t.name, name))).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn file() -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f.txt");
        std::fs::write(&p, b"x").unwrap();
        (d, p)
    }

    #[test]
    fn tags_round_trip_with_colors_and_order() {
        let (_d, p) = file();
        assert!(read_tags(&p).unwrap().is_empty());
        assert!(add_tag(&p, &Tag::named("Red")).unwrap());
        assert!(add_tag(&p, &Tag::named("Taxes 2026")).unwrap());
        assert!(add_tag(&p, &Tag { name: "Work".into(), color: Color::Blue }).unwrap());
        let tags = read_tags(&p).unwrap();
        assert_eq!(
            tags,
            vec![
                Tag { name: "Red".into(), color: Color::Red },
                Tag { name: "Taxes 2026".into(), color: Color::None },
                Tag { name: "Work".into(), color: Color::Blue },
            ]
        );
    }

    #[test]
    fn adding_is_idempotent_and_case_insensitive_and_removal_works() {
        let (_d, p) = file();
        assert!(add_tag(&p, &Tag::named("Blue")).unwrap());
        assert!(!add_tag(&p, &Tag::named("blue")).unwrap(), "same tag in another case is a duplicate");
        assert_eq!(read_tags(&p).unwrap().len(), 1);
        assert!(!remove_tag(&p, "Green").unwrap(), "removing a tag that is not there changes nothing");
        assert!(remove_tag(&p, "BLUE").unwrap());
        assert!(read_tags(&p).unwrap().is_empty());
        assert!(xattr::get(&p, ATTR).unwrap().is_none(), "no tags means no attribute, like Finder");
        assert!(write_tags(&p, &[]).is_ok(), "clearing an untagged file is fine");
    }

    #[test]
    fn names_with_special_characters_and_unicode_survive() {
        let (_d, p) = file();
        for n in ["日本語", "needs review ✓", "a/b", "über cool"] {
            assert!(add_tag(&p, &Tag::named(n)).unwrap());
        }
        let names: Vec<_> = read_tags(&p).unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["日本語", "needs review ✓", "a/b", "über cool"]);
        assert!(has_tag(&p, "ÜBER cool") || has_tag(&p, "über cool"), "lookup finds it");
    }

    #[test]
    fn folders_and_missing_files_behave() {
        let d = tempfile::tempdir().unwrap();
        assert!(add_tag(d.path(), &Tag::named("Green")).unwrap(), "a folder can be tagged");
        assert_eq!(read_tags(d.path()).unwrap()[0].color, Color::Green);
        assert!(read_tags(&d.path().join("missing")).is_err());
        assert!(add_tag(&d.path().join("missing"), &Tag::named("Red")).is_err());
        assert!(!has_tag(&d.path().join("missing"), "Red"), "has_tag never errors");
    }

    /// The stored bytes must be what macOS itself reads: a real binary plist in the real attribute.
    #[test]
    fn what_we_write_is_what_the_system_tools_read() {
        let (_d, p) = file();
        add_tag(&p, &Tag::named("Red")).unwrap();
        add_tag(&p, &Tag::named("Project X")).unwrap();

        // The attribute is a binary plist ("bplist" magic), and plutil can parse it.
        let hex = Command::new("xattr").args(["-px", ATTR]).arg(&p).output().unwrap();
        assert!(hex.status.success(), "xattr could not read the attribute: {}", String::from_utf8_lossy(&hex.stderr));
        let bytes: Vec<u8> = String::from_utf8_lossy(&hex.stdout)
            .split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect();
        assert!(bytes.starts_with(b"bplist00"), "not a binary plist: {:?}", &bytes[..bytes.len().min(8)]);
        let dir = tempfile::tempdir().unwrap();
        let plist_file = dir.path().join("tags.plist");
        std::fs::write(&plist_file, &bytes).unwrap();
        let out = Command::new("plutil").args(["-p"]).arg(&plist_file).output().unwrap();
        let shown = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(out.status.success(), "plutil rejected the plist: {}", String::from_utf8_lossy(&out.stderr));
        assert!(shown.contains("Red") && shown.contains("Project X"), "{shown}");
        assert!(shown.contains("\\n6") || shown.contains("Red\n6"), "Red carries Finder's color index 6: {shown}");

        // And the reverse: a plist written by the system tool is understood by us.
        let q = p.with_file_name("g.txt");
        std::fs::write(&q, b"y").unwrap();
        let xml = dir.path().join("sys.plist");
        std::fs::write(&xml, r#"<?xml version="1.0"?><plist version="1.0"><array><string>Green
2</string><string>Later</string></array></plist>"#).unwrap();
        let bin = Command::new("plutil").args(["-convert", "binary1", "-o", "-"]).arg(&xml).output().unwrap();
        assert!(bin.status.success());
        xattr::set(&q, ATTR, &bin.stdout).unwrap();
        assert_eq!(
            read_tags(&q).unwrap(),
            vec![Tag { name: "Green".into(), color: Color::Green }, Tag { name: "Later".into(), color: Color::None }]
        );
    }
}
