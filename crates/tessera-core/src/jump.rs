//! Frecency history for jump-to-folder: every folder you visit is counted and timestamped, and a
//! typed query is matched against them with recency-weighted visit counts, so the folders you
//! actually use float to the top.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

const DAY: u64 = 86_400;
/// Folders unvisited for this long are forgotten when the history is trimmed.
const KEEP_DAYS: u64 = 365;
const MAX_ENTRIES: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Visit {
    count: u32,
    last: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Frecency {
    visits: BTreeMap<PathBuf, Visit>,
}

/// Weight of a visit by how long ago it was.
fn recency_weight(age_secs: u64) -> u64 {
    match age_secs / DAY {
        0..=3 => 100,
        4..=13 => 70,
        14..=30 => 50,
        31..=89 => 30,
        _ => 10,
    }
}

impl Frecency {
    /// Notes a visit. `now` is seconds since the epoch.
    pub fn record(&mut self, path: &Path, now: u64) {
        let v = self.visits.entry(path.to_path_buf()).or_insert(Visit { count: 0, last: now });
        v.count = v.count.saturating_add(1);
        v.last = now;
        self.trim(now);
    }

    fn trim(&mut self, now: u64) {
        if self.visits.len() <= MAX_ENTRIES {
            return;
        }
        self.visits.retain(|_, v| now.saturating_sub(v.last) < KEEP_DAYS * DAY);
        if self.visits.len() > MAX_ENTRIES {
            // Still too many: drop the lowest-scoring ones.
            let mut by_score: Vec<_> = self.visits.iter().map(|(p, v)| (score(v, now), p.clone())).collect();
            by_score.sort();
            for (_, p) in by_score.into_iter().take(self.visits.len() - MAX_ENTRIES) {
                self.visits.remove(&p);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.visits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.visits.is_empty()
    }

    /// Folders matching `query` (every typed word must appear, in the folder's path, case
    /// insensitive), best first: a match in the last path component beats one earlier, and
    /// frecency breaks ties. Folders that no longer exist are skipped.
    pub fn suggest(&self, query: &str, now: u64, limit: usize) -> Vec<PathBuf> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return vec![];
        }
        let mut scored: Vec<(u64, &PathBuf)> = self
            .visits
            .iter()
            .filter_map(|(p, v)| {
                let full = p.to_string_lossy().to_lowercase();
                let leaf = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                if !words.iter().all(|w| full.contains(w.as_str())) {
                    return None;
                }
                // The last word matching the folder's own name is what people mean most often.
                let leaf_bonus = match words.last() {
                    Some(w) if leaf == *w => 4,
                    Some(w) if leaf.starts_with(w.as_str()) => 3,
                    Some(w) if leaf.contains(w.as_str()) => 2,
                    _ => 1,
                };
                Some((score(v, now) * leaf_bonus, p))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        scored.into_iter().map(|(_, p)| p).filter(|p| p.is_dir()).take(limit).cloned().collect()
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(io::Error::other)?)?;
        std::fs::rename(tmp, file)
    }

    /// A missing or unreadable file is an empty history: this is a convenience, never an error.
    pub fn load(file: &Path) -> Frecency {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
}

fn score(v: &Visit, now: u64) -> u64 {
    u64::from(v.count) * recency_weight(now.saturating_sub(v.last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const NOW: u64 = 1_800_000_000;

    fn dirs(root: &Path, names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| {
                let p = root.join(n);
                fs::create_dir_all(&p).unwrap();
                p
            })
            .collect()
    }

    #[test]
    fn frequent_and_recent_folders_rank_first() {
        let d = tempfile::tempdir().unwrap();
        let p = dirs(d.path(), &["proj/alpha", "work/alpha", "old/alpha"]);
        let mut h = Frecency::default();
        for _ in 0..3 {
            h.record(&p[0], NOW - 10 * DAY); // visited a lot, 10 days ago
        }
        for _ in 0..3 {
            h.record(&p[1], NOW - DAY); // just as often, yesterday
        }
        h.record(&p[2], NOW - 200 * DAY);
        assert_eq!(h.suggest("alpha", NOW, 5), vec![p[1].clone(), p[0].clone(), p[2].clone()]);
    }

    #[test]
    fn every_word_must_match_and_the_folder_name_beats_a_parent_match() {
        let d = tempfile::tempdir().unwrap();
        let p = dirs(d.path(), &["music/rock", "rock/music", "music/jazz"]);
        let mut h = Frecency::default();
        for x in &p {
            h.record(x, NOW);
        }
        // "music rock": both words, so jazz is out; "rock" as the folder's own name wins.
        assert_eq!(h.suggest("music rock", NOW, 5), vec![p[0].clone(), p[1].clone()]);
        assert!(h.suggest("rock zzz", NOW, 5).is_empty());
        assert!(h.suggest("   ", NOW, 5).is_empty());
        assert_eq!(h.suggest("ROCK", NOW, 1), vec![p[0].clone()], "case-insensitive; limit respected");
    }

    #[test]
    fn deleted_folders_are_never_suggested() {
        let d = tempfile::tempdir().unwrap();
        let p = dirs(d.path(), &["keep/x", "gone/x"]);
        let mut h = Frecency::default();
        h.record(&p[0], NOW);
        h.record(&p[1], NOW);
        fs::remove_dir_all(d.path().join("gone")).unwrap();
        assert_eq!(h.suggest("x", NOW, 5), vec![p[0].clone()]);
    }

    #[test]
    fn history_survives_save_load_and_a_broken_file_is_just_empty() {
        let d = tempfile::tempdir().unwrap();
        let p = dirs(d.path(), &["a/b"]);
        let mut h = Frecency::default();
        h.record(&p[0], NOW);
        h.record(&p[0], NOW);
        let f = d.path().join("state/jump.json");
        h.save(&f).unwrap();
        assert_eq!(Frecency::load(&f).suggest("b", NOW, 5), vec![p[0].clone()]);
        fs::write(&f, b"not json {{{").unwrap();
        assert!(Frecency::load(&f).is_empty());
        assert!(Frecency::load(&d.path().join("missing.json")).is_empty());
    }

    #[test]
    fn the_history_stays_bounded() {
        let mut h = Frecency::default();
        for i in 0..(MAX_ENTRIES + 300) {
            h.record(Path::new(&format!("/synthetic/{i}")), NOW - (i as u64 % 400) * DAY);
        }
        assert!(h.len() <= MAX_ENTRIES, "{}", h.len());
    }
}
