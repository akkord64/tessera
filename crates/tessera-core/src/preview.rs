//! What the preview pane shows for an item: text and code (with simple syntax colors), images,
//! folders, or a note for binary files. Reads a bounded amount so a huge file never stalls the UI.
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// Bytes of a file read for preview. Large enough for a screenful of code, small enough to be instant.
pub const MAX_PREVIEW_BYTES: usize = 64 * 1024;
/// Lines kept for display.
pub const MAX_PREVIEW_LINES: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Plain,
    Rust,
    Python,
    JavaScript,
    Shell,
    Json,
    Toml,
    Markdown,
}

impl Lang {
    pub fn from_path(p: &Path) -> Lang {
        match p.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
            Some("rs") => Lang::Rust,
            Some("py") => Lang::Python,
            Some("js" | "mjs" | "ts" | "tsx" | "jsx") => Lang::JavaScript,
            Some("sh" | "zsh" | "bash") => Lang::Shell,
            Some("json") => Lang::Json,
            Some("toml") => Lang::Toml,
            Some("md" | "markdown") => Lang::Markdown,
            _ => Lang::Plain,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Rust => &[
                "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "use", "mod", "match", "if", "else", "for",
                "while", "loop", "return", "self", "Self", "const", "static", "async", "await", "move", "where", "type",
                "as", "in", "true", "false", "unsafe", "crate",
            ],
            Lang::Python => &[
                "def", "class", "import", "from", "return", "if", "elif", "else", "for", "while", "in", "not", "and",
                "or", "None", "True", "False", "with", "as", "try", "except", "raise", "lambda", "yield", "pass",
            ],
            Lang::JavaScript => &[
                "function", "const", "let", "var", "return", "if", "else", "for", "while", "class", "import", "export",
                "from", "new", "this", "async", "await", "true", "false", "null", "undefined", "typeof", "interface", "type",
            ],
            Lang::Shell => &["if", "then", "else", "fi", "for", "do", "done", "while", "case", "esac", "function", "export", "local", "echo", "set"],
            Lang::Json | Lang::Toml => &["true", "false", "null"],
            Lang::Markdown | Lang::Plain => &[],
        }
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::JavaScript => Some("//"),
            Lang::Python | Lang::Shell | Lang::Toml => Some("#"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Heading,
}

/// Splits one line into classed spans (text, class) that concatenate back to the line.
/// A tiny tokenizer, not a parser: line comments, double and single quoted strings, numbers,
/// and the language's keywords. Markdown colors `#` heading lines.
pub fn tokenize(lang: Lang, line: &str) -> Vec<(String, Class)> {
    if lang == Lang::Markdown {
        let class = if line.trim_start().starts_with('#') { Class::Heading } else { Class::Plain };
        return vec![(line.to_string(), class)];
    }
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<(String, Class)> = vec![];
    let push = |out: &mut Vec<(String, Class)>, s: String, c: Class| {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((t, k)) if *k == c => t.push_str(&s),
            _ => out.push((s, c)),
        }
    };
    let (mut i, comment) = (0, lang.line_comment());
    while i < chars.len() {
        let c = chars[i];
        if let Some(cm) = comment {
            if line_starts_with(&chars, i, cm) {
                push(&mut out, chars[i..].iter().collect(), Class::Comment);
                break;
            }
        }
        if c == '"' || c == '\'' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != c {
                if chars[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(chars.len());
            // A lone apostrophe in prose is not a string: only quote on a closer. In Rust a single
            // quote is a char literal ('a', '\n') or a lifetime ('a); only a short span is a literal.
            let rust_lifetime = lang == Lang::Rust && c == '\'' && j - i > 4;
            if j < chars.len() && !rust_lifetime {
                push(&mut out, chars[i..end].iter().collect(), Class::String);
                i = end;
                continue;
            }
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '.' || chars[j] == '_') {
                j += 1;
            }
            push(&mut out, chars[i..j].iter().collect(), Class::Number);
            i = j;
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let class = if lang.keywords().contains(&word.as_str()) { Class::Keyword } else { Class::Plain };
            push(&mut out, word, class);
            i = j;
            continue;
        }
        push(&mut out, c.to_string(), Class::Plain);
        i += 1;
    }
    out
}

fn line_starts_with(chars: &[char], at: usize, pat: &str) -> bool {
    pat.chars().enumerate().all(|(k, p)| chars.get(at + k) == Some(&p))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Text or code: the first lines, whether more was cut off, and its language.
    Text { lines: Vec<String>, truncated: bool, lang: Lang },
    Image,
    Folder { items: usize, more: bool },
    /// Not text: size and a short reason, since the pane cannot show it.
    Binary,
    /// Could not be read at all.
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub path: PathBuf,
    pub size: u64,
    pub kind: Kind,
}

fn is_image(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "tif")
    )
}

/// Looks like text when it has no NUL byte and almost all of it is valid UTF-8.
fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    let s = String::from_utf8_lossy(bytes);
    let bad = s.chars().filter(|c| *c == '\u{FFFD}').count();
    bad * 100 <= s.chars().count().max(1) * 2 // up to 2% replacement characters (a cut multibyte tail)
}

pub fn load(path: &Path) -> Preview {
    let mk = |size, kind| Preview { path: path.to_path_buf(), size, kind };
    let md = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return mk(0, Kind::Unreadable(e.to_string())),
    };
    if md.is_dir() {
        return match std::fs::read_dir(path) {
            Ok(rd) => {
                let mut n = 0;
                let mut more = false;
                for _ in rd {
                    n += 1;
                    if n == 10_000 {
                        more = true;
                        break;
                    }
                }
                mk(0, Kind::Folder { items: n, more })
            }
            Err(e) => mk(0, Kind::Unreadable(e.to_string())),
        };
    }
    let size = md.len();
    if is_image(path) {
        return mk(size, Kind::Image);
    }
    let mut buf = vec![0u8; MAX_PREVIEW_BYTES];
    let n = match File::open(path).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => n,
        Err(e) => return mk(size, Kind::Unreadable(e.to_string())),
    };
    buf.truncate(n);
    if !looks_like_text(&buf) {
        return mk(size, Kind::Binary);
    }
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.lines().collect();
    let cut_by_lines = all.len() > MAX_PREVIEW_LINES;
    let lines: Vec<String> = all.into_iter().take(MAX_PREVIEW_LINES).map(str::to_string).collect();
    let truncated = cut_by_lines || size > n as u64;
    mk(size, Kind::Text { lines, truncated, lang: Lang::from_path(path) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn classes(lang: Lang, line: &str) -> Vec<(String, Class)> {
        tokenize(lang, line)
    }

    #[test]
    fn tokens_always_concatenate_back_to_the_line() {
        for (lang, line) in [
            (Lang::Rust, r#"let s = "a // not a comment"; // real comment"#),
            (Lang::Python, "def f(x): return x + 1  # note"),
            (Lang::JavaScript, "const n = 0xFF; // hex"),
            (Lang::Plain, "it's just prose with 'an apostrophe"),
            (Lang::Rust, "fn longer<'a>(x: &'a str) -> &'a str {"),
            (Lang::Json, r#"{"k": [1, 2.5, true, null]}"#),
            (Lang::Markdown, "## A heading"),
            (Lang::Shell, "echo \"unterminated"),
            (Lang::Rust, ""),
            (Lang::Rust, "héllo wörld // ünïcode"),
        ] {
            let joined: String = tokenize(lang, line).into_iter().map(|(t, _)| t).collect();
            assert_eq!(joined, line, "{lang:?}");
        }
    }

    #[test]
    fn classifies_keywords_strings_comments_and_numbers() {
        let t = classes(Lang::Rust, r#"let x = "hi"; // done"#);
        assert!(t.contains(&("let".into(), Class::Keyword)));
        assert!(t.contains(&("\"hi\"".into(), Class::String)));
        assert_eq!(t.last().unwrap(), &("// done".to_string(), Class::Comment));
        let n = classes(Lang::Python, "x = 42");
        assert!(n.contains(&("42".into(), Class::Number)));
        let s = classes(Lang::Rust, r#"let s = "a // b";"#);
        assert!(!s.iter().any(|(_, c)| *c == Class::Comment), "// inside a string is not a comment");
        let lt = classes(Lang::Rust, "fn longer<'a>(x: &'a str) -> &'a str {");
        assert!(!lt.iter().any(|(_, c)| *c == Class::String), "lifetimes are not strings: {lt:?}");
        let ch = classes(Lang::Rust, r"let c = 'x'; let n = '\n';");
        assert_eq!(ch.iter().filter(|(_, c)| *c == Class::String).count(), 2, "char literals are: {ch:?}");
        assert_eq!(classes(Lang::Markdown, "# Title"), vec![("# Title".to_string(), Class::Heading)]);
        assert_eq!(classes(Lang::Plain, "if for fn")[0].1, Class::Plain, "plain text has no keywords");
    }

    #[test]
    fn text_files_show_their_lines_and_language() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.rs");
        fs::write(&p, "fn main() {}\nlet x = 1;\n").unwrap();
        let v = load(&p);
        assert_eq!(v.size, 24);
        assert_eq!(v.kind, Kind::Text { lines: vec!["fn main() {}".into(), "let x = 1;".into()], truncated: false, lang: Lang::Rust });
    }

    #[test]
    fn large_files_are_cut_by_bytes_and_by_lines() {
        let d = tempfile::tempdir().unwrap();
        let big = d.path().join("big.txt");
        fs::write(&big, "x".repeat(200_000)).unwrap();
        match load(&big).kind {
            Kind::Text { truncated, lines, .. } => assert!(truncated && lines.len() == 1),
            k => panic!("{k:?}"),
        }
        let many = d.path().join("many.txt");
        fs::write(&many, "l\n".repeat(1000)).unwrap();
        match load(&many).kind {
            Kind::Text { truncated, lines, .. } => assert!(truncated && lines.len() == MAX_PREVIEW_LINES),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn a_multibyte_character_cut_at_the_limit_is_still_text() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("u.txt");
        // Fill to just under the limit, then a 3-byte character straddling it.
        let mut s = "a".repeat(MAX_PREVIEW_BYTES - 1);
        s.push('€');
        s.push_str(&"b".repeat(100));
        fs::write(&p, s).unwrap();
        assert!(matches!(load(&p).kind, Kind::Text { .. }));
    }

    #[test]
    fn binary_images_folders_and_errors_are_told_apart() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("blob.dat");
        fs::write(&bin, [0u8, 1, 2, 0, 255, 254]).unwrap();
        assert_eq!(load(&bin).kind, Kind::Binary);
        let img = d.path().join("pic.PNG");
        fs::write(&img, b"not really a png").unwrap();
        assert_eq!(load(&img).kind, Kind::Image, "images go by extension; the view decodes them");
        let dir = d.path().join("folder");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("one"), b"1").unwrap();
        fs::write(dir.join("two"), b"2").unwrap();
        assert_eq!(load(&dir).kind, Kind::Folder { items: 2, more: false });
        assert!(matches!(load(&d.path().join("nope")).kind, Kind::Unreadable(_)));
        let empty = d.path().join("empty.txt");
        fs::write(&empty, b"").unwrap();
        assert_eq!(load(&empty).kind, Kind::Text { lines: vec![], truncated: false, lang: Lang::Plain });
    }
}
