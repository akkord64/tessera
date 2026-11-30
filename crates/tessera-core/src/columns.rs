//! The columns a list can show. Name is always first and flexible; the others are chosen by the
//! user, ordered by the config, and resizable.
use tessera_fs::{Entry, SortKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Column {
    Name,
    Modified,
    Created,
    Accessed,
    Kind,
    Size,
    Extension,
    Permissions,
    Tags,
    Path,
}

/// Every column, in the order the chooser lists them.
pub const ALL: [Column; 10] = [
    Column::Name,
    Column::Modified,
    Column::Created,
    Column::Accessed,
    Column::Kind,
    Column::Size,
    Column::Extension,
    Column::Permissions,
    Column::Tags,
    Column::Path,
];

/// What a fresh install shows after Name.
pub const DEFAULT: [Column; 3] = [Column::Modified, Column::Kind, Column::Size];

impl Column {
    /// The name used in config.json.
    pub fn key(self) -> &'static str {
        match self {
            Column::Name => "name",
            Column::Modified => "modified",
            Column::Created => "created",
            Column::Accessed => "accessed",
            Column::Kind => "kind",
            Column::Size => "size",
            Column::Extension => "extension",
            Column::Permissions => "permissions",
            Column::Tags => "tags",
            Column::Path => "path",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Column::Name => "Name",
            Column::Modified => "Modified",
            Column::Created => "Created",
            Column::Accessed => "Accessed",
            Column::Kind => "Kind",
            Column::Size => "Size",
            Column::Extension => "Extension",
            Column::Permissions => "Permissions",
            Column::Tags => "Tags",
            Column::Path => "Path",
        }
    }

    pub fn parse(s: &str) -> Option<Column> {
        ALL.iter().copied().find(|c| c.key().eq_ignore_ascii_case(s.trim()))
    }

    /// The width a column starts with, in pixels.
    pub fn default_width(self) -> f32 {
        match self {
            Column::Name => 0.,
            Column::Modified | Column::Created | Column::Accessed => 150.,
            Column::Kind => 100.,
            Column::Size => 80.,
            Column::Extension => 80.,
            Column::Permissions => 100.,
            Column::Tags => 120.,
            Column::Path => 260.,
        }
    }

    /// The sort the list already supports for this column, if any. The others show data but do
    /// not sort yet.
    pub fn sort_key(self) -> Option<SortKey> {
        match self {
            Column::Name => Some(SortKey::Name),
            Column::Modified => Some(SortKey::Modified),
            Column::Kind | Column::Extension => Some(SortKey::Kind),
            Column::Size => Some(SortKey::Size),
            _ => None,
        }
    }

    /// Right-aligned columns hold numbers.
    pub fn right_aligned(self) -> bool {
        matches!(self, Column::Size)
    }
}

/// The visible columns after Name, from the config's names: unknown names and Name itself are
/// dropped, repeats are ignored, and an empty list means none (not the defaults).
pub fn from_config(names: &[String]) -> Vec<Column> {
    let mut out: Vec<Column> = vec![];
    for n in names {
        if let Some(c) = Column::parse(n) {
            if c != Column::Name && !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// "rwxr-xr-x" with a leading d, l or -, for a row.
pub fn permissions(e: &Entry) -> String {
    use std::os::unix::fs::PermissionsExt;
    let Ok(md) = std::fs::symlink_metadata(&e.path) else { return String::new() };
    let mode = md.permissions().mode();
    let kind = if md.is_dir() { 'd' } else if md.file_type().is_symlink() { 'l' } else { '-' };
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    format!(
        "{kind}{}{}{}{}{}{}{}{}{}",
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        bit(0o100, 'x'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        bit(0o010, 'x'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        bit(0o001, 'x'),
    )
}

/// The text of a column other than Name, Modified, Kind and Size (which the view formats itself
/// to share its size and kind helpers). Local rows only; a remote row has no such data.
pub fn extra_cell(col: Column, e: &Entry, remote: bool) -> String {
    match col {
        Column::Extension => e.path.extension().and_then(|x| x.to_str()).unwrap_or("").to_string(),
        Column::Path => e.path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        _ if remote => String::new(),
        Column::Created => tessera_fs::edit::format_modified(std::fs::symlink_metadata(&e.path).ok().and_then(|m| m.created().ok())),
        Column::Accessed => tessera_fs::edit::format_modified(std::fs::symlink_metadata(&e.path).ok().and_then(|m| m.accessed().ok())),
        Column::Permissions => permissions(e),
        Column::Tags => tessera_tools::tags::read_tags(&e.path)
            .map(|t| t.into_iter().map(|t| t.name).collect::<Vec<_>>().join(", "))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn entry(path: &std::path::Path, kind: tessera_fs::Kind) -> Entry {
        Entry { name: OsString::from(path.file_name().unwrap()), path: path.to_path_buf(), kind, size: 0, modified: None, hidden: false }
    }

    #[test]
    fn names_round_trip_and_the_config_list_is_cleaned() {
        for c in ALL {
            assert_eq!(Column::parse(c.key()), Some(c));
        }
        let got = from_config(&["Size".into(), "name".into(), "bogus".into(), "size".into(), "path".into()]);
        assert_eq!(got, [Column::Size, Column::Path], "Name is implicit, unknown and repeated names drop");
        assert!(from_config(&[]).is_empty(), "an empty list really means none");
    }

    #[test]
    fn extension_path_and_permissions_read_the_real_file() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("report.final.pdf");
        std::fs::write(&f, b"x").unwrap();
        let mut perm = std::fs::metadata(&f).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o640);
        std::fs::set_permissions(&f, perm).unwrap();
        let e = entry(&f, tessera_fs::Kind::File);
        assert_eq!(extra_cell(Column::Extension, &e, false), "pdf");
        assert_eq!(extra_cell(Column::Path, &e, false), d.path().display().to_string());
        assert_eq!(extra_cell(Column::Permissions, &e, false), "-rw-r-----");
        assert!(!extra_cell(Column::Created, &e, false).is_empty());
        assert_eq!(extra_cell(Column::Permissions, &e, true), "", "a remote row has no local metadata");
        let dir = entry(d.path(), tessera_fs::Kind::Dir);
        assert!(extra_cell(Column::Permissions, &dir, false).starts_with('d'));
    }

    #[test]
    fn only_the_columns_the_list_can_sort_by_say_so() {
        assert!(Column::Size.sort_key().is_some() && Column::Modified.sort_key().is_some());
        assert!(Column::Created.sort_key().is_none() && Column::Tags.sort_key().is_none());
    }
}
