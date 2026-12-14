//! Incremental log line buffer with filtering, ANSI stripping and level detection.
//!
//! Line indices are relative to the current buffer content (`0..len()`); once the
//! buffer is full the oldest lines are evicted and [`LogBuffer::dropped`] grows, so
//! callers that need stable ids can use `dropped() + index`.

use std::collections::VecDeque;
use std::fmt;

use regex::{Regex, RegexBuilder};

use crate::ansi;

/// Severity detected in a log line. Ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Level {
    /// No recognisable level marker.
    Unknown = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
}

impl Level {
    /// Parses a level name as used in the UI (`error`, `warn`, `info`, `debug`).
    /// Empty, `all` or unknown names return `None` (no level filtering).
    pub fn parse(name: &str) -> Option<Level> {
        match name.trim().to_ascii_lowercase().as_str() {
            "error" | "err" => Some(Level::Error),
            "warn" | "warning" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" | "trace" => Some(Level::Debug),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Unknown => "",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// How many leading bytes of a line are inspected for a level marker.
const LEVEL_SCAN_BYTES: usize = 200;

/// Detects the level of an (ANSI-stripped) log line from common markers:
/// `ERROR`, `[warn]`, `level=info`, `"level":"debug"`, klog prefixes (`E1214 ...`).
pub fn detect_level(plain: &str) -> Level {
    let mut end = plain.len().min(LEVEL_SCAN_BYTES);
    while !plain.is_char_boundary(end) {
        end -= 1;
    }
    let head = &plain[..end];
    for (i, word) in head.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).enumerate() {
        if i == 0
            && let Some(level) = klog_level(word)
        {
            return level;
        }
        let level = match word.len() {
            3..=8 => word_level(word),
            _ => Level::Unknown,
        };
        if level != Level::Unknown {
            return level;
        }
    }
    Level::Unknown
}

fn word_level(word: &str) -> Level {
    let mut buf = [0u8; 8];
    let lower = &mut buf[..word.len()];
    lower.copy_from_slice(word.as_bytes());
    lower.make_ascii_lowercase();
    match &*lower {
        b"error" | b"err" | b"fatal" | b"panic" | b"crit" | b"critical" | b"alert" | b"emerg" => Level::Error,
        b"warn" | b"warning" => Level::Warn,
        b"info" | b"notice" => Level::Info,
        b"debug" | b"trace" | b"dbg" => Level::Debug,
        _ => Level::Unknown,
    }
}

/// klog/glog header: `Lmmdd` followed by a time, e.g. `E1214 10:00:00.000000 ...`.
fn klog_level(word: &str) -> Option<Level> {
    let bytes = word.as_bytes();
    if bytes.len() != 5 || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    match bytes[0] {
        b'E' | b'F' => Some(Level::Error),
        b'W' => Some(Level::Warn),
        b'I' => Some(Level::Info),
        b'D' => Some(Level::Debug),
        _ => None,
    }
}

/// One stored line.
#[derive(Debug, Clone)]
struct Line {
    raw: String,
    /// ANSI-stripped text; `None` when identical to `raw`.
    plain: Option<String>,
    level: Level,
}

impl Line {
    fn new(raw: String) -> Self {
        let plain = if ansi::is_plain(&raw) { None } else { Some(ansi::strip(&raw)) };
        let level = detect_level(plain.as_deref().unwrap_or(&raw));
        Line { raw, plain, level }
    }

    fn plain(&self) -> &str {
        self.plain.as_deref().unwrap_or(&self.raw)
    }
}

/// Error returned by [`LogBuffer::filter`] for an invalid query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterError(pub String);

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid filter: {}", self.0)
    }
}

impl std::error::Error for FilterError {}

/// A text query compiled once and applied to many lines.
#[derive(Debug)]
pub struct Matcher {
    regex: Option<Regex>,
}

/// Upper bound for compiled regex size, so a hostile pattern cannot exhaust memory.
const REGEX_SIZE_LIMIT: usize = 4 << 20;

impl Matcher {
    /// Builds a matcher. An empty query matches everything. Plain-text queries are
    /// escaped and compiled as literals (the regex engine has fast literal search).
    pub fn new(query: &str, is_regex: bool, case_sensitive: bool) -> Result<Self, FilterError> {
        if query.is_empty() {
            return Ok(Matcher { regex: None });
        }
        let pattern = if is_regex { query.to_owned() } else { regex::escape(query) };
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!case_sensitive)
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(|e| FilterError(e.to_string()))?;
        Ok(Matcher { regex: Some(regex) })
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.regex.as_ref().is_none_or(|r| r.is_match(text))
    }
}

/// Bounded buffer of log lines fed with arbitrary text chunks.
#[derive(Debug)]
pub struct LogBuffer {
    lines: VecDeque<Line>,
    max_lines: usize,
    partial: String,
    dropped: u64,
}

impl LogBuffer {
    /// Creates a buffer that keeps at most `max_lines` complete lines (minimum 1).
    pub fn new(max_lines: usize) -> Self {
        let max_lines = max_lines.max(1);
        LogBuffer {
            lines: VecDeque::with_capacity(max_lines.min(1 << 16)),
            max_lines,
            partial: String::new(),
            dropped: 0,
        }
    }

    /// Appends a chunk. Complete lines (terminated by `\n`, optional `\r` removed) are
    /// stored; a trailing partial line is kept until the next chunk or [`flush`](Self::flush).
    /// Returns the number of complete lines added.
    pub fn push(&mut self, chunk: &str) -> usize {
        let mut added = 0;
        let mut rest = chunk;
        while let Some(pos) = rest.find('\n') {
            let (head, tail) = rest.split_at(pos);
            rest = &tail[1..];
            let mut line = std::mem::take(&mut self.partial);
            line.push_str(head);
            if line.ends_with('\r') {
                line.pop();
            }
            self.push_line(line);
            added += 1;
        }
        self.partial.push_str(rest);
        added
    }

    /// Commits a pending partial line, if any. Returns `true` when a line was added.
    pub fn flush(&mut self) -> bool {
        if self.partial.is_empty() {
            return false;
        }
        let line = std::mem::take(&mut self.partial);
        self.push_line(line);
        true
    }

    fn push_line(&mut self, raw: String) {
        if self.lines.len() == self.max_lines {
            self.lines.pop_front();
            self.dropped += 1;
        }
        self.lines.push_back(Line::new(raw));
    }

    /// Number of complete lines currently stored.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Lines evicted since creation (or the last [`clear`](Self::clear)).
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The pending partial line (not yet terminated).
    pub fn partial(&self) -> &str {
        &self.partial
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.partial.clear();
        self.dropped = 0;
    }

    /// Indices of lines whose ANSI-stripped text matches the query.
    pub fn filter(&self, query: &str, is_regex: bool, case_sensitive: bool) -> Result<Vec<u32>, FilterError> {
        self.search(query, is_regex, case_sensitive, None)
    }

    /// Indices of lines at `min_level` or more severe (lines without a level are excluded).
    pub fn filter_level(&self, min_level: Level) -> Vec<u32> {
        self.collect(|line| line.level >= min_level && line.level != Level::Unknown)
    }

    /// Combined text + level filter. `min_level = None` disables level filtering.
    pub fn search(
        &self,
        query: &str,
        is_regex: bool,
        case_sensitive: bool,
        min_level: Option<Level>,
    ) -> Result<Vec<u32>, FilterError> {
        self.search_from(query, is_regex, case_sensitive, min_level, 0)
    }

    /// Like [`LogBuffer::search`], over the lines from `start` on (indices stay absolute
    /// within the buffer), so callers can extend an earlier result with new lines only.
    pub fn search_from(
        &self,
        query: &str,
        is_regex: bool,
        case_sensitive: bool,
        min_level: Option<Level>,
        start: usize,
    ) -> Result<Vec<u32>, FilterError> {
        let matcher = Matcher::new(query, is_regex, case_sensitive)?;
        Ok(self.collect_from(start, |line| {
            min_level.is_none_or(|min| line.level >= min && line.level != Level::Unknown)
                && matcher.is_match(line.plain())
        }))
    }

    fn collect(&self, keep: impl FnMut(&Line) -> bool) -> Vec<u32> {
        self.collect_from(0, keep)
    }

    fn collect_from(&self, start: usize, mut keep: impl FnMut(&Line) -> bool) -> Vec<u32> {
        // Buffers larger than u32::MAX lines are not supported by the JS side either.
        let start = start.min(self.lines.len());
        self.lines.range(start..).enumerate().filter(|(_, l)| keep(l)).map(|(i, _)| (start + i) as u32).collect()
    }

    /// Lines in `start..end` (clamped). `plain` selects ANSI-stripped text.
    pub fn lines(&self, start: usize, end: usize, plain: bool) -> Vec<String> {
        let end = end.min(self.lines.len());
        let start = start.min(end);
        self.lines.range(start..end).map(|l| Self::text(l, plain).to_owned()).collect()
    }

    /// Lines at the given indices; out-of-range indices yield empty strings.
    pub fn lines_at(&self, indices: &[u32], plain: bool) -> Vec<String> {
        indices
            .iter()
            .map(|&i| self.lines.get(i as usize).map(|l| Self::text(l, plain).to_owned()).unwrap_or_default())
            .collect()
    }

    /// Levels at the given indices (`Level as u8`); out-of-range indices yield `Unknown`.
    pub fn levels_at(&self, indices: &[u32]) -> Vec<u8> {
        indices.iter().map(|&i| self.lines.get(i as usize).map_or(Level::Unknown, |l| l.level) as u8).collect()
    }

    pub fn level(&self, index: usize) -> Option<Level> {
        self.lines.get(index).map(|l| l.level)
    }

    fn text(line: &Line, plain: bool) -> &str {
        if plain { line.plain() } else { &line.raw }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> LogBuffer {
        let mut b = LogBuffer::new(100);
        b.push(text);
        b
    }

    #[test]
    fn push_splits_lines_and_keeps_partial() {
        let mut b = LogBuffer::new(10);
        assert_eq!(b.push("one\ntw"), 1);
        assert_eq!(b.partial(), "tw");
        assert_eq!(b.push("o\r\nthree\n"), 2);
        assert_eq!(b.lines(0, 10, false), vec!["one", "two", "three"]);
        assert_eq!(b.partial(), "");
        b.push("tail");
        assert_eq!(b.len(), 3);
        assert!(b.flush());
        assert!(!b.flush());
        assert_eq!(b.lines(3, 4, false), vec!["tail"]);
    }

    #[test]
    fn empty_lines_are_kept() {
        let b = buffer("a\n\nb\n");
        assert_eq!(b.lines(0, 99, false), vec!["a", "", "b"]);
    }

    #[test]
    fn evicts_oldest_when_full() {
        let mut b = LogBuffer::new(2);
        b.push("1\n2\n3\n");
        assert_eq!(b.len(), 2);
        assert_eq!(b.dropped(), 1);
        assert_eq!(b.lines(0, 2, false), vec!["2", "3"]);
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.dropped(), 0);
    }

    #[test]
    fn filter_text_case_and_regex() {
        let b = buffer("Hello world\nhello there\nbye\na.b\n");
        assert_eq!(b.filter("hello", false, false).unwrap(), vec![0, 1]);
        assert_eq!(b.filter("hello", false, true).unwrap(), vec![1]);
        assert_eq!(b.filter("a.b", false, true).unwrap(), vec![3]);
        assert_eq!(b.filter("^b|wor", true, true).unwrap(), vec![0, 2]);
        assert_eq!(b.filter("", false, false).unwrap().len(), 4);
        assert!(b.filter("(", true, false).is_err());
    }

    #[test]
    fn filter_ignores_ansi_codes() {
        let b = buffer("\x1b[31mERR\x1b[0mOR here\nplain\n");
        assert_eq!(b.filter("error here", false, false).unwrap(), vec![0]);
        assert_eq!(b.lines(0, 1, true), vec!["ERROR here"]);
        assert_eq!(b.lines(0, 1, false), vec!["\x1b[31mERR\x1b[0mOR here"]);
    }

    #[test]
    fn search_from_extends_an_earlier_result() {
        let mut b = LogBuffer::new(100);
        b.push("a error\nb info\nc error\n");
        let first = b.search("error", false, false, None).unwrap();
        b.push("d error\ne debug\n");
        let mut extended = first.clone();
        extended.extend(b.search_from("error", false, false, None, 3).unwrap());
        assert_eq!(extended, b.search("error", false, false, None).unwrap());
        assert_eq!(b.search_from("", false, false, None, 99).unwrap(), Vec::<u32>::new());
        assert_eq!(b.search_from("", false, false, Some(Level::Error), 1).unwrap(), vec![2, 3]);
    }

    #[test]
    fn detects_levels() {
        assert_eq!(detect_level("2026-12-14T10:00:00Z ERROR db down"), Level::Error);
        assert_eq!(detect_level("[warn] disk 91%"), Level::Warn);
        assert_eq!(detect_level("time=x level=info msg=started"), Level::Info);
        assert_eq!(detect_level(r#"{"level":"debug","msg":"x"}"#), Level::Debug);
        assert_eq!(detect_level("E1214 10:00:00.000 1 main.go:1] failed"), Level::Error);
        assert_eq!(detect_level("W1214 10:00:00.000 1 main.go:1] slow"), Level::Warn);
        assert_eq!(detect_level("panic: runtime error"), Level::Error);
        assert_eq!(detect_level("GET /information 200"), Level::Unknown);
        assert_eq!(detect_level("nothing to see"), Level::Unknown);
    }

    #[test]
    fn level_scan_respects_char_boundaries() {
        let line = format!("{}é info", "x".repeat(LEVEL_SCAN_BYTES - 1));
        assert_eq!(detect_level(&line), Level::Unknown);
    }

    #[test]
    fn filter_by_level_and_combined_search() {
        let b = buffer("ERROR a\nWARN b\nINFO a\nDEBUG c\nno level a\n");
        assert_eq!(b.filter_level(Level::Warn), vec![0, 1]);
        assert_eq!(b.filter_level(Level::Debug), vec![0, 1, 2, 3]);
        assert_eq!(b.search("a", false, true, Some(Level::Info)).unwrap(), vec![0, 2]);
        assert_eq!(b.search("a", false, true, None).unwrap(), vec![0, 2, 4]);
        assert_eq!(b.levels_at(&[0, 3, 4, 99]), vec![4, 1, 0, 0]);
    }

    #[test]
    fn parse_level_names() {
        assert_eq!(Level::parse("WARNING"), Some(Level::Warn));
        assert_eq!(Level::parse("all"), None);
        assert_eq!(Level::parse(""), None);
        assert_eq!(Level::Error.as_str(), "error");
    }

    #[test]
    fn lines_ranges_are_clamped() {
        let b = buffer("a\nb\n");
        assert!(b.lines(5, 9, false).is_empty());
        assert_eq!(b.lines(1, 99, false), vec!["b"]);
        assert_eq!(b.lines_at(&[1, 7], false), vec!["b".to_owned(), String::new()]);
    }
}
