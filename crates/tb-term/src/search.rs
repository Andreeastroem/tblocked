//! The search engine (ARCHITECTURE §14): one compiled query, run line by line over
//! frozen output. Matches are reported in display cells, the unit the UI draws in, so a
//! highlight lands on the right cells whatever the characters' byte lengths.
//!
//! Pure and `Send`: the pane search and search-all-panes jobs run it on the worker thread
//! over `Arc<FrozenLines>` snapshots.

use regex_automata::meta::Regex;
use regex_automata::util::syntax;

use crate::blocks::{FrozenLines, char_width};

/// What the user typed plus the toggles (⌥C case, ⌥R regex).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub regex: bool,
}

/// A compiled query.
#[derive(Clone, Debug)]
pub struct Matcher {
    re: Regex,
}

/// Escape a literal for the regex syntax.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        // regex-syntax's meta characters (as its own `escape`).
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Matcher {
    /// `Ok(None)` for an empty query; `Err` with a short reason for a bad regex.
    pub fn new(q: &Query) -> Result<Option<Matcher>, String> {
        if q.text.is_empty() {
            return Ok(None);
        }
        let pattern = if q.regex { q.text.clone() } else { escape(&q.text) };
        let re = Regex::builder()
            .syntax(syntax::Config::new().case_insensitive(!q.case).unicode(true))
            .build(&pattern)
            .map_err(|e| {
                let s = e.to_string();
                // The full message repeats the pattern over several lines; keep the gist.
                s.lines().last().unwrap_or("invalid regex").trim().to_string()
            })?;
        Ok(Some(Matcher { re }))
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.re.is_match(s)
    }

    /// Call `f(start_cell, end_cell)` for every non-empty match in `s`.
    pub fn find_cells(&self, s: &str, mut f: impl FnMut(u32, u32)) {
        // Walk the text once, converting byte offsets to cells as matches come in order.
        let mut at_byte = 0usize;
        let mut at_cell = 0u32;
        let cells_to = |from_b: usize, from_c: u32, to: usize| -> u32 {
            from_c + s[from_b..to].chars().map(char_width).sum::<u32>()
        };
        for m in self.re.find_iter(s) {
            if m.is_empty() {
                continue;
            }
            let start = cells_to(at_byte, at_cell, m.start());
            let end = cells_to(m.start(), start, m.end());
            f(start, end);
            at_byte = m.end();
            at_cell = end;
        }
    }

    /// Call `f(byte range, start_cell, end_cell)` for every non-empty match in `s`.
    pub fn find_spans(&self, s: &str, mut f: impl FnMut(std::ops::Range<usize>, u32, u32)) {
        let (mut at_byte, mut at_cell) = (0usize, 0u32);
        for m in self.re.find_iter(s) {
            if m.is_empty() {
                continue;
            }
            let start = at_cell + s[at_byte..m.start()].chars().map(char_width).sum::<u32>();
            let end = start + s[m.start()..m.end()].chars().map(char_width).sum::<u32>();
            f(m.start()..m.end(), start, end);
            (at_byte, at_cell) = (m.end(), end);
        }
    }

    /// Count the non-empty matches in `s`.
    pub fn count(&self, s: &str) -> usize {
        self.re.find_iter(s).filter(|m| !m.is_empty()).count()
    }
}

/// One match: the line within its block (`-1` = the command), and its cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub line: i32,
    pub start: u32,
    pub end: u32,
}

/// Search one block's command and/or output. Stops adding hits at `limit` (they are
/// still counted). Returns the number of matches.
pub fn search_block(
    m: &Matcher,
    command: Option<&str>,
    out: Option<&FrozenLines>,
    limit: usize,
    hits: &mut Vec<Hit>,
    cancelled: &dyn Fn() -> bool,
) -> usize {
    let mut n = 0;
    let mut push = |line: i32, s: u32, e: u32, hits: &mut Vec<Hit>| {
        n += 1;
        if hits.len() < limit {
            hits.push(Hit { line, start: s, end: e });
        }
    };
    if let Some(c) = command {
        // A multi-line command is searched as one string; cells count from its start.
        m.find_cells(c, |s, e| push(-1, s, e, hits));
    }
    if let Some(out) = out {
        for i in 0..out.len() {
            if i % 4096 == 0 && cancelled() {
                break;
            }
            m.find_cells(out.line_text(i), |s, e| push(i as i32, s, e, hits));
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Style;

    fn q(text: &str, case: bool, regex: bool) -> Query {
        Query { text: text.into(), case, regex }
    }

    #[test]
    fn literal_case_and_regex() {
        let m = Matcher::new(&q("a.b", false, false)).unwrap().unwrap();
        assert!(m.is_match("xA.Bx"));
        assert!(!m.is_match("axb"));
        let m = Matcher::new(&q("a.b", true, true)).unwrap().unwrap();
        assert!(m.is_match("axb"));
        assert!(!m.is_match("AXB"));
        assert!(Matcher::new(&q("(", false, true)).is_err());
        assert!(Matcher::new(&q("", false, true)).unwrap().is_none());
        assert!(Matcher::new(&q("[x]+ (y)", false, false)).unwrap().unwrap().is_match("[x]+ (y)"));
    }

    #[test]
    fn cells_account_for_wide_characters() {
        let m = Matcher::new(&q("ok", false, false)).unwrap().unwrap();
        let mut got = Vec::new();
        m.find_cells("界é ok ok", |s, e| got.push((s, e)));
        // 界 = 2 cells, é = 1, space = 1.
        assert_eq!(got, [(4, 6), (7, 9)]);
        // Empty matches are skipped.
        let m = Matcher::new(&q("x*", false, true)).unwrap().unwrap();
        let mut got = Vec::new();
        m.find_cells("ab", |s, e| got.push((s, e)));
        assert!(got.is_empty());
    }

    #[test]
    fn blocks_report_lines() {
        let mut out = FrozenLines::default();
        out.push_str("one error\nfine\nerror error", Style::default());
        let m = Matcher::new(&q("error", false, false)).unwrap().unwrap();
        let mut hits = Vec::new();
        let n = search_block(&m, Some("grep error"), Some(&out), 3, &mut hits, &|| false);
        assert_eq!(n, 4);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0], Hit { line: -1, start: 5, end: 10 });
        assert_eq!(hits[1], Hit { line: 0, start: 4, end: 9 });
        assert_eq!(hits[2].line, 2);
    }
}
