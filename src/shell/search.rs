//! In-document find engine supporting plain text, case sensitivity, whole-word
//! boundaries, selection scoping, and a lightweight zero-dependency regex matcher
//! for both text buffers and extracted PDF text spans.

use std::collections::{HashMap, HashSet};

use super::media_io::PdfTextSpan;
use super::syntax::is_code_path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextMatch {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PdfMatch {
    pub display_page: usize,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn has_word_boundaries(haystack: &str, start: usize, end: usize) -> bool {
    let left_ok = haystack[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    let right_ok = haystack[end..]
        .chars()
        .next()
        .is_none_or(|c| !is_word_char(c));
    left_ok && right_ok
}

/// Find all non-overlapping matches of `query` in `haystack` (optionally
/// restricted to byte range `scope`).
pub fn find_text_matches(
    haystack: &str,
    query: &str,
    opts: SearchOptions,
    scope: Option<(usize, usize)>,
) -> Result<Vec<TextMatch>, String> {
    if query.is_empty() || haystack.is_empty() {
        return Ok(Vec::new());
    }
    let (scope_start, scope_end) = match scope {
        Some((a, b)) => {
            let lo = a.min(b).min(haystack.len());
            let hi = a.max(b).min(haystack.len());
            // Clamp to char boundaries.
            let lo = floor_char_boundary(haystack, lo);
            let hi = floor_char_boundary(haystack, hi);
            (lo, hi)
        }
        None => (0, haystack.len()),
    };
    if scope_start >= scope_end {
        return Ok(Vec::new());
    }

    if opts.use_regex {
        let re = MiniRegex::compile(query, opts.case_sensitive)?;
        let mut out = Vec::new();
        let slice = &haystack[scope_start..scope_end];
        let mut pos = 0;
        while pos <= slice.len() {
            if let Some((rel_s, rel_e)) = re.find_at(slice, pos) {
                let abs_s = scope_start + rel_s;
                let abs_e = scope_start + rel_e;
                if abs_e > abs_s
                    && (!opts.whole_word || has_word_boundaries(haystack, abs_s, abs_e))
                {
                    out.push(TextMatch {
                        start: abs_s,
                        end: abs_e,
                    });
                }
                if rel_e > rel_s {
                    pos = rel_e;
                } else if let Some(ch) = slice[rel_s..].chars().next() {
                    pos = rel_s + ch.len_utf8();
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        return Ok(out);
    }

    let mut out = Vec::new();
    let slice = &haystack[scope_start..scope_end];
    if opts.case_sensitive {
        let mut offset = 0;
        while let Some(rel) = slice[offset..].find(query) {
            let abs_s = scope_start + offset + rel;
            let abs_e = abs_s + query.len();
            if !opts.whole_word || has_word_boundaries(haystack, abs_s, abs_e) {
                out.push(TextMatch {
                    start: abs_s,
                    end: abs_e,
                });
            }
            offset += rel + query.len().max(1);
        }
    } else {
        // Case-insensitive search preserving exact UTF-8 byte offsets in `haystack`.
        let needle: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let mut chars: Vec<(usize, char)> = Vec::with_capacity(slice.len());
        for (byte_idx, ch) in slice.char_indices() {
            for lc in ch.to_lowercase() {
                chars.push((scope_start + byte_idx, lc));
            }
        }
        let nlen = needle.len();
        let mut i = 0;
        while i + nlen <= chars.len() {
            let mut matched = true;
            for j in 0..nlen {
                if chars[i + j].1 != needle[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                let abs_s = chars[i].0;
                let last_byte = chars[i + nlen - 1].0;
                let abs_e = last_byte
                    + haystack[last_byte..]
                        .chars()
                        .next()
                        .map(|c| c.len_utf8())
                        .unwrap_or(0);
                if !opts.whole_word || has_word_boundaries(haystack, abs_s, abs_e) {
                    out.push(TextMatch {
                        start: abs_s,
                        end: abs_e,
                    });
                }
                i += nlen;
            } else {
                i += 1;
            }
        }
    }

    Ok(out)
}

/// Find all matches across a PDF's displayed pages using extracted `PdfTextSpan`s.
pub fn find_pdf_matches(
    page_order: &[usize],
    page_texts: &[Vec<PdfTextSpan>],
    query: &str,
    opts: SearchOptions,
) -> Result<Vec<PdfMatch>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    // Validate regex upfront even if the PDF has no text spans.
    if opts.use_regex {
        let _ = MiniRegex::compile(query, opts.case_sensitive)?;
    }
    let mut out = Vec::new();
    for (display_page, &src_idx) in page_order.iter().enumerate() {
        let Some(spans) = page_texts.get(src_idx) else {
            continue;
        };
        for span in spans {
            let matches = find_text_matches(&span.text, query, opts, None)?;
            if matches.is_empty() {
                continue;
            }
            let total_chars = span.text.chars().count().max(1) as f32;
            let span_w = (span.x1 - span.x0).max(0.004);
            for m in matches {
                let c0 = span.text[..m.start].chars().count() as f32;
                let c1 = span.text[..m.end].chars().count() as f32;
                let x0 = span.x0 + span_w * (c0 / total_chars);
                let x1 = span.x0 + span_w * (c1 / total_chars);
                out.push(PdfMatch {
                    display_page,
                    x0,
                    y0: span.y0,
                    x1: x1.max(x0 + 0.004),
                    y1: span.y1,
                });
            }
        }
    }
    Ok(out)
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

// ---------- Lightweight zero-dependency regex engine ----------
// Supports literals, `.`, `^`, `$`, `*`, `+`, `?`, `[a-z]`, `[^...]`,
// `\d`, `\w`, `\s`, `\D`, `\W`, `\S`, escaped chars, `|`, and `(...)`.

#[derive(Clone, Debug)]
enum Atom {
    Any,
    Literal(char),
    Digit(bool),
    Word(bool),
    Space(bool),
    Class { negated: bool, ranges: Vec<(char, char)> },
    Group(Vec<Vec<Node>>),
    StartAnchor,
    EndAnchor,
}

#[derive(Clone, Copy, Debug)]
enum Quant {
    One,
    ZeroOrOne,
    ZeroOrMore,
    OneOrMore,
}

#[derive(Clone, Debug)]
struct Node {
    atom: Atom,
    quant: Quant,
}

struct MiniRegex {
    branches: Vec<Vec<Node>>,
    case_sensitive: bool,
}

impl MiniRegex {
    fn compile(pattern: &str, case_sensitive: bool) -> Result<Self, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut pos = 0;
        let branches = parse_alternation(&chars, &mut pos, false)?;
        Ok(Self {
            branches,
            case_sensitive,
        })
    }

    fn find_at(&self, text: &str, start_byte: usize) -> Option<(usize, usize)> {
        let chars: Vec<(usize, char)> = text
            .char_indices()
            .map(|(b, c)| (b, c))
            .collect();
        let start_ci = chars
            .iter()
            .position(|&(b, _)| b >= start_byte)
            .unwrap_or(chars.len());
        for ci in start_ci..=chars.len() {
            if let Some(end_ci) = self.match_branches(&self.branches, &chars, ci) {
                let s_byte = chars.get(ci).map(|&(b, _)| b).unwrap_or(text.len());
                let e_byte = chars.get(end_ci).map(|&(b, _)| b).unwrap_or(text.len());
                return Some((s_byte, e_byte));
            }
        }
        None
    }

    fn match_branches(
        &self,
        branches: &[Vec<Node>],
        chars: &[(usize, char)],
        ci: usize,
    ) -> Option<usize> {
        for seq in branches {
            if let Some(end) = self.match_seq(seq, 0, chars, ci, 0) {
                return Some(end);
            }
        }
        None
    }

    fn match_seq(
        &self,
        seq: &[Node],
        ni: usize,
        chars: &[(usize, char)],
        ci: usize,
        depth: usize,
    ) -> Option<usize> {
        if depth > 512 {
            return None;
        }
        if ni >= seq.len() {
            return Some(ci);
        }
        let node = &seq[ni];
        match node.quant {
            Quant::One => {
                let next_ci = self.match_atom(&node.atom, chars, ci, depth + 1)?;
                self.match_seq(seq, ni + 1, chars, next_ci, depth + 1)
            }
            Quant::ZeroOrOne => {
                if let Some(next_ci) = self.match_atom(&node.atom, chars, ci, depth + 1) {
                    if let Some(res) = self.match_seq(seq, ni + 1, chars, next_ci, depth + 1) {
                        return Some(res);
                    }
                }
                self.match_seq(seq, ni + 1, chars, ci, depth + 1)
            }
            Quant::ZeroOrMore | Quant::OneOrMore => {
                let mut positions = Vec::new();
                let mut cur = ci;
                if matches!(node.quant, Quant::ZeroOrMore) {
                    positions.push(cur);
                }
                while let Some(next_ci) = self.match_atom(&node.atom, chars, cur, depth + 1) {
                    if next_ci == cur {
                        break;
                    }
                    cur = next_ci;
                    positions.push(cur);
                    if positions.len() > 2048 {
                        break;
                    }
                }
                for &p in positions.iter().rev() {
                    if let Some(res) = self.match_seq(seq, ni + 1, chars, p, depth + 1) {
                        return Some(res);
                    }
                }
                None
            }
        }
    }

    fn match_atom(
        &self,
        atom: &Atom,
        chars: &[(usize, char)],
        ci: usize,
        depth: usize,
    ) -> Option<usize> {
        match atom {
            Atom::StartAnchor => {
                let at_start = ci == 0 || chars[ci - 1].1 == '\n';
                at_start.then_some(ci)
            }
            Atom::EndAnchor => {
                let at_end = ci == chars.len() || chars[ci].1 == '\n';
                at_end.then_some(ci)
            }
            Atom::Group(branches) => {
                for seq in branches {
                    if let Some(end) = self.match_seq(seq, 0, chars, ci, depth + 1) {
                        return Some(end);
                    }
                }
                None
            }
            _ => {
                let &(_, ch) = chars.get(ci)?;
                let matched = match atom {
                    Atom::Any => ch != '\n',
                    Atom::Literal(lit) => {
                        if self.case_sensitive {
                            ch == *lit
                        } else {
                            ch.eq_ignore_ascii_case(lit)
                                || ch.to_lowercase().eq(lit.to_lowercase())
                        }
                    }
                    Atom::Digit(inv) => ch.is_ascii_digit() ^ *inv,
                    Atom::Word(inv) => is_word_char(ch) ^ *inv,
                    Atom::Space(inv) => ch.is_whitespace() ^ *inv,
                    Atom::Class { negated, ranges } => {
                        let c_cmp = if self.case_sensitive {
                            ch
                        } else {
                            ch.to_ascii_lowercase()
                        };
                        let in_set = ranges.iter().any(|&(a, b)| {
                            let (lo, hi) = if self.case_sensitive {
                                (a, b)
                            } else {
                                (a.to_ascii_lowercase(), b.to_ascii_lowercase())
                            };
                            c_cmp >= lo && c_cmp <= hi
                        });
                        in_set ^ *negated
                    }
                    Atom::Group(_) | Atom::StartAnchor | Atom::EndAnchor => unreachable!(),
                };
                matched.then_some(ci + 1)
            }
        }
    }
}

fn parse_alternation(
    chars: &[char],
    pos: &mut usize,
    in_group: bool,
) -> Result<Vec<Vec<Node>>, String> {
    let mut branches = Vec::new();
    loop {
        let mut seq = Vec::new();
        while *pos < chars.len() {
            match chars[*pos] {
                '|' => break,
                ')' if in_group => break,
                ')' => return Err("unmatched ')'".into()),
                '*' | '+' | '?' => return Err("dangling quantifier".into()),
                _ => {
                    let atom = parse_atom(chars, pos)?;
                    let quant = if *pos < chars.len() {
                        match chars[*pos] {
                            '*' => {
                                *pos += 1;
                                Quant::ZeroOrMore
                            }
                            '+' => {
                                *pos += 1;
                                Quant::OneOrMore
                            }
                            '?' => {
                                *pos += 1;
                                Quant::ZeroOrOne
                            }
                            _ => Quant::One,
                        }
                    } else {
                        Quant::One
                    };
                    seq.push(Node { atom, quant });
                }
            }
        }
        branches.push(seq);
        if *pos < chars.len() && chars[*pos] == '|' {
            *pos += 1;
        } else {
            break;
        }
    }
    if in_group {
        if *pos >= chars.len() || chars[*pos] != ')' {
            return Err("unclosed '('".into());
        }
        *pos += 1;
    }
    Ok(branches)
}

fn parse_atom(chars: &[char], pos: &mut usize) -> Result<Atom, String> {
    let ch = chars[*pos];
    *pos += 1;
    match ch {
        '.' => Ok(Atom::Any),
        '^' => Ok(Atom::StartAnchor),
        '$' => Ok(Atom::EndAnchor),
        '(' => {
            let branches = parse_alternation(chars, pos, true)?;
            Ok(Atom::Group(branches))
        }
        '[' => {
            let negated = *pos < chars.len() && chars[*pos] == '^';
            if negated {
                *pos += 1;
            }
            let mut ranges = Vec::new();
            while *pos < chars.len() && chars[*pos] != ']' {
                let start = if chars[*pos] == '\\' && *pos + 1 < chars.len() {
                    *pos += 1;
                    let esc = chars[*pos];
                    *pos += 1;
                    esc
                } else {
                    let c = chars[*pos];
                    *pos += 1;
                    c
                };
                if *pos + 1 < chars.len() && chars[*pos] == '-' && chars[*pos + 1] != ']' {
                    *pos += 1;
                    let end = chars[*pos];
                    *pos += 1;
                    ranges.push((start, end));
                } else {
                    ranges.push((start, start));
                }
            }
            if *pos >= chars.len() || chars[*pos] != ']' {
                return Err("unclosed '['".into());
            }
            *pos += 1;
            Ok(Atom::Class { negated, ranges })
        }
        '\\' => {
            if *pos >= chars.len() {
                return Err("trailing '\\'".into());
            }
            let esc = chars[*pos];
            *pos += 1;
            match esc {
                'd' => Ok(Atom::Digit(false)),
                'D' => Ok(Atom::Digit(true)),
                'w' => Ok(Atom::Word(false)),
                'W' => Ok(Atom::Word(true)),
                's' => Ok(Atom::Space(false)),
                'S' => Ok(Atom::Space(true)),
                'n' => Ok(Atom::Literal('\n')),
                't' => Ok(Atom::Literal('\t')),
                other => Ok(Atom::Literal(other)),
            }
        }
        other => Ok(Atom::Literal(other)),
    }
}

// ---------- Global Search (dense-region multibuffer + virtualization) ----------

pub const GLOBAL_SEARCH_CONTEXT_LINES: usize = 2;
pub const GS_HEADER_H: f32 = 34.0;
pub const GS_LINE_H: f32 = 22.0;
pub const GS_DIVIDER_H: f32 = 13.0;
pub const GS_PDF_LINE_H: f32 = 24.0;
pub const GS_FILE_GAP_H: f32 = 8.0;

#[derive(Clone, Debug)]
pub struct GlobalSearchLine {
    pub line_idx: usize,
    pub byte_offset: usize,
    pub text: String,
    /// `(col_start_byte, col_end_byte, global_match_idx)` within `text`.
    pub matches: Vec<(usize, usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct GlobalSearchExcerpt {
    pub excerpt_idx: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub can_expand_up: bool,
    pub can_expand_down: bool,
    pub lines: Vec<GlobalSearchLine>,
}

#[derive(Clone, Debug)]
pub struct GlobalSearchPdfHit {
    pub display_page: usize,
    pub snippet: String,
    /// `(col_start_byte, col_end_byte, global_match_idx)` within `snippet`.
    pub matches: Vec<(usize, usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct GlobalSearchFile {
    pub tab_id: usize,
    pub title: String,
    pub dir: String,
    pub ext: String,
    pub is_code: bool,
    pub is_pdf: bool,
    pub match_count: usize,
    pub excerpts: Vec<GlobalSearchExcerpt>,
    pub pdf_hits: Vec<GlobalSearchPdfHit>,
}

#[derive(Clone, Debug)]
pub enum GlobalSearchRow {
    FileHeader {
        file_idx: usize,
        tab_id: usize,
        title: String,
        dir: String,
        match_count: usize,
        collapsed: bool,
    },
    TextLine {
        file_idx: usize,
        excerpt_idx: usize,
        tab_id: usize,
        line_idx: usize,
        byte_offset: usize,
        text: String,
        matches: Vec<(usize, usize, usize)>,
        is_first: bool,
        is_last: bool,
        can_expand_up: bool,
        can_expand_down: bool,
        is_code: bool,
        ext: String,
    },
    ExcerptDivider,
    PdfLine {
        file_idx: usize,
        tab_id: usize,
        display_page: usize,
        snippet: String,
        matches: Vec<(usize, usize, usize)>,
    },
    FileSpacer,
}

impl GlobalSearchRow {
    pub fn height(&self) -> f32 {
        match self {
            Self::FileHeader { .. } => GS_HEADER_H,
            Self::TextLine { .. } => GS_LINE_H,
            Self::ExcerptDivider => GS_DIVIDER_H,
            Self::PdfLine { .. } => GS_PDF_LINE_H,
            Self::FileSpacer => GS_FILE_GAP_H,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GlobalMatchLoc {
    pub row_idx: usize,
    pub tab_id: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub pdf_page: Option<usize>,
}

/// Source descriptor for an open tab fed into the global search engine.
pub enum GlobalSearchTabSource<'a> {
    Text {
        tab_id: usize,
        title: &'a str,
        path: Option<&'a str>,
        text: String,
    },
    Pdf {
        tab_id: usize,
        title: &'a str,
        path: Option<&'a str>,
        page_order: &'a [usize],
        page_texts: &'a [Vec<PdfTextSpan>],
    },
}

#[derive(Clone, Debug, Default)]
pub struct GlobalSearchState {
    pub query: String,
    pub replace: String,
    pub replace_open: bool,
    pub opts: SearchOptions,
    pub regex_error: bool,
    /// `Some(0)` = Find input focused, `Some(1)` = Replace input focused, `None` = unfocused.
    pub focused_field: Option<u8>,
    pub files: Vec<GlobalSearchFile>,
    pub collapsed_tabs: HashSet<usize>,
    /// Extra context lines requested via ↑/↓ per `(tab_id, excerpt_idx)`.
    pub excerpt_expansions: HashMap<(usize, usize), (usize, usize)>,
    pub rows: Vec<GlobalSearchRow>,
    pub row_y: Vec<f32>,
    pub total_height: f32,
    pub match_locs: Vec<GlobalMatchLoc>,
    pub current_match: usize,
    pub scroll_y: f32,
}

impl GlobalSearchState {
    pub fn new_focused() -> Self {
        Self {
            focused_field: Some(0),
            ..Default::default()
        }
    }

    pub fn is_focused(&self) -> bool {
        self.focused_field.is_some()
    }

    pub fn total_matches(&self) -> usize {
        self.match_locs.len()
    }

    pub fn all_collapsed(&self) -> bool {
        !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|f| self.collapsed_tabs.contains(&f.tab_id))
    }

    pub fn toggle_collapse_all(&mut self) {
        if self.all_collapsed() {
            self.collapsed_tabs.clear();
        } else {
            for f in &self.files {
                self.collapsed_tabs.insert(f.tab_id);
            }
        }
        self.rebuild_virtual_rows();
    }

    pub fn toggle_collapse_tab(&mut self, tab_id: usize) {
        if !self.collapsed_tabs.remove(&tab_id) {
            self.collapsed_tabs.insert(tab_id);
        }
        self.rebuild_virtual_rows();
    }

    /// Re-run search across all currently open tabs and split each matching
    /// file into merged dense excerpt regions.
    pub fn run_search(&mut self, sources: &[GlobalSearchTabSource<'_>]) {
        self.files.clear();
        self.rows.clear();
        self.row_y.clear();
        self.total_height = 0.0;
        self.match_locs.clear();
        self.regex_error = false;

        if self.query.is_empty() {
            self.current_match = 0;
            self.scroll_y = 0.0;
            return;
        }
        if self.opts.use_regex && MiniRegex::compile(&self.query, self.opts.case_sensitive).is_err()
        {
            self.regex_error = true;
            self.current_match = 0;
            return;
        }

        let mut next_match_idx: usize = 0;

        for src in sources {
            match src {
                GlobalSearchTabSource::Text {
                    tab_id,
                    title,
                    path,
                    text,
                } => {
                    let Ok(matches) = find_text_matches(text, &self.query, self.opts, None) else {
                        self.regex_error = true;
                        return;
                    };
                    if matches.is_empty() {
                        continue;
                    }
                    // Build line-start index ONLY for files that actually match.
                    let mut line_starts: Vec<usize> = vec![0];
                    for (idx, b) in text.bytes().enumerate() {
                        if b == b'\n' {
                            line_starts.push(idx + 1);
                        }
                    }
                    let total_lines = line_starts.len();

                    // Map each match to its line and collect dense intervals.
                    let mut line_matches: HashMap<usize, Vec<(usize, usize, usize)>> =
                        HashMap::new();
                    let mut intervals: Vec<(usize, usize)> = Vec::new();
                    let file_match_count = matches.len();

                    for m in &matches {
                        let line_idx = match line_starts.binary_search(&m.start) {
                            Ok(i) => i,
                            Err(i) => i.saturating_sub(1),
                        };
                        let ls = line_starts[line_idx];
                        let le = if line_idx + 1 < total_lines {
                            let raw_end = line_starts[line_idx + 1].saturating_sub(1);
                            if raw_end > ls && text.as_bytes()[raw_end - 1] == b'\r' {
                                raw_end - 1
                            } else {
                                raw_end
                            }
                        } else {
                            let raw_end = text.len();
                            if raw_end > ls && text.as_bytes()[raw_end - 1] == b'\r' {
                                raw_end - 1
                            } else {
                                raw_end
                            }
                        };
                        let col_s = m.start.saturating_sub(ls).min(le.saturating_sub(ls));
                        let col_e = m.end.saturating_sub(ls).min(le.saturating_sub(ls));
                        let gidx = next_match_idx;
                        next_match_idx += 1;
                        line_matches
                            .entry(line_idx)
                            .or_default()
                            .push((col_s, col_e.max(col_s), gidx));

                        let start = line_idx.saturating_sub(GLOBAL_SEARCH_CONTEXT_LINES);
                        let end = (line_idx + GLOBAL_SEARCH_CONTEXT_LINES)
                            .min(total_lines.saturating_sub(1));
                        intervals.push((start, end));
                    }

                    // Merge overlapping or adjacent intervals into dense regions.
                    let mut merged: Vec<(usize, usize)> = Vec::new();
                    for (s, e) in intervals {
                        if let Some(last) = merged.last_mut() {
                            if s <= last.1 + 1 {
                                last.1 = last.1.max(e);
                                continue;
                            }
                        }
                        merged.push((s, e));
                    }

                    // Apply user per-excerpt ↑/↓ expansions and re-merge if they touch.
                    let mut expanded: Vec<(usize, usize)> = Vec::with_capacity(merged.len());
                    for (ex_idx, (s, e)) in merged.into_iter().enumerate() {
                        let (up, down) = self
                            .excerpt_expansions
                            .get(&(*tab_id, ex_idx))
                            .copied()
                            .unwrap_or((0, 0));
                        let ns = s.saturating_sub(up);
                        let ne = (e + down).min(total_lines.saturating_sub(1));
                        if let Some(last) = expanded.last_mut() {
                            if ns <= last.1 + 1 {
                                last.1 = last.1.max(ne);
                                continue;
                            }
                        }
                        expanded.push((ns, ne));
                    }

                    // Materialize ONLY lines inside the merged dense excerpts.
                    let mut excerpts = Vec::with_capacity(expanded.len());
                    for (ex_idx, (s, e)) in expanded.into_iter().enumerate() {
                        let mut lines = Vec::with_capacity(e - s + 1);
                        for line_idx in s..=e {
                            let ls = line_starts[line_idx];
                            let mut le = if line_idx + 1 < total_lines {
                                line_starts[line_idx + 1].saturating_sub(1)
                            } else {
                                text.len()
                            };
                            if le > ls && text.as_bytes()[le - 1] == b'\r' {
                                le -= 1;
                            }
                            let line_text = text[ls..le].to_string();
                            let lm = line_matches.remove(&line_idx).unwrap_or_default();
                            lines.push(GlobalSearchLine {
                                line_idx,
                                byte_offset: ls,
                                text: line_text,
                                matches: lm,
                            });
                        }
                        excerpts.push(GlobalSearchExcerpt {
                            excerpt_idx: ex_idx,
                            start_line: s,
                            end_line: e,
                            can_expand_up: s > 0,
                            can_expand_down: e + 1 < total_lines,
                            lines,
                        });
                    }

                    let path_str = path.unwrap_or("");
                    let ext = std::path::Path::new(path_str)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let dir = parent_dir_display(*path);

                    self.files.push(GlobalSearchFile {
                        tab_id: *tab_id,
                        title: (*title).to_string(),
                        dir,
                        ext,
                        is_code: is_code_path(path_str),
                        is_pdf: false,
                        match_count: file_match_count,
                        excerpts,
                        pdf_hits: Vec::new(),
                    });
                }
                GlobalSearchTabSource::Pdf {
                    tab_id,
                    title,
                    path,
                    page_order,
                    page_texts,
                } => {
                    let mut pdf_hits = Vec::new();
                    let mut file_match_count = 0usize;
                    for (display_page, &src_idx) in page_order.iter().enumerate() {
                        let Some(spans) = page_texts.get(src_idx) else {
                            continue;
                        };
                        for span in spans {
                            let Ok(ms) = find_text_matches(&span.text, &self.query, self.opts, None)
                            else {
                                self.regex_error = true;
                                return;
                            };
                            if ms.is_empty() {
                                continue;
                            }
                            let mut hit_matches = Vec::with_capacity(ms.len());
                            for m in ms {
                                let gidx = next_match_idx;
                                next_match_idx += 1;
                                file_match_count += 1;
                                hit_matches.push((m.start, m.end, gidx));
                            }
                            pdf_hits.push(GlobalSearchPdfHit {
                                display_page,
                                snippet: span.text.clone(),
                                matches: hit_matches,
                            });
                        }
                    }
                    if file_match_count == 0 {
                        continue;
                    }
                    self.files.push(GlobalSearchFile {
                        tab_id: *tab_id,
                        title: (*title).to_string(),
                        dir: parent_dir_display(*path),
                        ext: "pdf".into(),
                        is_code: false,
                        is_pdf: true,
                        match_count: file_match_count,
                        excerpts: Vec::new(),
                        pdf_hits,
                    });
                }
            }
        }

        self.rebuild_virtual_rows();
        if self.current_match >= self.match_locs.len() {
            self.current_match = 0;
        }
    }

    /// Flatten `self.files` into fixed-height virtualized rows and rebuild
    /// `row_y`, `total_height`, and `match_locs`. O(visible excerpts), instant.
    pub fn rebuild_virtual_rows(&mut self) {
        self.rows.clear();
        self.row_y.clear();
        self.match_locs.clear();
        let mut y = 8.0_f32;

        // Pre-size match_locs to total matches across all files.
        let total_matches: usize = self.files.iter().map(|f| f.match_count).sum();
        self.match_locs.resize(
            total_matches,
            GlobalMatchLoc {
                row_idx: 0,
                tab_id: 0,
                byte_start: 0,
                byte_end: 0,
                pdf_page: None,
            },
        );

        let push_row = |rows: &mut Vec<GlobalSearchRow>,
                        row_y: &mut Vec<f32>,
                        y: &mut f32,
                        row: GlobalSearchRow|
         -> usize {
            let idx = rows.len();
            let h = row.height();
            row_y.push(*y);
            rows.push(row);
            *y += h;
            idx
        };

        for (file_idx, file) in self.files.iter().enumerate() {
            let collapsed = self.collapsed_tabs.contains(&file.tab_id);
            let header_row_idx = push_row(
                &mut self.rows,
                &mut self.row_y,
                &mut y,
                GlobalSearchRow::FileHeader {
                    file_idx,
                    tab_id: file.tab_id,
                    title: file.title.clone(),
                    dir: file.dir.clone(),
                    match_count: file.match_count,
                    collapsed,
                },
            );

            if collapsed {
                // Point collapsed matches to their file header so Prev/Next still works.
                for ex in &file.excerpts {
                    for line in &ex.lines {
                        for &(cs, ce, gidx) in &line.matches {
                            if let Some(slot) = self.match_locs.get_mut(gidx) {
                                *slot = GlobalMatchLoc {
                                    row_idx: header_row_idx,
                                    tab_id: file.tab_id,
                                    byte_start: line.byte_offset + cs,
                                    byte_end: line.byte_offset + ce,
                                    pdf_page: None,
                                };
                            }
                        }
                    }
                }
                for hit in &file.pdf_hits {
                    for &(_, _, gidx) in &hit.matches {
                        if let Some(slot) = self.match_locs.get_mut(gidx) {
                            *slot = GlobalMatchLoc {
                                row_idx: header_row_idx,
                                tab_id: file.tab_id,
                                byte_start: 0,
                                byte_end: 0,
                                pdf_page: Some(hit.display_page),
                            };
                        }
                    }
                }
                continue;
            }

            if file.is_pdf {
                for hit in &file.pdf_hits {
                    let row_idx = push_row(
                        &mut self.rows,
                        &mut self.row_y,
                        &mut y,
                        GlobalSearchRow::PdfLine {
                            file_idx,
                            tab_id: file.tab_id,
                            display_page: hit.display_page,
                            snippet: hit.snippet.clone(),
                            matches: hit.matches.clone(),
                        },
                    );
                    for &(_, _, gidx) in &hit.matches {
                        if let Some(slot) = self.match_locs.get_mut(gidx) {
                            *slot = GlobalMatchLoc {
                                row_idx,
                                tab_id: file.tab_id,
                                byte_start: 0,
                                byte_end: 0,
                                pdf_page: Some(hit.display_page),
                            };
                        }
                    }
                }
            } else {
                for (i, ex) in file.excerpts.iter().enumerate() {
                    if i > 0 {
                        push_row(
                            &mut self.rows,
                            &mut self.row_y,
                            &mut y,
                            GlobalSearchRow::ExcerptDivider,
                        );
                    }
                    let last_in_ex = ex.lines.len().saturating_sub(1);
                    for (li, line) in ex.lines.iter().enumerate() {
                        let row_idx = push_row(
                            &mut self.rows,
                            &mut self.row_y,
                            &mut y,
                            GlobalSearchRow::TextLine {
                                file_idx,
                                excerpt_idx: ex.excerpt_idx,
                                tab_id: file.tab_id,
                                line_idx: line.line_idx,
                                byte_offset: line.byte_offset,
                                text: line.text.clone(),
                                matches: line.matches.clone(),
                                is_first: li == 0,
                                is_last: li == last_in_ex,
                                can_expand_up: ex.can_expand_up,
                                can_expand_down: ex.can_expand_down,
                                is_code: file.is_code,
                                ext: file.ext.clone(),
                            },
                        );
                        for &(cs, ce, gidx) in &line.matches {
                            if let Some(slot) = self.match_locs.get_mut(gidx) {
                                *slot = GlobalMatchLoc {
                                    row_idx,
                                    tab_id: file.tab_id,
                                    byte_start: line.byte_offset + cs,
                                    byte_end: line.byte_offset + ce,
                                    pdf_page: None,
                                };
                            }
                        }
                    }
                }
            }

            push_row(
                &mut self.rows,
                &mut self.row_y,
                &mut y,
                GlobalSearchRow::FileSpacer,
            );
        }

        self.total_height = y + 24.0;
    }

    /// O(log N) binary-search slice of rows intersecting `[scroll_y, scroll_y + viewport_h]`.
    pub fn visible_row_range(&self, viewport_h: f32) -> std::ops::Range<usize> {
        if self.rows.is_empty() {
            return 0..0;
        }
        let top = (self.scroll_y - 60.0).max(0.0);
        let bottom = self.scroll_y + viewport_h.max(200.0) + 60.0;
        let start = self
            .row_y
            .partition_point(|&y| y < top)
            .saturating_sub(1);
        let end = self
            .row_y
            .partition_point(|&y| y <= bottom)
            .min(self.rows.len());
        start..end.max(start)
    }

    /// Scroll the virtualized viewport so `current_match` is comfortably visible.
    pub fn scroll_to_current_match(&mut self, viewport_h: f32) {
        let Some(loc) = self.match_locs.get(self.current_match) else {
            return;
        };
        let Some(&y) = self.row_y.get(loc.row_idx) else {
            return;
        };
        let vh = viewport_h.max(120.0);
        if y < self.scroll_y + 40.0 || y > self.scroll_y + vh - 60.0 {
            let max_s = (self.total_height - vh).max(0.0);
            self.scroll_y = (y - vh * 0.35).clamp(0.0, max_s);
        }
    }
}

fn parent_dir_display(path: Option<&str>) -> String {
    let Some(p) = path else {
        return String::new();
    };
    let Some(parent) = std::path::Path::new(p).parent() else {
        return String::new();
    };
    // Show the last 1–2 path components for clean, compact context like `src\shell\`.
    let comps: Vec<String> = parent
        .components()
        .rev()
        .take(2)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if comps.is_empty() {
        return String::new();
    }
    let mut ordered: Vec<String> = comps.into_iter().rev().collect();
    // Filter out bare root prefixes like `C:` or `\` if paired with a folder name.
    if ordered.len() > 1 && (ordered[0] == "\\" || ordered[0] == "/" || ordered[0].ends_with(':')) {
        ordered.remove(0);
    }
    let sep = if cfg!(windows) { "\\" } else { "/" };
    format!("{}{}", ordered.join(sep), sep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_case_whole_word_and_regex_search() {
        let text = "Hello hello HELLO helloworld 123";
        let m1 = find_text_matches(text, "hello", SearchOptions::default(), None).unwrap();
        assert_eq!(m1.len(), 4);

        let m2 = find_text_matches(
            text,
            "hello",
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
                use_regex: false,
            },
            None,
        )
        .unwrap();
        assert_eq!(m2.len(), 2);

        let m3 = find_text_matches(
            text,
            "hello",
            SearchOptions {
                case_sensitive: false,
                whole_word: true,
                use_regex: false,
            },
            None,
        )
        .unwrap();
        assert_eq!(m3.len(), 3);

        let m4 = find_text_matches(
            text,
            r"\d+",
            SearchOptions {
                case_sensitive: false,
                whole_word: false,
                use_regex: true,
            },
            None,
        )
        .unwrap();
        assert_eq!(m4, vec![TextMatch { start: 29, end: 32 }]);
    }

    #[test]
    fn global_search_merges_dense_regions_and_virtualizes_rows() {
        let mut lines = Vec::new();
        for i in 1..=100 {
            if i == 10 || i == 13 || i == 80 {
                lines.push(format!("line {i} redo action"));
            } else {
                lines.push(format!("line {i} normal text"));
            }
        }
        let doc = lines.join("\n");
        let mut gs = GlobalSearchState::new_focused();
        gs.query = "redo".into();
        let sources = [GlobalSearchTabSource::Text {
            tab_id: 7,
            title: "app.rs",
            path: Some("C:\\code\\src\\app.rs"),
            text: doc,
        }];
        gs.run_search(&sources);

        assert_eq!(gs.files.len(), 1);
        assert_eq!(gs.total_matches(), 3);
        // Lines 10 and 13 (context 8..=12 and 11..=15) must merge into 1 dense excerpt,
        // while line 80 (78..=82) stays a separate second excerpt.
        assert_eq!(gs.files[0].excerpts.len(), 2);
        assert_eq!(gs.files[0].excerpts[0].start_line, 7); // 0-based line 8
        assert_eq!(gs.files[0].excerpts[0].end_line, 14); // 0-based line 15
        assert_eq!(gs.files[0].excerpts[1].start_line, 77);
        assert_eq!(gs.files[0].excerpts[1].end_line, 81);

        // Virtualized range returns only rows intersecting the viewport.
        let vis = gs.visible_row_range(120.0);
        assert!(!vis.is_empty());
        assert!(vis.end <= gs.rows.len());
    }
}
