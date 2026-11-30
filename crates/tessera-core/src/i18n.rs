//! Localization scaffold: message keys map to text per language, English is the fallback, and a
//! missing key shows the key itself so a gap is visible instead of blank. Tables are plain
//! `key = text` lines so translators need no code.
use std::collections::HashMap;

const EN: &str = include_str!("../locales/en.txt");

pub struct Strings {
    table: HashMap<String, String>,
    fallback: HashMap<String, String>,
}

pub fn parse(src: &str) -> HashMap<String, String> {
    src.lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().replace("\\n", "\n")))
        .collect()
}

impl Strings {
    /// English only.
    pub fn english() -> Strings {
        Strings { table: HashMap::new(), fallback: parse(EN) }
    }
    /// A translation over the English fallback.
    pub fn with_language(src: &str) -> Strings {
        Strings { table: parse(src), fallback: parse(EN) }
    }
    pub fn get(&self, key: &str) -> String {
        self.table.get(key).or_else(|| self.fallback.get(key)).cloned().unwrap_or_else(|| key.to_string())
    }
    /// Replaces `{name}` placeholders.
    pub fn fmt(&self, key: &str, args: &[(&str, &str)]) -> String {
        args.iter().fold(self.get(key), |s, (k, v)| s.replace(&format!("{{{k}}}"), v))
    }
    /// Keys the English table has that `src` lacks: what a translator still owes.
    pub fn missing_in(src: &str) -> Vec<String> {
        let have = parse(src);
        let mut v: Vec<String> = parse(EN).into_keys().filter(|k| !have.contains_key(k)).collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn english_is_the_fallback_and_gaps_show_the_key() {
        let s = Strings::with_language("status.loading = Cargando…");
        assert_eq!(s.get("status.loading"), "Cargando…");
        assert_eq!(s.get("terminal.exited"), Strings::english().get("terminal.exited"));
        assert_eq!(s.get("no.such.key"), "no.such.key");
    }
    #[test]
    fn placeholders_fill_and_missing_keys_are_listed() {
        let s = Strings::english();
        assert_eq!(s.fmt("status.items", &[("n", "3"), ("sel", "1")]), "3 items · 1 selected");
        let todo = Strings::missing_in("status.loading = x");
        assert!(todo.contains(&"status.items".to_string()) && !todo.contains(&"status.loading".to_string()));
    }
    #[test]
    fn every_english_line_parses_to_a_nonempty_value() {
        for (k, v) in parse(EN) {
            assert!(!v.is_empty(), "{k} is empty");
        }
    }
}
