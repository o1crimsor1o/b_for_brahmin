//! Mod config files (INI, JSON/JSONC and XML) opened for editing: checking that they are well formed, coloring them for the GUI's editor, and
//! saving them after a backup. A broken file is never saved: the editor keeps the text so it can be fixed.

use crate::{activity, safe_files::Folder, tr};
use anyhow::{Context, Result};
use std::{collections::HashSet, ops::Range, path::Path, time::{SystemTime, UNIX_EPOCH}};

/// Configuration file format used for validation and highlighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// INI sections and key-value assignments.
    Ini,
    /// JSON or JSON5 data.
    Json,
    /// XML document.
    Xml,
}
/// The kind of a config file by its extension: `.ini` and `.cfg` are INI, `.json` and `.jsonc` use JSON with optional comments, and `.xml` is XML; anything else is not edited here.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match extension.as_str() { "ini" | "cfg" => Some(Kind::Ini), "json" | "jsonc" => Some(Kind::Json), "xml" => Some(Kind::Xml), _ => None }
}

/// Something wrong in a config file: the line (from 1), what is wrong, and whether it is an error (the file is not saved) or a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// One-based line number associated with the issue.
    pub line: usize,
    /// Message describing the issue.
    pub message: String,
    /// Whether the issue is an error that blocks a save.
    pub error: bool,
}
impl Problem {
    /// Format the issue with its line number.
    pub fn text(&self) -> String { tr!("line {line}: {message}", line = self.line, message = self.message) }
}

/// Everything wrong with `text` as a config file of `kind`.
pub fn check(kind: Kind, text: &str) -> Vec<Problem> {
    match kind {
        Kind::Json => match parse_jsonc(text) {
            Ok(_) => Vec::new(),
            Err(problem) => vec![problem],
        },
        Kind::Xml => {
            let options = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 100_000, ..Default::default() };
            match roxmltree::Document::parse_with_options(text, options) {
                Ok(_) => Vec::new(),
                Err(error) => vec![Problem { line: error.pos().row as usize, message: tr!("not valid XML: {error}", error = error.to_string()), error: true }],
            }
        }
        Kind::Ini => {
            let mut problems = Vec::new();
            let mut sections: HashSet<String> = HashSet::new();
            let (mut section, mut keys): (Option<String>, HashSet<String>) = (None, HashSet::new());
            for (at, raw) in text.lines().enumerate() {
                let (line, trimmed) = (at + 1, raw.trim());
                let problem = |message: String, error: bool| Problem { line, message, error };
                if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') { continue; }
                if let Some(header) = trimmed.strip_prefix('[') {
                    let Some(name) = header.strip_suffix(']') else { problems.push(problem(tr!("a section header needs a closing ]").into(), true)); continue };
                    let name = name.trim().to_lowercase();
                    if !sections.insert(name.clone()) { problems.push(problem(tr!("the section [{name}] appears twice; the game reads only one", name), false)); }
                    (section, keys) = (Some(name), HashSet::new());
                    continue;
                }
                let Some((key, _)) = trimmed.split_once('=') else { problems.push(problem(tr!("not a key=value line or a [section]").into(), false)); continue };
                let key = key.trim();
                if key.is_empty() { problems.push(problem(tr!("a value without a key").into(), true)); continue; }
                if section.is_none() { problems.push(problem(tr!("{key} is outside any [section]", key), false)); }
                if !keys.insert(key.to_lowercase()) { problems.push(problem(tr!("{key} is set twice in this section; only one counts", key), false)); }
            }
            problems
        }
    }
}

/// Read JSON with comments and optional trailing commas. Masking keeps parser line
/// numbers aligned with the original source, which is saved without reformatting.
pub(crate) fn parse_jsonc(text: &str) -> std::result::Result<serde_json::Value, Problem> {
    let source = text.as_bytes();
    let mut masked = source.to_vec();
    let mut at = if source.starts_with(b"\xef\xbb\xbf") { masked[..3].fill(b' '); 3 } else { 0 };
    let mut previous = None;
    let mut trailing = None;
    while at < source.len() {
        let start = at;
        let comment_end = if source[start..].starts_with(b"//") {
            Some(source[start + 2..].iter().position(|byte| matches!(byte, b'\r' | b'\n'))
                .map_or(source.len(), |end| start + 2 + end))
        } else if source[start..].starts_with(b"/*") {
            let Some(end) = source[start + 2..].windows(2).position(|pair| pair == b"*/") else {
                let line = source[..start].iter().filter(|byte| **byte == b'\n').count() + 1;
                return Err(Problem { line, message: tr!("Unterminated block comment").into(), error: true });
            };
            Some(start + end + 4)
        } else { None };
        if let Some(end) = comment_end {
            for byte in &mut masked[start..end] {
                if !matches!(*byte, b'\r' | b'\n') { *byte = b' '; }
            }
            at = end;
            continue;
        }
        let byte = source[at];
        at += 1;
        if byte.is_ascii_whitespace() { continue; }
        if let Some(comma) = trailing.take() {
            if matches!(byte, b'}' | b']') { masked[comma] = b' '; }
        }
        if byte == b',' && !matches!(previous, None | Some(b'{' | b'[' | b',' | b':')) {
            trailing = Some(start);
        } else if byte == b'"' {
            while at < source.len() {
                let each = source[at];
                at += 1;
                if each == b'"' { break; }
                if each == b'\\' { at = (at + 1).min(source.len()); }
            }
        }
        previous = Some(byte);
    }
    serde_json::from_slice(&masked).map_err(|error| Problem {
        line: error.line().max(1),
        message: tr!("not valid JSON: {error}", error = error.to_string().split(" at line").next().unwrap_or_default()),
        error: true,
    })
}

/// What a piece of a line is, for coloring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    /// Unclassified text.
    Plain,
    /// INI section heading.
    Section,
    /// Property name or INI key.
    Key,
    /// INI assignment value.
    Value,
    /// Comment text.
    Comment,
    /// Quoted string content.
    Text,
    /// Numeric literal.
    Number,
    /// Boolean or null literal.
    Literal,
    /// Structural punctuation.
    Punctuation,
}

/// The pieces of one line (byte ranges, covering it all) for coloring.
pub fn highlight(kind: Kind, line: &str) -> Vec<(Range<usize>, Token)> {
    let mut out = Vec::new();
    match kind {
        Kind::Xml => return highlight_xml(line),
        Kind::Ini => {
            let start = line.len() - line.trim_start().len();
            let trimmed = line.trim_start();
            if start > 0 { out.push((0..start, Token::Plain)); }
            if trimmed.starts_with(';') || trimmed.starts_with('#') { out.push((start..line.len(), Token::Comment)); }
            else if trimmed.starts_with('[') { out.push((start..line.len(), Token::Section)); }
            else if let Some(equals) = line.find('=') {
                out.push((start..equals, Token::Key));
                out.push((equals..equals + 1, Token::Punctuation));
                out.push((equals + 1..line.len(), Token::Value));
            } else if start < line.len() { out.push((start..line.len(), Token::Plain)); }
        }
        Kind::Json => {
            let bytes = line.as_bytes();
            let mut at = 0;
            while at < bytes.len() {
                let begin = at;
                let token = match bytes[at] {
                    b'"' => {
                        at += 1;
                        while at < bytes.len() && bytes[at] != b'"' { at += if bytes[at] == b'\\' { 2 } else { 1 }; }
                        at = (at + 1).min(bytes.len());
                        // a string followed by a colon is a key
                        if line[at..].trim_start().starts_with(':') { Token::Key } else { Token::Text }
                    }
                    b'{' | b'}' | b'[' | b']' | b',' | b':' => { at += 1; Token::Punctuation }
                    b'-' | b'0'..=b'9' => { while at < bytes.len() && matches!(bytes[at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') { at += 1; } Token::Number }
                    b if b.is_ascii_alphabetic() => { while at < bytes.len() && bytes[at].is_ascii_alphabetic() { at += 1; } if matches!(&line[begin..at], "true" | "false" | "null") { Token::Literal } else { Token::Plain } }
                    _ => { at += line[at..].chars().next().map_or(1, char::len_utf8); Token::Plain }
                };
                out.push((begin..at.min(bytes.len()), token));
            }
        }
    }
    out
}

/// Byte ranges for a full document, retaining newlines and multiline XML tokens.
pub fn highlight_document(kind: Kind, text: &str) -> Vec<(Range<usize>, Token)> {
    if kind == Kind::Xml { return highlight_xml(text); }
    if kind == Kind::Json { return crate::in_game::highlight(text); }
    let mut offset = 0;
    let mut tokens = Vec::new();
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        tokens.extend(highlight(kind, body).into_iter().map(|(range, token)| ((range.start + offset)..(range.end + offset), token)));
        if body.len() != line.len() { tokens.push((offset + body.len()..offset + line.len(), Token::Plain)); }
        offset += line.len();
    }
    tokens
}

fn highlight_xml(text: &str) -> Vec<(Range<usize>, Token)> {
    let mut cursor = 0;
    let mut tokens = Vec::new();
    while let Some(relative) = text[cursor..].find('<') {
        let start = cursor + relative;
        if start > cursor { tokens.push((cursor..start, Token::Plain)); }
        let tail = &text[start..];
        let (length, token) = if let Some(comment) = tail.strip_prefix("<!--") {
            (comment.find("-->").map_or(tail.len(), |end| end + 7), Token::Comment)
        } else if let Some(cdata) = tail.strip_prefix("<![CDATA[") {
            (cdata.find("]]>").map_or(tail.len(), |end| end + 12), Token::Text)
        } else {
            let mut quote = None;
            let end = tail.char_indices().find_map(|(offset, ch)| {
                match quote {
                    Some(active) if ch == active => quote = None,
                    None if matches!(ch, '"' | '\'') => quote = Some(ch),
                    None if ch == '>' => return Some(offset + 1),
                    _ => {}
                }
                None
            });
            (end.unwrap_or(tail.len()), Token::Section)
        };
        cursor = start + length;
        tokens.push((start..cursor, token));
    }
    if cursor < text.len() { tokens.push((cursor..text.len(), Token::Plain)); }
    tokens
}

/// A config file's text, for editing. A file that is not UTF-8 is refused, so it is never rewritten wrongly.
pub fn open(path: &Path) -> Result<String> {
    let folder = Folder::open(path.parent().context(tr!("state directory missing"))?, false)?;
    let bytes = folder.read(path.file_name().context(tr!("the file has no name"))?)
        .with_context(|| format!("reading {}", path.display()))?;
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{}", tr!("{path} is not UTF-8 text; edit it with another program", path = path.display())))
}

/// Save an edited config file: refused while it has errors; otherwise the old file is copied to `Backups/configs-<stamp>/` first.
/// Returns a message that mentions any warnings left.
pub fn save(state_file: &Path, path: &Path, text: &str) -> Result<String> {
    let result = save_unlogged(state_file, path, text);
    activity::logged(state_file, "Edit config", result, |message| message.clone())
}
fn save_unlogged(state_file: &Path, path: &Path, text: &str) -> Result<String> {
    let kind = kind_of(path).with_context(|| tr!("{path} is not an INI, JSON or XML file", path = path.display()))?;
    let problems = check(kind, text);
    if let Some(error) = problems.iter().find(|problem| problem.error) { anyhow::bail!("{}", tr!("Not saved, {problem}", problem = error.text())); }
    let folder = Folder::open(path.parent().context(tr!("state directory missing"))?, true)?;
    let name = path.file_name().context(tr!("the file has no name"))?;
    match folder.read(name) {
        Ok(original) => {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let backup = state_file.parent().context(tr!("state directory missing"))?.join("Backups").join(format!("configs-{stamp}"));
            Folder::open(&backup, true)?.create(name, &original)?;
            folder.replace(name, &original, text.as_bytes())?;
        }
        Err(error) if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => folder.create(name, text.as_bytes())?,
        Err(error) => return Err(error),
    }
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(match problems.len() { 0 => tr!("Saved {name}", name), count => tr!("Saved {name} with {count} warning(s): {first}", name, count, first = problems[0].text()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::fs;

    #[test]
    fn ini_and_json_problems_are_found_by_line_and_only_errors_block_saving() {
        assert_eq!(kind_of(Path::new("a/b.INI")), Some(Kind::Ini));
        assert_eq!(kind_of(Path::new("x.json")), Some(Kind::Json));
        assert_eq!(kind_of(Path::new("x.txt")), None);
        let ini = "; comment\n[Main]\nbOn=1\nbOn=0\n[main]\nnot a pair\n=7\n[Broken\n";
        let found: Vec<(usize, bool)> = check(Kind::Ini, ini).iter().map(|problem| (problem.line, problem.error)).collect();
        assert_eq!(found, [(4, false), (5, false), (6, false), (7, true), (8, true)]);
        assert!(check(Kind::Ini, "[A]\nx=1\n[B]\nx=1\n").is_empty(), "the same key in two sections is fine");
        assert_eq!(check(Kind::Json, "{\"a\": 1}").len(), 0);
        let broken = check(Kind::Json, "{\n  \"a\": 1,\n  \"b\" 2\n}");
        assert_eq!((broken[0].line, broken[0].error), (3, true));
        assert!(broken[0].text().starts_with("line 3: not valid JSON"), "{}", broken[0].text());

        let dir = TempDir::new("configs");
        let state_file = dir.path().join("state/state.json");
        let file = dir.write("mods/Data/x.json", b"{\"a\": 1}");
        assert!(save(&state_file, &file, "{\"a\": }").unwrap_err().to_string().contains("Not saved, line 1"));
        assert_eq!(open(&file).unwrap(), "{\"a\": 1}", "a broken edit is not written");
        assert_eq!(save(&state_file, &file, "{\"a\": 2}").unwrap(), "Saved x.json");
        assert_eq!(open(&file).unwrap(), "{\"a\": 2}");
        let backups: Vec<_> = walkdir::WalkDir::new(dir.path().join("state/Backups")).into_iter().flatten().filter(|item| item.file_type().is_file()).collect();
        assert_eq!(fs::read_to_string(backups[0].path()).unwrap(), "{\"a\": 1}", "the old file is backed up");
        let ini = dir.write("mods/Data/x.ini", b"[A]\n");
        assert!(save(&state_file, &ini, "[A]\nk=1\nk=2\n").unwrap().contains("1 warning(s): line 3"));
        fs::write(&ini, [0xff, 0xfe]).unwrap();
        assert!(open(&ini).is_err(), "not UTF-8");
    }

    #[test]
    fn jsonc_preserves_comments_and_reports_errors_at_the_original_line() {
        let text = "\u{feff}{\r\n // comment\r\n \"url\": \"https://example.com/*literal*/\",\r\n \"values\": [1, /* comment\r\n continued */ 2,],\r\n}";
        let value = parse_jsonc(text).unwrap();
        assert_eq!(value["url"], "https://example.com/*literal*/");
        assert_eq!(value["values"], serde_json::json!([1, 2]));
        assert_eq!(parse_jsonc("{\n /* unclosed").unwrap_err().line, 2);
        for invalid in ["{,}", "[1,,]", "{\"a\":,}", "{unquoted: true}", "{\"a\": 'single'}", "[1/* comment */2]"] {
            assert!(parse_jsonc(invalid).is_err(), "{invalid}");
        }
        let tokens = highlight_document(Kind::Json, text);
        assert_eq!(tokens.iter().map(|(span, _)| &text[span.clone()]).collect::<String>(), text);
        assert!(tokens.iter().any(|(span, token)| *token == Token::Comment && text[span.clone()].contains("continued")));
        let dir = TempDir::new("jsonc-edit");
        let state_file = dir.path().join("state/state.json");
        let path = dir.write("rules.JSONC", b"{}");
        assert_eq!(kind_of(&path), Some(Kind::Json));
        save(&state_file, &path, text).unwrap();
        assert_eq!(open(&path).unwrap(), text);
    }

    #[test]
    fn xml_is_highlighted_validated_and_backed_up_without_following_links() {
        assert_eq!(kind_of(Path::new("rules.XML")), Some(Kind::Xml));
        let valid = "<rules><!-- multiline\n comment --><rule name='>'/>text</rules>";
        assert!(check(Kind::Xml, valid).is_empty());
        let broken = check(Kind::Xml, "<rules>\n<rule></rules>");
        assert_eq!((broken[0].line, broken[0].error), (2, true));
        assert!(!check(Kind::Xml, r#"<!DOCTYPE rules [<!ENTITY test SYSTEM "file:///example">]><rules>&test;</rules>"#).is_empty());
        let tokens = highlight_document(Kind::Xml, valid);
        assert_eq!(tokens.iter().map(|(range, _)| &valid[range.clone()]).collect::<String>(), valid);
        assert!(tokens.iter().any(|(span, token)| *token == Token::Comment && valid[span.clone()].contains('\n')));
        assert!(tokens.iter().any(|(span, token)| *token == Token::Section && &valid[span.clone()] == "<rule name='>'/>"));
        let dir = TempDir::new("xml-config");
        let state_file = dir.path().join("state/state.json");
        let path = dir.write("configs/rules.xml", valid.as_bytes());
        assert!(save(&state_file, &path, "<rules>").is_err());
        assert_eq!(open(&path).unwrap(), valid);
        save(&state_file, &path, "<rules/>").unwrap();
        assert_eq!(open(&path).unwrap(), "<rules/>");
        let backup = walkdir::WalkDir::new(dir.path().join("state/Backups")).into_iter().flatten().find(|entry| entry.file_type().is_file()).unwrap();
        assert_eq!(open(backup.path()).unwrap(), valid);
        let link = dir.path().join("configs/link.xml");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(open(&link).is_err());
        assert!(save(&state_file, &link, "<other/>").is_err());
        assert_eq!(open(&path).unwrap(), "<rules/>");
    }

    #[test]
    fn lines_are_split_into_colored_pieces_that_cover_them() {
        let pieces = |kind, line: &str| highlight(kind, line).into_iter().map(|(range, token)| (line[range].to_string(), token)).collect::<Vec<_>>();
        assert_eq!(pieces(Kind::Ini, "  fGamma=1.2"), [("  ".into(), Token::Plain), ("fGamma".into(), Token::Key), ("=".into(), Token::Punctuation), ("1.2".into(), Token::Value)]);
        assert_eq!(pieces(Kind::Ini, "[Display]"), [("[Display]".into(), Token::Section)]);
        assert_eq!(pieces(Kind::Ini, "; note"), [("; note".into(), Token::Comment)]);
        let json = pieces(Kind::Json, r#"  "on": true, "n": -1.5e3, "s": "a\"b""#);
        assert!(json.contains(&("\"on\"".into(), Token::Key)) && json.contains(&("true".into(), Token::Literal)) && json.contains(&("-1.5e3".into(), Token::Number)) && json.contains(&(r#""a\"b""#.into(), Token::Text)), "{json:?}");
        assert_eq!(json.iter().map(|(text, _)| text.as_str()).collect::<String>(), r#"  "on": true, "n": -1.5e3, "s": "a\"b""#);
    }
}
