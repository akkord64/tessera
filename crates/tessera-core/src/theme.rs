//! Themes: named color slots, built-in dark and light, and custom themes from a file. A theme is
//! refused unless its text is readable on its background, so a typo cannot make the app unusable.
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

/// Every color the UI uses, as 0xRRGGBB. Slot names say what the color is for, not what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Main background.
    pub bg: u32,
    /// Headers, status lines and side panels.
    pub bar: u32,
    /// The deepest background: tab strips and the queue bar.
    pub bar_deep: u32,
    /// Normal text.
    pub text: u32,
    /// Secondary text: sizes, dates, hints.
    pub dim: u32,
    /// Quiet text: placeholders and inactive tabs.
    pub faint: u32,
    /// Muted text in the preview pane.
    pub subtle: u32,
    /// The row under the cursor.
    pub cursor: u32,
    /// Selected rows.
    pub selection: u32,
    /// Borders and inactive highlights.
    pub border: u32,
    /// Focus, folders and links.
    pub accent: u32,
    /// Success and strings.
    pub ok: u32,
    pub keyword: u32,
    pub number: u32,
    pub warn: u32,
    pub danger: u32,
}

impl Theme {
    /// The original palette (Catppuccin Mocha).
    pub const fn dark() -> Theme {
        Theme {
            bg: 0x1e1e2e,
            bar: 0x181825,
            bar_deep: 0x11111b,
            text: 0xcdd6f4,
            dim: 0x9399b2,
            faint: 0x6c7086,
            subtle: 0x7f849c,
            cursor: 0x585b70,
            selection: 0x45475a,
            border: 0x313244,
            accent: 0x89b4fa,
            ok: 0xa6e3a1,
            keyword: 0xcba6f7,
            number: 0xfab387,
            warn: 0xf9e2af,
            danger: 0xf38ba8,
        }
    }

    /// A light palette (Catppuccin Latte) with the same slots.
    pub const fn light() -> Theme {
        Theme {
            bg: 0xeff1f5,
            bar: 0xe6e9ef,
            bar_deep: 0xdce0e8,
            text: 0x4c4f69,
            dim: 0x5c5f77,
            faint: 0x6c6f85,
            subtle: 0x5c5f77,
            cursor: 0xbcc0cc,
            selection: 0xccd0da,
            border: 0xacb0be,
            accent: 0x1e66f5,
            ok: 0x2d7d1c,
            keyword: 0x8839ef,
            number: 0xc2570a,
            warn: 0x9a6700,
            danger: 0xd20f39,
        }
    }

    fn slot_mut(&mut self, name: &str) -> Option<&mut u32> {
        Some(match name {
            "bg" => &mut self.bg,
            "bar" => &mut self.bar,
            "bar_deep" => &mut self.bar_deep,
            "text" => &mut self.text,
            "dim" => &mut self.dim,
            "faint" => &mut self.faint,
            "subtle" => &mut self.subtle,
            "cursor" => &mut self.cursor,
            "selection" => &mut self.selection,
            "border" => &mut self.border,
            "accent" => &mut self.accent,
            "ok" => &mut self.ok,
            "keyword" => &mut self.keyword,
            "number" => &mut self.number,
            "warn" => &mut self.warn,
            "danger" => &mut self.danger,
            _ => return None,
        })
    }

    /// Slot names accepted in a theme file.
    pub const SLOTS: [&'static str; 16] = [
        "bg", "bar", "bar_deep", "text", "dim", "faint", "subtle", "cursor", "selection", "border", "accent", "ok",
        "keyword", "number", "warn", "danger",
    ];

    /// Checks that the colors people read are readable on the backgrounds they sit on.
    pub fn check_readable(&self) -> Result<(), String> {
        // WCAG: 4.5 for body text, 3 for large or secondary elements.
        for (name, fg, bg, min) in [
            ("text", self.text, self.bg, 4.5),
            ("text", self.text, self.bar, 4.5),
            ("text", self.text, self.cursor, 3.0),
            ("text", self.text, self.selection, 3.0),
            ("dim", self.dim, self.bg, 3.0),
            ("accent", self.accent, self.bg, 3.0),
        ] {
            let r = contrast(fg, bg);
            if r < min {
                return Err(format!(
                    "{name} (#{fg:06x}) on #{bg:06x} has contrast {r:.1}:1; it must be at least {min}:1 to stay readable"
                ));
            }
        }
        Ok(())
    }
}

/// WCAG contrast ratio between two colors, 1.0 (identical) to 21.0 (black on white).
pub fn contrast(a: u32, b: u32) -> f64 {
    fn lum(c: u32) -> f64 {
        let ch = |v: u32| {
            let s = f64::from(v) / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch((c >> 16) & 0xff) + 0.7152 * ch((c >> 8) & 0xff) + 0.0722 * ch(c & 0xff)
    }
    let (la, lb) = (lum(a), lum(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Parses `#rrggbb` or `rrggbb`.
pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.trim().trim_start_matches('#');
    (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub theme: Theme,
}

#[derive(Deserialize)]
struct Def {
    name: String,
    /// "dark" or "light": the theme to start from. Slots not listed keep its colors.
    #[serde(default = "dark_base")]
    base: String,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

fn dark_base() -> String {
    "dark".into()
}

/// Loads custom themes. A missing file is none; any mistake (bad JSON, unknown slot, bad color,
/// duplicate or built-in name, an unreadable result) is an error naming the theme and the problem.
pub fn load_custom(file: &Path) -> Result<Vec<Named>, String> {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let defs: Vec<Def> = serde_json::from_slice(&bytes).map_err(|e| format!("{} is not valid: {e}", file.display()))?;
    let mut out: Vec<Named> = vec![];
    for d in defs {
        let name = d.name.trim().to_string();
        if name.is_empty() {
            return Err("a theme needs a name".into());
        }
        if ["system", "dark", "light"].contains(&name.to_lowercase().as_str()) {
            return Err(format!("theme '{name}' clashes with a built-in name"));
        }
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(&name)) {
            return Err(format!("theme '{name}' is defined twice"));
        }
        let mut theme = match d.base.to_lowercase().as_str() {
            "dark" => Theme::dark(),
            "light" => Theme::light(),
            other => return Err(format!("theme '{name}': base must be dark or light, not '{other}'")),
        };
        for (slot, value) in &d.colors {
            let target = theme
                .slot_mut(slot)
                .ok_or_else(|| format!("theme '{name}': unknown color '{slot}' (known: {})", Theme::SLOTS.join(", ")))?;
            *target = parse_hex(value).ok_or_else(|| format!("theme '{name}': '{value}' for {slot} is not a #rrggbb color"))?;
        }
        theme.check_readable().map_err(|e| format!("theme '{name}': {e}"))?;
        out.push(Named { name, theme });
    }
    Ok(out)
}

/// What the user picked: follow the system, or a named theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    System,
    Dark,
    Light,
    Custom(String),
}

impl Choice {
    pub fn label(&self) -> String {
        match self {
            Choice::System => "System".into(),
            Choice::Dark => "Dark".into(),
            Choice::Light => "Light".into(),
            Choice::Custom(n) => n.clone(),
        }
    }

    /// The next choice in the cycle: System, Dark, Light, then each custom theme, then around.
    pub fn next(&self, custom: &[Named]) -> Choice {
        let mut all = vec![Choice::System, Choice::Dark, Choice::Light];
        all.extend(custom.iter().map(|c| Choice::Custom(c.name.clone())));
        let at = all.iter().position(|c| c == self).unwrap_or(all.len() - 1);
        all[(at + 1) % all.len()].clone()
    }

    /// Resolves to colors. `system_is_dark` is the operating system's current appearance. A
    /// custom theme that has since disappeared falls back to dark.
    pub fn resolve(&self, custom: &[Named], system_is_dark: bool) -> Theme {
        match self {
            Choice::System => if system_is_dark { Theme::dark() } else { Theme::light() },
            Choice::Dark => Theme::dark(),
            Choice::Light => Theme::light(),
            Choice::Custom(n) => custom.iter().find(|c| &c.name == n).map(|c| c.theme).unwrap_or_else(Theme::dark),
        }
    }

    /// Parses a saved choice label.
    pub fn parse(s: &str) -> Choice {
        match s.trim() {
            "System" => Choice::System,
            "Dark" => Choice::Dark,
            "Light" => Choice::Light,
            "" => Choice::System,
            other => Choice::Custom(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn contrast_matches_known_wcag_values() {
        assert!((contrast(0x000000, 0xffffff) - 21.0).abs() < 0.01);
        assert!((contrast(0x777777, 0x777777) - 1.0).abs() < 1e-9);
        assert!((contrast(0x767676, 0xffffff) - 4.54).abs() < 0.05, "#767676 on white is the textbook 4.5:1 gray");
        assert_eq!(contrast(0x123456, 0xabcdef), contrast(0xabcdef, 0x123456), "order does not matter");
    }

    #[test]
    fn both_built_in_themes_are_readable_and_distinct() {
        Theme::dark().check_readable().unwrap();
        Theme::light().check_readable().unwrap();
        assert_ne!(Theme::dark(), Theme::light());
        // Dark has a dark background and light text; light is the reverse.
        assert!(Theme::dark().bg < Theme::dark().text && Theme::light().bg > Theme::light().text);
        // Every semantic accent stays readable on the main background in both themes.
        for t in [Theme::dark(), Theme::light()] {
            for (name, c) in [("ok", t.ok), ("keyword", t.keyword), ("number", t.number), ("warn", t.warn), ("danger", t.danger)] {
                assert!(contrast(c, t.bg) >= 3.0, "{name} #{c:06x} on #{:06x} is {:.1}:1", t.bg, contrast(c, t.bg));
            }
        }
    }

    #[test]
    fn hex_colors_parse_strictly() {
        assert_eq!(parse_hex("#1e1E2e"), Some(0x1e1e2e));
        assert_eq!(parse_hex("ffffff"), Some(0xffffff));
        for bad in ["", "#fff", "#12345", "#1234567", "#gggggg", "red", "0x112233"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn custom_themes_start_from_a_base_and_override_slots() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("themes.json");
        assert!(load_custom(&f).unwrap().is_empty(), "no file means no custom themes");
        fs::write(&f, r##"[{"name":"Solar","base":"dark","colors":{"bg":"#002b36","text":"#eee8d5","accent":"#b58900"}},
                          {"name":"Paper","base":"light"}]"##).unwrap();
        let t = load_custom(&f).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].theme.bg, t[0].theme.text, t[0].theme.accent), (0x002b36, 0xeee8d5, 0xb58900));
        assert_eq!(t[0].theme.border, Theme::dark().border, "unlisted slots keep the base's colors");
        assert_eq!(t[1].theme, Theme::light());
    }

    #[test]
    fn mistakes_are_refused_with_the_theme_and_problem_named() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("themes.json");
        for (json, why) in [
            ("[ not json", "not valid"),
            (r#"[{"name":" ","colors":{}}]"#, "needs a name"),
            (r#"[{"name":"Dark"}]"#, "clashes with a built-in"),
            (r#"[{"name":"System"}]"#, "clashes with a built-in"),
            (r#"[{"name":"A"},{"name":"a"}]"#, "defined twice"),
            (r#"[{"name":"A","base":"blue"}]"#, "base must be"),
            (r##"[{"name":"A","colors":{"bgg":"#000000"}}]"##, "unknown color 'bgg'"),
            (r#"[{"name":"A","colors":{"bg":"navy"}}]"#, "not a #rrggbb"),
            // Black text on a near-black background: refused, not loaded.
            (r##"[{"name":"Murky","colors":{"text":"#101010"}}]"##, "contrast"),
            // White on white.
            (r##"[{"name":"Glare","base":"light","colors":{"text":"#ffffff"}}]"##, "contrast"),
        ] {
            fs::write(&f, json).unwrap();
            let e = load_custom(&f).unwrap_err();
            assert!(e.contains(why), "{json} gave {e:?}, wanted {why:?}");
        }
        fs::write(&f, r##"[{"name":"Murky","colors":{"text":"#101010"}}]"##).unwrap();
        assert!(load_custom(&f).unwrap_err().contains("Murky"), "the error names the theme");
    }

    #[test]
    fn choices_cycle_resolve_and_survive_a_vanished_theme() {
        let custom = vec![Named { name: "Solar".into(), theme: Theme { bg: 0x002b36, ..Theme::dark() } }];
        let mut c = Choice::System;
        let mut seen = vec![c.label()];
        for _ in 0..4 {
            c = c.next(&custom);
            seen.push(c.label());
        }
        assert_eq!(seen, ["System", "Dark", "Light", "Solar", "System"], "a full lap");
        assert_eq!(Choice::System.resolve(&custom, true), Theme::dark());
        assert_eq!(Choice::System.resolve(&custom, false), Theme::light(), "System follows the OS appearance");
        assert_eq!(Choice::Custom("Solar".into()).resolve(&custom, false).bg, 0x002b36);
        assert_eq!(Choice::Custom("Gone".into()).resolve(&custom, false), Theme::dark(), "a removed theme falls back");
        assert_eq!(Choice::Custom("Gone".into()).next(&custom), Choice::System, "and cycling from it still works");
        for ch in [Choice::System, Choice::Dark, Choice::Light, Choice::Custom("Solar".into())] {
            assert_eq!(Choice::parse(&ch.label()), ch, "a saved label round-trips");
        }
        assert_eq!(Choice::parse(""), Choice::System);
    }
}
