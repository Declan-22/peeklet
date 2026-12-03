//! Text buffer: a rope-backed text store with a character-index cursor,
//! selection, snapshot undo/redo, and a UI-agnostic word-wrap engine
//! (visual rows measured through a caller-provided width closure).
//!
//! The buffer is deliberately format-agnostic — it holds raw file bytes
//! as text. Rendering decisions (monospace, syntax colors, per-file-type
//! viewers) belong to the shell, not here.
//!
//! Undo stores whole-text snapshots (fine for small files; incremental
//! history comes later).

use ropey::Rope;

const UNDO_CAP: usize = 200;

/// Wrap visible text into byte ranges fitting `measure`, resolving each
/// candidate range's width through `width_of` (styling-aware: the caller
/// measures subranges in their own styles). Prefers breaking before spaces.
pub fn wrap_visible(
    visible: &str,
    measure: f32,
    width_of: &mut dyn FnMut(usize, usize) -> f32,
) -> Vec<(usize, usize)> {    if visible.is_empty() {
        return vec![(0, 0)];
    }
    if width_of(0, visible.len()) <= measure {
        return vec![(0, visible.len())];
    }
    // Words as (start, end) visible byte ranges (non-space runs).
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut wstart: Option<usize> = None;
    for (b, c) in visible.char_indices() {
        if c == ' ' || c == '\t' {
            if let Some(s) = wstart.take() {
                words.push((s, b));
            }
        } else if wstart.is_none() {
            wstart = Some(b);
        }
    }
    if let Some(s) = wstart {
        words.push((s, visible.len()));
    }
    if words.is_empty() {
        words.push((0, visible.len()));
    }
    let mut rows = Vec::new();
    let mut wi = 0;
    let mut row_start = 0;
    let mut row_has_word = false;
    while wi < words.len() {
        let (ws, we) = words[wi];
        // Width if the row ran to the word end (from row start).
        if width_of(row_start, we) <= measure {
            wi += 1;
            row_has_word = true;
            if wi == words.len() {
                rows.push((row_start, visible.len()));
            }
            continue;
        }
        if !row_has_word {
            // Single word overflows: force a mid-word break.
            let mut lo = row_start;
            let mut hi = we;
            while lo < hi {
                let mut mid = (lo + hi + 1) / 2;
                while mid > lo && !visible.is_char_boundary(mid) {
                    mid -= 1;
                }
                if mid <= lo {
                    break;
                }
                if width_of(row_start, mid) <= measure {
                    lo = mid;
                } else {
                    hi = mid.saturating_sub(1);
                }
            }
            if lo <= row_start {
                // Even one char overflows: force a single char of progress.
                lo = visible[row_start..]
                    .char_indices()
                    .nth(1)
                    .map(|(b, _)| row_start + b)
                    .unwrap_or(visible.len());
            }
            rows.push((row_start, lo));
            row_start = lo;
            // Same word continues on the next row.
            continue;
        }
        // Break before this word, skipping one space.
        let break_end = if ws > row_start && visible.as_bytes().get(ws - 1) == Some(&b' ') {
            ws - 1
        } else {
            ws
        };
        rows.push((row_start, break_end.max(row_start)));
        row_start = ws;
        row_has_word = false;
    }
    rows
}

/// Row mapping used by cursor navigation: the raw byte range a wrapped
/// row occupies inside its buffer line.
#[derive(Clone, Debug)]
pub struct VisualRow {
    pub buffer_line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

pub fn wrap_line(
    buffer_line: usize,
    text: &str,
    measure: f32,
    width_of: &mut dyn FnMut(&str) -> f32,
) -> Vec<VisualRow> {
    wrap_visible(text, measure, &mut |a, b| width_of(&text[a..b]))
        .into_iter()
        .map(|(start_byte, end_byte)| VisualRow { buffer_line, start_byte, end_byte })
        .collect()
}

pub fn byte_for_x(text: &str, x: f32, width_of: &mut dyn FnMut(&str) -> f32) -> usize {
    if x <= 0.0 {
        return 0;
    }
    let mut best = 0;
    let mut best_distance = x;
    for (b, _) in text.char_indices().skip(1) {
        let distance = (width_of(&text[..b]) - x).abs();
        if distance < best_distance {
            best = b;
            best_distance = distance;
        }
    }
    let end_distance = (width_of(text) - x).abs();
    if end_distance < best_distance {
        text.len()
    } else {
        best
    }
}

pub struct EditorState {
    text: Rope,
    /// Primary cursor as a character index into the whole buffer (selection head).
    cursor: usize,
    /// Primary selection anchor (char index), if any. Head is always `cursor`.
    sel_anchor: Option<usize>,
    /// Secondary `(anchor, head)` cursors for multi-cursor / multi-selection editing.
    extra_selections: Vec<(Option<usize>, usize)>,
    undo: Vec<Rope>,
    redo: Vec<Rope>,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            text: Rope::new(),
            cursor: 0,
            sel_anchor: None,
            extra_selections: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn len_chars(&self) -> usize {
        self.text.len_chars()
    }

    pub fn len_lines(&self) -> usize {
        self.text.len_lines()
    }

    /// Raw cursor index (used by tests and future mouse handling).
    #[allow(dead_code)]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Fast, zero-allocation `(len_bytes, hash)` fingerprint of the current
    /// buffer contents, used to compare against the last saved state on disk.
    pub fn content_fingerprint(&self) -> (usize, u64) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let mut h = DefaultHasher::new();
        for chunk in self.text.chunks() {
            h.write(chunk.as_bytes());
        }
        (self.text.len_bytes(), h.finish())
    }

    // ----- selection -----
    /// Normalized (min, max) selected char range, if any.
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let len = self.len_chars();
        let anchor = self.sel_anchor?.min(len);
        let cursor = self.cursor.min(len);
        if anchor == cursor {
            return None;
        }
        Some((anchor.min(cursor), anchor.max(cursor)))
    }

    /// Drop any selection (used by future mouse handling).
    #[allow(dead_code)]
    pub fn collapse(&mut self) {
        self.sel_anchor = None;
        self.extra_selections.clear();
    }

    pub fn has_multi_cursors(&self) -> bool {
        !self.extra_selections.is_empty()
    }

    pub fn clear_extra_cursors(&mut self) {
        self.extra_selections.clear();
    }

    /// All active non-empty `(start, end)` char selection ranges, sorted ascending.
    pub fn all_selection_ranges(&self) -> Vec<(usize, usize)> {
        let len = self.len_chars();
        let mut out = Vec::with_capacity(1 + self.extra_selections.len());
        if let Some(r) = self.selection_range() {
            out.push(r);
        }
        for &(anc, cur) in &self.extra_selections {
            if let Some(a) = anc {
                let a = a.min(len);
                let c = cur.min(len);
                if a != c {
                    out.push((a.min(c), a.max(c)));
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// All active cursor head char indices (primary + secondary), sorted ascending.
    pub fn all_cursor_positions(&self) -> Vec<usize> {
        let len = self.len_chars();
        let mut out = Vec::with_capacity(1 + self.extra_selections.len());
        out.push(self.cursor.min(len));
        for &(_, cur) in &self.extra_selections {
            out.push(cur.min(len));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Replace all cursors with a list of `(start, end)` char selection ranges
    /// (e.g. "Select All Matches").
    pub fn set_multi_selections(&mut self, ranges: Vec<(usize, usize)>) {
        let max = self.len_chars();
        let mut clean: Vec<(usize, usize)> = ranges
            .into_iter()
            .map(|(a, b)| (a.min(max), b.min(max)))
            .collect();
        clean.sort_unstable();
        clean.dedup();
        if clean.is_empty() {
            return;
        }
        let (s0, e0) = clean[0];
        self.sel_anchor = if s0 == e0 { None } else { Some(s0) };
        self.cursor = e0;
        self.extra_selections = clean[1..]
            .iter()
            .map(|&(s, e)| (if s == e { None } else { Some(s) }, e))
            .collect();
    }

    /// Add (or toggle off) a secondary cursor at `(line, byte)` (used by Ctrl+Click / Alt+Click).
    pub fn add_cursor_line_byte(&mut self, line: usize, byte: usize) {
        let pos = self.line_byte_to_char(line, byte);
        // If clicking right on an existing extra cursor, remove it.
        if let Some(idx) = self.extra_selections.iter().position(|&(_, c)| c == pos) {
            self.extra_selections.remove(idx);
            return;
        }
        if pos == self.cursor && !self.extra_selections.is_empty() {
            let (a, c) = self.extra_selections.remove(0);
            self.sel_anchor = a;
            self.cursor = c;
            return;
        }
        if pos != self.cursor {
            self.extra_selections.push((None, pos));
        }
    }

    /// Extend the most recently added cursor (during Ctrl+Click drag).
    pub fn extend_last_cursor_line_byte(&mut self, line: usize, byte: usize) {
        let pos = self.line_byte_to_char(line, byte);
        if let Some((anc, cur)) = self.extra_selections.last_mut() {
            if anc.is_none() {
                *anc = Some(*cur);
            }
            *cur = pos;
        } else {
            self.prepare_extend();
            self.cursor = pos;
        }
    }

    /// Add a cursor on the line directly above (`dir < 0`) or below (`dir > 0`)
    /// the topmost/bottommost active cursor, preserving column (`Ctrl+Shift+Up/Down`).
    pub fn add_cursor_vertical(&mut self, dir: i32) -> bool {
        let total = self.len_lines();
        if total == 0 {
            return false;
        }
        // Pick the extreme cursor in the requested direction so repeated presses stack cleanly.
        let all = self.all_cursor_positions();
        let seed_char = if dir < 0 { *all.first().unwrap() } else { *all.last().unwrap() };
        let seed_line = self.text.char_to_line(seed_char);
        let seed_col = seed_char - self.text.line_to_char(seed_line);
        let target_line = if dir < 0 {
            if seed_line == 0 {
                return false;
            }
            seed_line - 1
        } else {
            if seed_line + 1 >= total {
                return false;
            }
            seed_line + 1
        };
        let target_len = Self::line_chars(&self.text, target_line);
        let target_char = self.text.line_to_char(target_line) + seed_col.min(target_len);
        if target_char == self.cursor || self.extra_selections.iter().any(|&(_, c)| c == target_char)
        {
            return false;
        }
        self.extra_selections.push((None, target_char));
        true
    }

    /// `Ctrl+D`: if the primary cursor has no selection, select the word under it;
    /// otherwise find the next unselected occurrence of the primary selection and
    /// add it to multi-selections.
    pub fn select_next_occurrence(&mut self) -> bool {
        let Some((p0, p1)) = self.selection_range() else {
            self.select_word_at_cursor();
            return self.selection_range().is_some();
        };
        let needle: String = self.text.slice(p0..p1).chars().collect();
        if needle.is_empty() {
            return false;
        }
        let haystack = self.text.to_string();
        let existing = self.all_selection_ranges();
        let search_after_char = existing.last().map(|&(_, e)| e).unwrap_or(p1);
        let start_byte = self.char_to_byte(search_after_char);

        let find_from = |from_byte: usize| -> Option<(usize, usize)> {
            let mut offset = from_byte;
            while offset <= haystack.len() {
                let rel = haystack[offset..].find(&needle)?;
                let b0 = offset + rel;
                let b1 = b0 + needle.len();
                let c0 = self.byte_to_char(b0);
                let c1 = self.byte_to_char(b1);
                if !existing.iter().any(|&(a, b)| a == c0 && b == c1) {
                    return Some((c0, c1));
                }
                offset = b1.max(offset + 1);
            }
            None
        };

        let found = find_from(start_byte).or_else(|| find_from(0));
        if let Some((c0, c1)) = found {
            self.extra_selections.push((Some(c0), c1));
            true
        } else {
            false
        }
    }

    fn line_byte_to_char(&self, line: usize, byte: usize) -> usize {
        let line = line.min(self.len_lines().saturating_sub(1));
        let text = Self::line_string(&self.text, line);
        let byte = byte.min(text.len());
        let mut col = 0;
        for (b, _) in text.char_indices() {
            if b >= byte {
                break;
            }
            col += 1;
        }
        if byte == text.len() {
            col = text.chars().count();
        }
        self.text.line_to_char(line) + col
    }

    /// Normalize & merge any colliding/overlapping cursors after movement.
    fn normalize_cursors(&mut self) {
        if self.extra_selections.is_empty() {
            return;
        }
        let len = self.len_chars();
        let mut all = Vec::with_capacity(1 + self.extra_selections.len());
        all.push((self.sel_anchor.map(|a| a.min(len)), self.cursor.min(len)));
        for &(a, c) in &self.extra_selections {
            all.push((a.map(|x| x.min(len)), c.min(len)));
        }
        all.sort_by_key(|&(a, c)| (a.map_or(c, |x| x.min(c)), c));
        let mut merged: Vec<(Option<usize>, usize)> = Vec::with_capacity(all.len());
        for (a, c) in all {
            let clean_a = a.filter(|&x| x != c);
            if let Some(&(prev_a, prev_c)) = merged.last() {
                let p_lo = prev_a.map_or(prev_c, |x| x.min(prev_c));
                let p_hi = prev_a.map_or(prev_c, |x| x.max(prev_c));
                let c_lo = clean_a.map_or(c, |x| x.min(c));
                let c_hi = clean_a.map_or(c, |x| x.max(c));
                if c_lo < p_hi || (c_lo == p_lo && c_hi == p_hi) {
                    let lo = p_lo.min(c_lo);
                    let hi = p_hi.max(c_hi);
                    *merged.last_mut().unwrap() = (if lo == hi { None } else { Some(lo) }, hi);
                    continue;
                }
            }
            merged.push((clean_a, c));
        }
        let (a0, c0) = merged.remove(0);
        self.sel_anchor = a0;
        self.cursor = c0;
        self.extra_selections = merged;
    }

    pub fn select_all(&mut self) {
        self.extra_selections.clear();
        self.sel_anchor = Some(0);
        self.cursor = self.len_chars();
    }

    pub fn select_char_range(&mut self, start: usize, end: usize) {
        self.extra_selections.clear();
        let max = self.len_chars();
        let s = start.min(max);
        let e = end.min(max);
        self.sel_anchor = if s == e { None } else { Some(s) };
        self.cursor = e;
    }

    pub fn byte_to_char(&self, byte_idx: usize) -> usize {
        self.text.byte_to_char(byte_idx.min(self.text.len_bytes()))
    }

    pub fn char_to_byte(&self, char_idx: usize) -> usize {
        self.text.char_to_byte(char_idx.min(self.text.len_chars()))
    }

    /// Select the word (or contiguous whitespace/punctuation run) under the
    /// current cursor position, used for double-clicking.
    pub fn select_word_at_cursor(&mut self) {
        let (line, col) = self.cursor_line_col();
        let line_start = self.text.line_to_char(line);
        let text = Self::line_string(&self.text, line);
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            self.sel_anchor = None;
            return;
        }
        let idx = col.min(chars.len().saturating_sub(1));
        let kind = |c: char| -> u8 {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let target = kind(chars[idx]);
        let mut start = idx;
        while start > 0 && kind(chars[start - 1]) == target {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < chars.len() && kind(chars[end]) == target {
            end += 1;
        }
        self.sel_anchor = Some(line_start + start);
        self.cursor = line_start + end;
    }

    /// Select the entire buffer line under the cursor (used for triple-click).
    pub fn select_line_at_cursor(&mut self) {
        let (line, _) = self.cursor_line_col();
        let line_start = self.text.line_to_char(line);
        let len = Self::line_chars(&self.text, line);
        self.sel_anchor = Some(line_start);
        self.cursor = line_start + len;
    }

    pub fn prepare_extend(&mut self) {
        if self.sel_anchor.is_none() {
            self.sel_anchor = Some(self.cursor);
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        if self.extra_selections.is_empty() {
            let (a, b) = self.selection_range()?;
            return Some(self.text.slice(a..b).chars().collect());
        }
        let ranges = self.all_selection_ranges();
        if ranges.is_empty() {
            return None;
        }
        let parts: Vec<String> = ranges
            .into_iter()
            .map(|(a, b)| self.text.slice(a..b).chars().collect())
            .collect();
        Some(parts.join("\n"))
    }

    /// Remove the selected range without committing (callers commit first).
    fn remove_range(&mut self, a: usize, b: usize) {
        let len = self.len_chars();
        let a = a.min(len);
        let b = b.min(len);
        if a < b {
            self.text.remove(a..b);
        }
        self.cursor = a;
        self.sel_anchor = None;
    }

    pub fn delete_selection(&mut self) {
        if self.extra_selections.is_empty() {
            if let Some((a, b)) = self.selection_range() {
                self.commit();
                self.remove_range(a, b);
            }
            return;
        }
        let ranges = self.all_selection_ranges();
        if ranges.is_empty() {
            return;
        }
        self.commit();
        self.apply_multi_edit(|_, lo, hi| (lo, hi, ""));
    }

    /// Apply a simultaneous edit across primary + all secondary cursors in one
    /// undo step. `op(idx, lo, hi)` returns `(del_start, del_end, replacement)`
    /// in pre-edit char coordinates; edits are applied back-to-front and all
    /// resulting cursors are updated accurately.
    fn apply_multi_edit<'a, F>(&mut self, mut op: F)
    where
        F: FnMut(usize, usize, usize) -> (usize, usize, &'a str),
    {
        self.normalize_cursors();
        let len = self.len_chars();
        let mut all: Vec<(usize, usize)> = Vec::with_capacity(1 + self.extra_selections.len());
        let p_lo = self.sel_anchor.map_or(self.cursor, |a| a.min(self.cursor)).min(len);
        let p_hi = self.sel_anchor.map_or(self.cursor, |a| a.max(self.cursor)).min(len);
        all.push((p_lo, p_hi));
        for &(a, c) in &self.extra_selections {
            let lo = a.map_or(c, |x| x.min(c)).min(len);
            let hi = a.map_or(c, |x| x.max(c)).min(len);
            all.push((lo, hi));
        }

        // Compute concrete edits in ascending order, then apply descending.
        let mut edits: Vec<(usize, usize, String)> = Vec::with_capacity(all.len());
        for (i, &(lo, hi)) in all.iter().enumerate() {
            let (ds, de, rep) = op(i, lo, hi);
            edits.push((ds.min(len), de.min(len), rep.to_string()));
        }

        // Apply back-to-front so earlier indices stay valid.
        for (ds, de, rep) in edits.iter().rev() {
            if ds < de {
                self.text.remove(*ds..*de);
            }
            if !rep.is_empty() {
                self.text.insert(*ds, rep);
            }
        }

        // Compute new cursor positions left-to-right accounting for cumulative delta.
        let mut delta: isize = 0;
        let mut new_cursors: Vec<usize> = Vec::with_capacity(edits.len());
        for (ds, de, rep) in &edits {
            let rep_chars = rep.chars().count();
            let pos = (*ds as isize + delta + rep_chars as isize).max(0) as usize;
            new_cursors.push(pos.min(self.len_chars()));
            delta += rep_chars as isize - (*de - *ds) as isize;
        }

        self.sel_anchor = None;
        self.cursor = new_cursors[0];
        self.extra_selections = new_cursors[1..].iter().map(|&c| (None, c)).collect();
        self.normalize_cursors();
    }

    // ----- editing -----

    fn commit(&mut self) {
        // Rope::clone is O(1) via structural sharing.
        self.undo.push(self.text.clone());
        if self.undo.len() > UNDO_CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if !self.extra_selections.is_empty() {
            self.commit();
            self.apply_multi_edit(|_, lo, hi| (lo, hi, s));
            return;
        }
        self.commit();
        if let Some((a, b)) = self.selection_range() {
            self.remove_range(a, b);
        } else {
            self.sel_anchor = None;
        }
        self.cursor = self.cursor.min(self.len_chars());
        self.text.insert(self.cursor, s);
        self.cursor += s.chars().count();
    }

    /// Atomically replace char range `start..end` with `replacement` in one
    /// undo step, placing the cursor at `new_cursor` (and optional selection
    /// anchor at `new_anchor`).
    pub fn replace_char_range(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
        new_cursor: usize,
        new_anchor: Option<usize>,
    ) {
        let len = self.len_chars();
        let start = start.min(len);
        let end = end.min(len).max(start);
        self.commit();
        if start < end {
            self.text.remove(start..end);
        }
        if !replacement.is_empty() {
            self.text.insert(start, replacement);
        }
        let new_len = self.len_chars();
        self.cursor = new_cursor.min(new_len);
        self.sel_anchor = new_anchor.map(|a| a.min(new_len));
    }

    /// Return the buffer line index containing a given char index.
    pub fn char_to_line(&self, char_idx: usize) -> usize {
        self.text.char_to_line(char_idx.min(self.len_chars()))
    }

    pub fn backspace(&mut self) {
        if !self.extra_selections.is_empty() {
            self.commit();
            self.apply_multi_edit(|_, lo, hi| {
                if lo < hi {
                    (lo, hi, "")
                } else if lo > 0 {
                    (lo - 1, lo, "")
                } else {
                    (lo, lo, "")
                }
            });
            return;
        }
        if let Some((a, b)) = self.selection_range() {
            self.commit();
            self.remove_range(a, b);
            return;
        }
        self.sel_anchor = None;
        self.cursor = self.cursor.min(self.len_chars());
        if self.cursor == 0 {
            return;
        }
        self.commit();
        self.cursor -= 1;
        self.text.remove(self.cursor..self.cursor + 1);
    }

    pub fn delete_forward(&mut self) {
        if !self.extra_selections.is_empty() {
            let len = self.len_chars();
            self.commit();
            self.apply_multi_edit(|_, lo, hi| {
                if lo < hi {
                    (lo, hi, "")
                } else if hi < len {
                    (hi, hi + 1, "")
                } else {
                    (hi, hi, "")
                }
            });
            return;
        }
        if let Some((a, b)) = self.selection_range() {
            self.commit();
            self.remove_range(a, b);
            return;
        }
        self.sel_anchor = None;
        self.cursor = self.cursor.min(self.len_chars());
        if self.cursor >= self.len_chars() {
            return;
        }
        self.commit();
        self.text.remove(self.cursor..self.cursor + 1);
    }

    // ----- movement (extend = hold selection) -----

    fn move_one_left(anc: &mut Option<usize>, cur: &mut usize, extend: bool) {
        if !extend {
            if let Some(a) = *anc {
                if a != *cur {
                    *cur = a.min(*cur);
                    *anc = None;
                    return;
                }
            }
            *anc = None;
        } else if anc.is_none() {
            *anc = Some(*cur);
        }
        if *cur > 0 {
            *cur -= 1;
        }
    }

    fn move_one_right(anc: &mut Option<usize>, cur: &mut usize, len: usize, extend: bool) {
        if !extend {
            if let Some(a) = *anc {
                if a != *cur {
                    *cur = a.max(*cur);
                    *anc = None;
                    return;
                }
            }
            *anc = None;
        } else if anc.is_none() {
            *anc = Some(*cur);
        }
        if *cur < len {
            *cur += 1;
        }
    }

    pub fn move_left(&mut self, extend: bool) {
        Self::move_one_left(&mut self.sel_anchor, &mut self.cursor, extend);
        for (anc, cur) in &mut self.extra_selections {
            Self::move_one_left(anc, cur, extend);
        }
        self.normalize_cursors();
    }

    pub fn move_right(&mut self, extend: bool) {
        let len = self.len_chars();
        Self::move_one_right(&mut self.sel_anchor, &mut self.cursor, len, extend);
        for (anc, cur) in &mut self.extra_selections {
            Self::move_one_right(anc, cur, len, extend);
        }
        self.normalize_cursors();
    }

    fn word_left_pos(text: &Rope, pos: usize) -> usize {
        let mut p = pos.min(text.len_chars());
        if p == 0 {
            return 0;
        }
        let kind = |c: char| -> u8 {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        // Skip whitespace/newlines immediately to the left.
        while p > 0 && kind(text.char(p - 1)) == 1 {
            p -= 1;
            if p > 0 && text.char(p) == '\n' {
                return p;
            }
        }
        if p == 0 {
            return 0;
        }
        let target = kind(text.char(p - 1));
        while p > 0 && kind(text.char(p - 1)) == target {
            p -= 1;
        }
        p
    }

    fn word_right_pos(text: &Rope, pos: usize) -> usize {
        let len = text.len_chars();
        let mut p = pos.min(len);
        if p >= len {
            return len;
        }
        let kind = |c: char| -> u8 {
            if c.is_alphanumeric() || c == '_' {
                0
            } else if c.is_whitespace() {
                1
            } else {
                2
            }
        };
        let target = kind(text.char(p));
        while p < len && kind(text.char(p)) == target {
            p += 1;
        }
        if target != 1 {
            while p < len && text.char(p) != '\n' && kind(text.char(p)) == 1 {
                p += 1;
            }
        }
        p
    }

    /// Word-jump left (`Ctrl+Left` / `Ctrl+Shift+Left`) across all active cursors.
    pub fn move_word_left(&mut self, extend: bool) {
        let step = |anc: &mut Option<usize>, cur: &mut usize, text: &Rope| {
            if !extend {
                *anc = None;
            } else if anc.is_none() {
                *anc = Some(*cur);
            }
            *cur = Self::word_left_pos(text, *cur);
        };
        step(&mut self.sel_anchor, &mut self.cursor, &self.text);
        for (anc, cur) in &mut self.extra_selections {
            step(anc, cur, &self.text);
        }
        self.normalize_cursors();
    }

    /// Word-jump right (`Ctrl+Right` / `Ctrl+Shift+Right`) across all active cursors.
    pub fn move_word_right(&mut self, extend: bool) {
        let step = |anc: &mut Option<usize>, cur: &mut usize, text: &Rope| {
            if !extend {
                *anc = None;
            } else if anc.is_none() {
                *anc = Some(*cur);
            }
            *cur = Self::word_right_pos(text, *cur);
        };
        step(&mut self.sel_anchor, &mut self.cursor, &self.text);
        for (anc, cur) in &mut self.extra_selections {
            step(anc, cur, &self.text);
        }
        self.normalize_cursors();
    }

    pub fn line_home(&mut self, extend: bool) {
        let step = |anc: &mut Option<usize>, cur: &mut usize, text: &Rope| {
            if !extend {
                *anc = None;
            } else if anc.is_none() {
                *anc = Some(*cur);
            }
            let line = text.char_to_line((*cur).min(text.len_chars()));
            *cur = text.line_to_char(line);
        };
        step(&mut self.sel_anchor, &mut self.cursor, &self.text);
        for (anc, cur) in &mut self.extra_selections {
            step(anc, cur, &self.text);
        }
        self.normalize_cursors();
    }

    pub fn line_end(&mut self, extend: bool) {
        let step = |anc: &mut Option<usize>, cur: &mut usize, text: &Rope| {
            if !extend {
                *anc = None;
            } else if anc.is_none() {
                *anc = Some(*cur);
            }
            let line = text.char_to_line((*cur).min(text.len_chars()));
            *cur = text.line_to_char(line) + Self::line_chars(text, line);
        };
        step(&mut self.sel_anchor, &mut self.cursor, &self.text);
        for (anc, cur) in &mut self.extra_selections {
            step(anc, cur, &self.text);
        }
        self.normalize_cursors();
    }

    /// Place the cursor from a (buffer line, byte offset) pair, e.g. from
    /// visual-row hit testing or vertical movement.
    pub fn set_cursor_line_byte(&mut self, line: usize, byte: usize, extend: bool) {
        if !extend {
            self.sel_anchor = None;
        } else {
            self.prepare_extend();
        }
        let line = line.min(self.len_lines().saturating_sub(1));
        let text = Self::line_string(&self.text, line);
        let byte = byte.min(text.len());
        let mut col = 0;
        for (b, _) in text.char_indices() {
            if b >= byte {
                break;
            }
            col += 1;
        }
        // A byte offset past the last char boundary still counts that char.
        if byte == text.len() {
            col = text.chars().count();
        }
        self.cursor = self.text.line_to_char(line) + col;
    }

    // ----- undo / redo -----

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn restore(&mut self, snapshot: Rope) {
        self.text = snapshot;
        self.cursor = self.cursor.min(self.len_chars());
        self.sel_anchor = None;
        self.extra_selections.clear();
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(self.text.clone());
            self.restore(prev);
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(self.text.clone());
            self.restore(next);
        }
    }

    // ----- queries for rendering -----

    /// Number of characters on a buffer line, excluding line endings.
    fn line_chars(text: &Rope, line: usize) -> usize {
        let slice = text.line(line);
        let mut len = slice.len_chars();
        while len > 0 && matches!(slice.char(len - 1), '\n' | '\r') {
            len -= 1;
        }
        len
    }

    fn line_string(text: &Rope, line: usize) -> String {
        let slice = text.line(line);
        let mut s = String::with_capacity(slice.len_bytes());
        for chunk in slice.chunks() {
            s.push_str(chunk);
        }
        while s.ends_with('\n') || s.ends_with('\r') {
            s.pop();
        }
        s
    }

    /// Plain text of a buffer line, without line endings.
    pub fn line_text(&self, line: usize) -> String {
        Self::line_string(&self.text, line)
    }

    /// Char index where a buffer line starts.
    pub fn line_start_char(&self, line: usize) -> usize {
        self.text.line_to_char(line)
    }

    /// Character count of a buffer line, excluding line endings.
    pub fn line_char_len(&self, line: usize) -> usize {
        Self::line_chars(&self.text, line)
    }

    /// (line, char-column) of the cursor.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        let line = self.text.char_to_line(self.cursor);
        (line, self.cursor - self.text.line_to_char(line))
    }

    /// (line, byte offset within the line-ending-free line) of the cursor.
    pub fn cursor_line_byte(&self) -> (usize, usize) {
        let (line, col) = self.cursor_line_col();
        let text = self.line_text(line);
        (line, Self::col_to_bytes(&text, col))
    }

    /// UTF-8 byte offset of a char column within a (line-ending-free) line.
    pub fn col_to_bytes(line_text: &str, col: usize) -> usize {
        line_text
            .char_indices()
            .nth(col)
            .map(|(b, _)| b)
            .unwrap_or(line_text.len())
    }

    /// Whitespace-separated token count. Kept for the file-info dock.
    #[allow(dead_code)]
    pub fn word_count(&self) -> usize {
        self.text.to_string().split_whitespace().count()
    }

    /// Replace the whole buffer (file open). Clears history/selection.
    pub fn set_text(&mut self, content: &str) {
        let mut rope = Rope::new();
        rope.insert(0, content);
        self.text = rope;
        self.cursor = 0;
        self.sel_anchor = None;
        self.extra_selections.clear();
        self.undo.clear();
        self.redo.clear();
    }

    /// Whole buffer as a string (file save).
    pub fn text_string(&self) -> String {
        self.text.to_string()
    }
}

/// Fast `(len_bytes, hash)` fingerprint matching `EditorState::content_fingerprint`.
pub fn fingerprint_str(s: &str) -> (usize, u64) {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;
    let mut h = DefaultHasher::new();
    h.write(s.as_bytes());
    (s.len(), h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_moves_cursor_and_counts_words() {
        let mut ed = EditorState::new();
        ed.insert_str("Hello world");
        assert_eq!(ed.cursor(), 11);
        assert_eq!(ed.word_count(), 2);
        assert_eq!(ed.line_text(0), "Hello world");
    }

    #[test]
    fn arrows_cross_line_boundaries() {
        let mut ed = EditorState::new();
        ed.insert_str("ab\ncd");
        assert_eq!(ed.cursor(), 5);
        ed.move_left(false);
        ed.move_left(false);
        assert_eq!(ed.cursor(), 3);
        let (line, col) = ed.cursor_line_col();
        assert_eq!((line, col), (1, 0));
        ed.move_left(false);
        assert_eq!(ed.cursor_line_col(), (0, 2));
    }

    #[test]
    fn selection_extends_and_collapses() {
        let mut ed = EditorState::new();
        ed.insert_str("hello");
        ed.move_left(true);
        ed.move_left(true);
        assert_eq!(ed.selection_range(), Some((3, 5)));
        assert_eq!(ed.selected_text().as_deref(), Some("lo"));
        ed.move_left(false);
        assert_eq!(ed.selection_range(), None);
        assert_eq!(ed.cursor(), 3);
    }

    #[test]
    fn backspace_after_empty_selection_anchor_never_panics() {
        let mut ed = EditorState::new();
        ed.set_text("abc");
        // Empty anchor at end of buffer (previously caused out-of-bounds panic on 2nd backspace).
        ed.select_char_range(3, 3);
        ed.backspace();
        ed.backspace();
        assert_eq!(ed.text_string(), "a");
        assert_eq!(ed.cursor(), 1);
    }

    #[test]
    fn multi_selection_edits_all_matches_in_one_undo_step() {
        let mut ed = EditorState::new();
        ed.set_text("foo bar foo baz foo");
        // Select all three "foo" occurrences (0..3, 8..11, 16..19).
        ed.set_multi_selections(vec![(0, 3), (8, 11), (16, 19)]);
        assert_eq!(ed.all_selection_ranges(), vec![(0, 3), (8, 11), (16, 19)]);
        assert_eq!(ed.selected_text().as_deref(), Some("foo\nfoo\nfoo"));

        // Typing replaces all three simultaneously in one undo step.
        ed.insert_str("qux");
        assert_eq!(ed.text_string(), "qux bar qux baz qux");
        assert_eq!(ed.all_cursor_positions(), vec![3, 11, 19]);

        // Backspace deletes one char from every cursor.
        ed.backspace();
        assert_eq!(ed.text_string(), "qu bar qu baz qu");

        // Undo reverts the backspace atomically.
        ed.undo();
        assert_eq!(ed.text_string(), "qux bar qux baz qux");
        ed.undo();
        assert_eq!(ed.text_string(), "foo bar foo baz foo");
    }

    #[test]
    fn ctrl_d_and_vertical_multi_cursors_work() {
        let mut ed = EditorState::new();
        ed.set_text("cat\ncat\ncat");
        assert!(ed.select_next_occurrence());
        assert_eq!(ed.all_selection_ranges(), vec![(0, 3)]);
        assert!(ed.select_next_occurrence());
        assert_eq!(ed.all_selection_ranges(), vec![(0, 3), (4, 7)]);
        assert!(ed.select_next_occurrence());
        assert_eq!(ed.all_selection_ranges(), vec![(0, 3), (4, 7), (8, 11)]);
        ed.insert_str("dog");
        assert_eq!(ed.text_string(), "dog\ndog\ndog");

        // Vertical cursor stacking with Ctrl+Shift+Down.
        ed.set_text("alpha\nbeta\ngamma");
        ed.select_char_range(0, 0);
        assert!(ed.add_cursor_vertical(1));
        assert!(ed.add_cursor_vertical(1));
        ed.insert_str("> ");
        assert_eq!(ed.text_string(), "> alpha\n> beta\n> gamma");
    }

    #[test]
    fn typing_replaces_selection_in_one_undo() {
        let mut ed = EditorState::new();
        ed.insert_str("hello");
        ed.line_home(false);
        ed.move_right(true);
        ed.move_right(true);
        ed.insert_str("HE");
        assert_eq!(ed.line_text(0), "HEllo");
        ed.undo();
        assert_eq!(ed.line_text(0), "hello");
    }

    #[test]
    fn backspace_joins_lines_and_undo_restores() {
        let mut ed = EditorState::new();
        ed.insert_str("ab\ncd");
        ed.line_home(false);
        ed.backspace();
        assert_eq!(ed.line_text(0), "abcd");
        assert!(ed.can_undo());
        ed.undo();
        assert_eq!(ed.len_lines(), 2);
        assert_eq!(ed.line_text(1), "cd");
        assert!(ed.can_redo());
        ed.redo();
        assert_eq!(ed.line_text(0), "abcd");
    }

    #[test]
    fn wrap_breaks_before_spaces() {
        let text = "aa bb cc";
        let rows = wrap_visible(text, 45.0, &mut |a, b| (b - a) as f32 * 10.0);
        assert_eq!(rows, vec![(0, 2), (3, 5), (6, 8)]);
    }

    #[test]
    fn wrap_breaks_mid_word_without_spaces() {
        let text = "abcdefgh";
        let rows = wrap_visible(text, 35.0, &mut |a, b| (b - a) as f32 * 10.0);
        assert!(rows.len() >= 2);
        assert_eq!(rows[0].0, 0);
        assert_eq!(rows.last().unwrap().1, 8);
        for pair in rows.windows(2) {
            assert!(pair[1].0 >= pair[0].1);
        }
    }

    #[test]
    fn wrap_empty_is_one_row() {
        let rows = wrap_visible("", 100.0, &mut |_, _| 0.0);
        assert_eq!(rows, vec![(0, 0)]);
    }

    #[test]
    fn byte_offsets_are_char_boundaries() {
        let mut ed = EditorState::new();
        ed.insert_str("héllo");
        let line = ed.line_text(0);
        assert_eq!(EditorState::col_to_bytes(&line, 1), 1);
        assert_eq!(EditorState::col_to_bytes(&line, 2), 3);
        assert_eq!(EditorState::col_to_bytes(&line, 99), line.len());
    }

    #[test]
    fn fingerprint_tracks_edits_and_reverts() {
        let mut ed = EditorState::new();
        ed.set_text("hello world");
        let saved = fingerprint_str("hello world");
        assert_eq!(ed.content_fingerprint(), saved);

        ed.insert_str("!");
        assert_ne!(ed.content_fingerprint(), saved);

        ed.backspace();
        assert_eq!(ed.content_fingerprint(), saved);

        ed.insert_str("abc");
        assert_ne!(ed.content_fingerprint(), saved);
        ed.undo();
        assert_eq!(ed.content_fingerprint(), saved);
    }
}
