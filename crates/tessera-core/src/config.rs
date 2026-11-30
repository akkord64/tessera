//! The one persistent config file, `config.json`, beside the workspace file (on a Mac:
//! `~/Library/Application Support/Tessera/config.json`). Every setting that should outlive a
//! launch lives here, as plain readable JSON you can edit by hand (use the palette's "Open Config
//! File" and "Reload Config"). A missing field takes its default and an unknown one is ignored, so
//! an older or newer file keeps working; a damaged file is reported and never silently replaced.
use crate::favorites::Favorites;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
};

/// The file's name.
pub const FILE: &str = "config.json";

/// A named group of folders in the sidebar (for example "Work" or "2026 Shoots").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub name: String,
    pub folders: Vec<PathBuf>,
}

/// A named filter, in the text form `tessera-core::views` parses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedView {
    pub name: String,
    pub rules: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Format version of this file, for future migrations.
    pub version: u32,
    /// Show hidden files and folders (names starting with a dot) in every pane and tab.
    pub show_hidden: bool,
    /// "System", "Dark", "Light" or the name of a theme in `themes.json`.
    pub theme: String,
    /// "macOS", "Windows" or "Vim".
    pub keymap: String,
    /// Opening an archive: "unpack" (a temporary copy) or "listing" (names and sizes only).
    pub archive_browsing: String,
    /// How opaque the window background is, 0.5 (see-through) to 1.0 (solid).
    pub window_opacity: f32,
    /// Corner radius of panes and menus in pixels, 0 to 16.
    pub corner_radius: f32,
    /// The columns shown after Name, in order: any of modified, created, accessed, kind, size,
    /// extension, permissions, tags, path.
    pub columns: Vec<String>,
    /// Pixel widths the user dragged columns to, by column name.
    pub column_widths: std::collections::BTreeMap<String, f32>,
    /// Saved views: a name and its rules, for example
    /// `{"name": "Recent PDFs", "rules": "ext is pdf AND modified within 14d"}`.
    pub views: Vec<SavedView>,
    /// Folders in the sidebar's Bookmarks group.
    pub bookmarks: Favorites,
    /// Your own named sidebar groups, in order.
    pub categories: Vec<Category>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            show_hidden: false,
            theme: "System".into(),
            keymap: "macOS".into(),
            archive_browsing: "unpack".into(),
            window_opacity: 0.91,
            corner_radius: 8.0,
            columns: crate::columns::DEFAULT.iter().map(|c| c.key().to_string()).collect(),
            column_widths: Default::default(),
            views: vec![],
            bookmarks: Favorites::default(),
            categories: vec![],
        }
    }
}

impl Config {
    /// A column's width: what the user dragged it to, else its default. Always within 40 to 700.
    pub fn width_of(&self, c: crate::columns::Column) -> f32 {
        self.column_widths.get(c.key()).copied().filter(|w| w.is_finite()).unwrap_or(c.default_width()).clamp(40., 700.)
    }

    /// Brings out-of-range numbers back into range, so a typo cannot make the window invisible.
    pub fn clamped(mut self) -> Self {
        self.window_opacity = if self.window_opacity.is_finite() { self.window_opacity.clamp(0.5, 1.0) } else { 0.91 };
        self.corner_radius = if self.corner_radius.is_finite() { self.corner_radius.clamp(0.0, 16.0) } else { 8.0 };
        self
    }

    /// Adds a folder to the named category, creating the category when it is new. Returns false
    /// when the folder was already in it. Only folders that exist are accepted.
    pub fn categorize(&mut self, name: &str, folder: &Path) -> Result<bool, &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A category needs a name");
        }
        if !folder.is_dir() {
            return Err("Only folders can be added");
        }
        let i = match self.categories.iter().position(|c| c.name.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                self.categories.push(Category { name: name.to_string(), folders: vec![] });
                self.categories.len() - 1
            }
        };
        let c = &mut self.categories[i];
        if c.folders.iter().any(|f| f == folder) {
            return Ok(false);
        }
        c.folders.push(folder.to_path_buf());
        Ok(true)
    }

    /// Removes a folder from every category (and from Bookmarks); empty categories disappear.
    pub fn uncategorize(&mut self, folder: &Path) -> bool {
        let mut hit = self.bookmarks.remove(folder);
        for c in &mut self.categories {
            let before = c.folders.len();
            c.folders.retain(|f| f != folder);
            hit |= c.folders.len() != before;
        }
        self.categories.retain(|c| !c.folders.is_empty());
        hit
    }

    /// Loads `config.json` from `dir`. When it does not exist yet, the older one-setting-per-file
    /// layout (`settings.json`, `favorites.json`, `theme.txt`, `keymap.txt`, `archive-browse.txt`)
    /// is read once so nothing the user chose is lost; the caller saves the result. The old files
    /// are left where they are.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let file = dir.join(FILE);
        match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<Config>(&b)
                .map(Config::clamped)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", file.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::from_legacy(dir)),
            Err(e) => Err(e),
        }
    }

    fn from_legacy(dir: &Path) -> Self {
        let mut c = Self::default();
        let text = |n: &str| std::fs::read_to_string(dir.join(n)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(v) = std::fs::read(dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
            c.show_hidden = v.get("show_hidden").and_then(|x| x.as_bool()).unwrap_or(false);
        }
        if let Ok(f) = Favorites::load(&dir.join("favorites.json")) {
            c.bookmarks = f;
        }
        if let Some(t) = text("theme.txt") {
            c.theme = t;
        }
        if let Some(k) = text("keymap.txt") {
            c.keymap = k;
        }
        if text("archive-browse.txt").as_deref() == Some("listing") {
            c.archive_browsing = "listing".into();
        }
        c
    }

    /// Saves atomically (a temporary file renamed over the old one), so a crash cannot leave a
    /// half-written config.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = dir.join(FILE);
        let tmp = dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_save_load_and_survive_unknown_and_missing_fields() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(Config::load(d.path()).unwrap(), Config::default(), "nothing saved: defaults");
        let mut c = Config::default();
        c.show_hidden = true;
        c.theme = "Dark".into();
        c.save(d.path()).unwrap();
        assert_eq!(Config::load(d.path()).unwrap(), c);
        std::fs::write(d.path().join(FILE), br#"{"theme":"Light","from_the_future":[1,2]}"#).unwrap();
        let l = Config::load(d.path()).unwrap();
        assert_eq!((l.theme.as_str(), l.show_hidden, l.keymap.as_str()), ("Light", false, "macOS"));
    }

    #[test]
    fn a_damaged_file_is_an_error_that_names_the_file_not_a_silent_reset() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FILE), b"{oops").unwrap();
        let e = Config::load(d.path()).unwrap_err().to_string();
        assert!(e.contains("config.json"), "{e}");
        assert!(d.path().join(FILE).exists(), "the broken file is left for the user to fix");
    }

    #[test]
    fn numbers_are_kept_in_range() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FILE), br#"{"window_opacity":0.0,"corner_radius":500}"#).unwrap();
        let c = Config::load(d.path()).unwrap();
        assert_eq!((c.window_opacity, c.corner_radius), (0.5, 16.0));
    }

    #[test]
    fn the_older_one_file_per_setting_layout_is_imported_once() {
        let d = tempfile::tempdir().unwrap();
        let fav = d.path().join("proj");
        std::fs::create_dir(&fav).unwrap();
        std::fs::write(d.path().join("settings.json"), br#"{"show_hidden":true}"#).unwrap();
        std::fs::write(d.path().join("theme.txt"), "Dark").unwrap();
        std::fs::write(d.path().join("keymap.txt"), "Vim").unwrap();
        std::fs::write(d.path().join("archive-browse.txt"), "listing").unwrap();
        let mut f = Favorites::default();
        f.add(&fav).unwrap();
        f.save(&d.path().join("favorites.json")).unwrap();
        let c = Config::load(d.path()).unwrap();
        assert!(c.show_hidden && c.theme == "Dark" && c.keymap == "Vim" && c.archive_browsing == "listing");
        assert_eq!(c.bookmarks.items(), [fav]);
        c.save(d.path()).unwrap();
        // Once config.json exists the old files no longer matter.
        std::fs::write(d.path().join("theme.txt"), "Light").unwrap();
        assert_eq!(Config::load(d.path()).unwrap().theme, "Dark");
    }

    #[test]
    fn columns_widths_and_views_have_defaults_and_survive_a_save() {
        let d = tempfile::tempdir().unwrap();
        let c = Config::default();
        assert_eq!(c.columns, ["modified", "kind", "size"]);
        assert_eq!(c.width_of(crate::columns::Column::Size), 80.0);
        let mut c = c;
        c.columns = vec!["size".into(), "path".into()];
        c.column_widths.insert("path".into(), 9999.0);
        c.column_widths.insert("size".into(), 120.0);
        c.views.push(SavedView { name: "Recent PDFs".into(), rules: "ext is pdf AND modified within 14d".into() });
        c.save(d.path()).unwrap();
        let l = Config::load(d.path()).unwrap();
        assert_eq!(l, c);
        assert_eq!(l.width_of(crate::columns::Column::Path), 700.0, "a silly width is clamped");
        assert_eq!(l.width_of(crate::columns::Column::Size), 120.0);
        assert_eq!(l.views[0].name, "Recent PDFs");
    }

    #[test]
    fn categories_collect_folders_by_name_and_empty_ones_vanish() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let file = d.path().join("f.txt");
        std::fs::write(&file, b"x").unwrap();
        let mut c = Config::default();
        assert_eq!(c.categorize("Clients", &a), Ok(true));
        assert_eq!(c.categorize("clients", &b), Ok(true), "names match ignoring case");
        assert_eq!(c.categorize("Clients", &a), Ok(false), "no duplicates");
        assert!(c.categorize("", &a).is_err() && c.categorize("X", &file).is_err());
        assert_eq!(c.categories.len(), 1);
        assert_eq!(c.categories[0].folders, [a.clone(), b.clone()]);
        assert!(c.uncategorize(&a) && c.uncategorize(&b));
        assert!(c.categories.is_empty(), "an empty category is dropped");
    }
}
