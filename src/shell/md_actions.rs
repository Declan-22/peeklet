//! Markdown editing commands and line-level list/quote/table helpers.

use gpui::Context;

use crate::editor::EditorState;

use super::markdown;
use super::root::RootView;

impl RootView {
    /// Wrap or unwrap the current selection (or insert empty delimiters at the
    /// cursor) with inline Markdown markers like `**`, `*`, `~~`, or `` ` ``.
    pub fn md_wrap_inline(&mut self, prefix: &str, suffix: &str, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let p_chars = prefix.chars().count();
        let s_chars = suffix.chars().count();
        if let Some((a, b)) = ed.selection_range() {
            let selected = ed.selected_text().unwrap_or_default();
            if selected.starts_with(prefix)
                && selected.ends_with(suffix)
                && selected.len() >= prefix.len() + suffix.len()
            {
                let inner = &selected[prefix.len()..selected.len() - suffix.len()];
                let inner_chars = inner.chars().count();
                ed.replace_char_range(a, b, inner, a + inner_chars, Some(a));
            } else {
                let wrapped = format!("{prefix}{selected}{suffix}");
                let sel_chars = selected.chars().count();
                ed.replace_char_range(
                    a,
                    b,
                    &wrapped,
                    a + p_chars + sel_chars,
                    Some(a + p_chars),
                );
            }
        } else {
            let pos = ed.cursor();
            let (line_no, col) = ed.cursor_line_col();
            let line = if line_no < ed.len_lines() {
                ed.line_text(line_no)
            } else {
                String::new()
            };
            let chars: Vec<char> = line.chars().collect();
            let before_matches = col >= p_chars
                && chars[col - p_chars..col]
                    .iter()
                    .copied()
                    .eq(prefix.chars());
            let after_matches = col + s_chars <= chars.len()
                && chars[col..col + s_chars]
                    .iter()
                    .copied()
                    .eq(suffix.chars());
            if before_matches && after_matches {
                // Empty pair like `**|**`: pressing Ctrl+B again removes it.
                ed.replace_char_range(pos - p_chars, pos + s_chars, "", pos - p_chars, None);
            } else if after_matches {
                // At the closing delimiter like `**hello|**`: step outside it.
                for _ in 0..s_chars {
                    ed.move_right(false);
                }
            } else {
                let empty = format!("{prefix}{suffix}");
                ed.replace_char_range(pos, pos, &empty, pos + p_chars, None);
            }
        }
        self.finish_md_edit(cx);
    }

    /// Insert or wrap a Markdown link `[label](url)`.
    pub fn md_insert_link(&mut self, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        if let Some((a, b)) = ed.selection_range() {
            let selected = ed.selected_text().unwrap_or_default();
            let sel_chars = selected.chars().count();
            let replacement = format!("[{selected}](url)");
            let url_start = a + 1 + sel_chars + 2;
            ed.replace_char_range(a, b, &replacement, url_start + 3, Some(url_start));
        } else {
            let pos = ed.cursor();
            ed.replace_char_range(pos, pos, "[](url)", pos + 1, None);
        }
        self.finish_md_edit(cx);
    }

    /// Toggle inline code (single line) or a fenced code block (multi-line
    /// selection or empty line).
    pub fn md_toggle_code(&mut self, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let is_multiline = self
            .active_editor_mut()
            .and_then(|ed| ed.selected_text())
            .is_some_and(|s| s.contains('\n'));
        if is_multiline {
            self.md_wrap_inline("```\n", "\n```", cx);
        } else {
            self.md_wrap_inline("`", "`", cx);
        }
    }

    /// Set the current line's heading level (`0` = paragraph, `1..=6` = H1..H6).
    pub fn md_set_heading(&mut self, level: usize, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let (line_no, col) = ed.cursor_line_col();
        if line_no >= ed.len_lines() {
            return;
        }
        let line_start = ed.line_start_char(line_no);
        let line = ed.line_text(line_no);
        let leading_ws = line.len() - line.trim_start().len();
        let trimmed = &line[leading_ws..];
        let existing_hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        let existing_prefix_bytes = if (1..=6).contains(&existing_hashes)
            && (existing_hashes == trimmed.len() || trimmed.as_bytes()[existing_hashes] == b' ')
        {
            let space = usize::from(
                existing_hashes < trimmed.len() && trimmed.as_bytes()[existing_hashes] == b' ',
            );
            leading_ws + existing_hashes + space
        } else {
            leading_ws
        };
        let existing_prefix_chars = line[..existing_prefix_bytes].chars().count();
        let new_prefix = if level == 0 {
            String::new()
        } else {
            format!("{} ", "#".repeat(level.min(6)))
        };
        let new_prefix_chars = new_prefix.chars().count();
        let new_col = col
            .saturating_sub(existing_prefix_chars)
            .saturating_add(new_prefix_chars);
        ed.replace_char_range(
            line_start,
            line_start + existing_prefix_chars,
            &new_prefix,
            line_start + new_col,
            None,
        );
        self.finish_md_edit(cx);
    }

    /// Toggle a line-start prefix (`> `, `- `, or `1. `) on the current line
    /// or all lines covered by the selection.
    pub fn md_toggle_line_prefix(&mut self, prefix: &str, numbered: bool, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let (start_line, end_line) = if let Some((a, b)) = ed.selection_range() {
            (ed.char_to_line(a), ed.char_to_line(b.saturating_sub(1).max(a)))
        } else {
            let (l, _) = ed.cursor_line_col();
            (l, l)
        };
        if start_line >= ed.len_lines() {
            return;
        }
        let end_line = end_line.min(ed.len_lines() - 1);
        let range_start = ed.line_start_char(start_line);
        let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);

        let lines: Vec<String> = (start_line..=end_line).map(|l| ed.line_text(l)).collect();
        let strip_prefix = |s: &str| -> Option<String> {
            let trimmed = s.trim_start();
            let ws = &s[..s.len() - trimmed.len()];
            if numbered {
                let d = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
                if d > 0
                    && d + 1 < trimmed.len()
                    && trimmed.as_bytes()[d] == b'.'
                    && trimmed.as_bytes()[d + 1] == b' '
                {
                    return Some(format!("{ws}{}", &trimmed[d + 2..]));
                }
                None
            } else {
                trimmed
                    .strip_prefix(prefix)
                    .map(|rest| format!("{ws}{rest}"))
            }
        };
        let all_prefixed = lines.iter().all(|l| strip_prefix(l).is_some());
        let rebuilt: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if all_prefixed {
                    strip_prefix(l).unwrap_or_else(|| l.clone())
                } else if numbered {
                    format!("{}. {l}", i + 1)
                } else {
                    format!("{prefix}{l}")
                }
            })
            .collect();
        let replacement = rebuilt.join("\n");
        let rep_chars = replacement.chars().count();
        let new_anchor = (start_line != end_line).then_some(range_start);
        ed.replace_char_range(
            range_start,
            range_end,
            &replacement,
            range_start + rep_chars,
            new_anchor,
        );
        self.finish_md_edit(cx);
    }

    /// Toggle a Markdown task checkbox (`- [ ]` ↔ `- [x]`) on `line_no` without
    /// disturbing the current cursor position.
    pub fn md_toggle_task_at_line(&mut self, line_no: usize, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        if line_no >= ed.len_lines() {
            return;
        }
        let line = ed.line_text(line_no);
        let Some((check_byte, is_checked, _)) = markdown::parse_task_line(&line) else {
            return;
        };
        let check_char_offset = line[..check_byte].chars().count();
        let abs_char = ed.line_start_char(line_no) + check_char_offset;
        let cur = ed.cursor();
        let anchor = ed.selection_range().map(|(a, b)| if cur == a { b } else { a });
        let next = if is_checked { " " } else { "x" };
        ed.replace_char_range(abs_char, abs_char + 1, next, cur, anchor);
        let key = format!("md-task-check-{line_no}");
        self.seed_fade(&key, if is_checked { 1.0 } else { 0.0 });
        self.animate_fade(&key, if is_checked { 0.0 } else { 1.0 }, cx);
        self.finish_md_edit(cx);
    }

    /// Toggle a Markdown task-list prefix (`- [ ] `) on the current line or
    /// selected lines. Converts plain `- ` bullets to `- [ ] `, and strips
    /// `- [ ] ` / `- [x] ` when all selected lines are already tasks.
    pub fn md_toggle_task_list(&mut self, cx: &mut Context<Self>) {
        self.set_md_dropdown(None, cx);
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let (start_line, end_line) = if let Some((a, b)) = ed.selection_range() {
            (ed.char_to_line(a), ed.char_to_line(b.saturating_sub(1).max(a)))
        } else {
            let (l, _) = ed.cursor_line_col();
            (l, l)
        };
        if start_line >= ed.len_lines() {
            return;
        }
        let end_line = end_line.min(ed.len_lines() - 1);
        let range_start = ed.line_start_char(start_line);
        let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);

        let lines: Vec<String> = (start_line..=end_line).map(|l| ed.line_text(l)).collect();
        let all_tasks = lines
            .iter()
            .all(|l| markdown::parse_task_line(l).is_some());
        let rebuilt: Vec<String> = lines
            .iter()
            .map(|l| {
                let trimmed = l.trim_start();
                let ws = &l[..l.len() - trimmed.len()];
                if all_tasks {
                    if let Some((_, _, content_off)) = markdown::parse_task_line(l) {
                        format!("{ws}{}", &l[content_off..])
                    } else {
                        l.clone()
                    }
                } else if markdown::parse_task_line(l).is_some() {
                    l.clone()
                } else if trimmed.len() >= 2
                    && matches!(trimmed.as_bytes()[0], b'-' | b'*' | b'+')
                    && trimmed.as_bytes()[1] == b' '
                {
                    format!("{ws}- [ ] {}", &trimmed[2..])
                } else {
                    format!("{ws}- [ ] {trimmed}")
                }
            })
            .collect();
        let replacement = rebuilt.join("\n");
        let rep_chars = replacement.chars().count();
        let new_anchor = (start_line != end_line).then_some(range_start);
        ed.replace_char_range(
            range_start,
            range_end,
            &replacement,
            range_start + rep_chars,
            new_anchor,
        );
        self.finish_md_edit(cx);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ListEnterAction {
    Insert(String),
    ClearLine { start: usize, end: usize },
}

/// Compute what Enter should do on a list line:
/// - If the line has text after the bullet/number/checkbox, continue the list.
/// - If the line has only the bullet/number/checkbox with no text, clear it.
pub(super) fn list_enter_action(ed: &EditorState) -> ListEnterAction {
    let (line_no, col) = ed.cursor_line_col();
    if line_no >= ed.len_lines() {
        return ListEnterAction::Insert("\n".to_string());
    }
    let line = ed.line_text(line_no);
    let leading_ws = line.len() - line.trim_start().len();
    let ws = &line[..leading_ws];
    let trimmed = &line[leading_ws..];
    let ws_chars = ws.chars().count();

    if trimmed.len() >= 2
        && matches!(trimmed.as_bytes()[0], b'-' | b'*' | b'+')
        && trimmed.as_bytes()[1] == b' '
    {
        let marker = trimmed.as_bytes()[0] as char;
        let after = &trimmed[2..];
        let is_task = after.starts_with("[ ] ")
            || after.starts_with("[x] ")
            || after.starts_with("[X] ");
        let prefix_bytes = if is_task { 6 } else { 2 };
        let prefix_chars = ws_chars + prefix_bytes;
        if col >= prefix_chars {
            if trimmed[prefix_bytes..].trim().is_empty() {
                let start = ed.line_start_char(line_no);
                let end = start + ed.line_char_len(line_no);
                return ListEnterAction::ClearLine { start, end };
            }
            return ListEnterAction::Insert(if is_task {
                format!("\n{ws}{marker} [ ] ")
            } else {
                format!("\n{ws}{marker} ")
            });
        }
    }

    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && digits + 1 < trimmed.len()
        && matches!(trimmed.as_bytes()[digits], b'.' | b')')
        && trimmed.as_bytes()[digits + 1] == b' '
    {
        let prefix_bytes = digits + 2;
        let prefix_chars = ws_chars + prefix_bytes;
        if col >= prefix_chars {
            if trimmed[prefix_bytes..].trim().is_empty() {
                let start = ed.line_start_char(line_no);
                let end = start + ed.line_char_len(line_no);
                return ListEnterAction::ClearLine { start, end };
            }
            if let Ok(num) = trimmed[..digits].parse::<usize>() {
                let delim = trimmed.as_bytes()[digits] as char;
                return ListEnterAction::Insert(format!("\n{ws}{}{delim} ", num + 1));
            }
        }
    }

    ListEnterAction::Insert("\n".to_string())
}

fn is_close_or_boundary(ch: Option<char>) -> bool {
    match ch {
        None => true,
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    ')' | ']' | '}' | ',' | '.' | ';' | ':' | '!' | '?' | '*' | '~' | '`' | '"' | '$'
                )
        }
    }
}

/// Detect the file's indentation width (2 or 4 spaces) by inspecting the first
/// ~120 lines, falling back to a sensible language default.
pub(super) fn detect_indent_width(ed: &EditorState, ext: &str) -> usize {
    let default_w = match ext {
        "typ" | "js" | "ts" | "jsx" | "tsx" | "json" | "yaml" | "yml" | "html" | "css"
        | "scss" | "md" | "markdown" | "nix" | "rb" | "lua" => 2,
        _ => 4,
    };
    let mut votes_2 = 0usize;
    let mut votes_4 = 0usize;
    let limit = ed.len_lines().min(120);
    let mut prev_indent = 0usize;
    for l in 0..limit {
        let line = ed.line_text(l);
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            return default_w;
        }
        let spaces = line.bytes().take_while(|&b| b == b' ').count();
        let diff = spaces.abs_diff(prev_indent);
        if diff == 2 {
            votes_2 += 1;
        } else if diff == 4 {
            votes_4 += 1;
        }
        prev_indent = spaces;
    }
    if votes_2 > 0 && votes_2 >= votes_4 {
        2
    } else if votes_4 > votes_2 {
        4
    } else {
        default_w
    }
}

/// Line-comment prefix for a file extension (used by `Ctrl+/`).
pub(super) fn comment_prefix_for_ext(ext: &str) -> Option<&'static str> {
    match ext {
        "typ" | "rs" | "js" | "ts" | "jsx" | "tsx" | "c" | "cpp" | "cc" | "h" | "hpp"
        | "java" | "go" | "kt" | "swift" | "cs" | "css" | "scss" | "zig" | "dart" => Some("// "),
        "py" | "sh" | "bash" | "zsh" | "toml" | "yaml" | "yml" | "rb" | "r" | "nix"
        | "dockerfile" => Some("# "),
        "sql" | "lua" | "hs" => Some("-- "),
        "tex" | "bib" => Some("% "),
        _ => None,
    }
}

/// Code-editor-style auto-closing pairs, selection wrapping, and
/// closing-delimiter skip-over.
///
/// Returns `Some(mutated_text)` when the keystroke was handled (either by
/// skipping over an existing closing delimiter — `mutated_text = false` — or
/// by inserting/wrapping a pair — `mutated_text = true`). Returns `None`
/// to fall through to normal character insertion.
pub(super) fn smart_type_char(
    ed: &mut EditorState,
    ch: char,
    is_markdown: bool,
    is_typst: bool,
) -> Option<bool> {
    // 0. Wrap active selection in matching delimiters when typing an opener.
    if let Some((a, b)) = ed.selection_range() {
        let wrap_close = match ch {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            '"' => Some('"'),
            '\'' => Some('\''),
            '`' => Some('`'),
            '$' if is_markdown || is_typst => Some('$'),
            '*' | '~' if is_markdown => Some(ch),
            _ => None,
        };
        if let Some(close) = wrap_close {
            if let Some(selected) = ed.selected_text() {
                let wrapped = format!("{ch}{selected}{close}");
                let inner_len = b - a;
                ed.replace_char_range(a, b, &wrapped, a + 1 + inner_len, Some(a + 1));
                return Some(true);
            }
        }
        return None;
    }

    let (line_no, col) = ed.cursor_line_col();
    if line_no >= ed.len_lines() {
        return None;
    }
    let line = ed.line_text(line_no);
    let chars: Vec<char> = line.chars().collect();
    let prev = col.checked_sub(1).and_then(|i| chars.get(i).copied());
    let prev2 = col.checked_sub(2).and_then(|i| chars.get(i).copied());
    let next = chars.get(col).copied();
    let cur = ed.cursor();

    // 1. Closing brackets: skip over matching closer right ahead of cursor.
    if matches!(ch, ')' | ']' | '}') {
        if next == Some(ch) {
            ed.move_right(false);
            return Some(false);
        }
        return None;
    }

    // 2. Opening brackets: auto-close when followed by whitespace/boundary.
    if let Some(close) = match ch {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    } {
        if is_close_or_boundary(next) {
            let pair = format!("{ch}{close}");
            ed.replace_char_range(cur, cur, &pair, cur + 1, None);
            return Some(true);
        }
        return None;
    }

    // 3. Math delimiter `$` in Typst & Markdown.
    if ch == '$' && (is_markdown || is_typst) {
        // In Markdown, typing `$` inside empty `$|$` upgrades to `$$|$$`.
        if is_markdown && prev == Some('$') && next == Some('$') {
            let is_empty_pair = match prev2 {
                None => true,
                Some(c) => c.is_whitespace() || matches!(c, '(' | '[' | '{' | '>' | '-'),
            };
            if is_empty_pair {
                ed.replace_char_range(cur, cur, "$$", cur + 1, None);
                return Some(true);
            }
        }
        if next == Some('$') {
            ed.move_right(false);
            return Some(false);
        }
        if is_close_or_boundary(next) {
            ed.replace_char_range(cur, cur, "$$", cur + 1, None);
            return Some(true);
        }
        return None;
    }

    // 4. Markdown symmetric delimiters (`*`, `~`, `` ` ``).
    if is_markdown && matches!(ch, '*' | '~' | '`') {
        // Double-delimiter upgrade: typing `*` inside empty `*|*` upgrades to
        // `**|**` (and `~|~` -> `~~|~~`). When there is content before the
        // first `*` (like `**hello*|*`), skip over the second `*` instead.
        if matches!(ch, '*' | '~') && prev == Some(ch) && next == Some(ch) {
            let is_empty_pair = match prev2 {
                None => true,
                Some(c) => c.is_whitespace() || matches!(c, '(' | '[' | '{' | '>' | '-'),
            };
            if is_empty_pair {
                let pair = format!("{ch}{ch}");
                ed.replace_char_range(cur, cur, &pair, cur + 1, None);
                return Some(true);
            }
        }
        // Skip over an existing closing delimiter right ahead of the cursor.
        if next == Some(ch) {
            ed.move_right(false);
            return Some(false);
        }
        // Auto-close when starting a new span (not right after a word char for `*`/`~`).
        let prev_is_word = prev.is_some_and(|c| c.is_alphanumeric());
        if is_close_or_boundary(next) && (ch == '`' || !prev_is_word) {
            let pair = format!("{ch}{ch}");
            ed.replace_char_range(cur, cur, &pair, cur + 1, None);
            return Some(true);
        }
        return None;
    }

    // 5. Quotes (`"`, `'`, `` ` `` in code/Typst).
    if matches!(ch, '"' | '\'' | '`') {
        if next == Some(ch) {
            ed.move_right(false);
            return Some(false);
        }
        let prev_is_word = prev.is_some_and(|c| c.is_alphanumeric());
        if is_close_or_boundary(next) && (ch != '\'' || !prev_is_word) {
            let pair = format!("{ch}{ch}");
            ed.replace_char_range(cur, cur, &pair, cur + 1, None);
            return Some(true);
        }
    }

    None
}

/// If the cursor sits directly between a matching empty pair (e.g. `**|**`,
/// `*|*`, `` `|` ``, `(|)`, `[|]`, `{|}`, `"|"`, `$|$`), Backspace deletes both sides.
pub(super) fn smart_backspace_pair(ed: &mut EditorState) -> bool {
    if ed.selection_range().is_some() {
        return false;
    }
    let (line_no, col) = ed.cursor_line_col();
    if col == 0 || line_no >= ed.len_lines() {
        return false;
    }
    let line = ed.line_text(line_no);
    let chars: Vec<char> = line.chars().collect();
    if col >= chars.len() {
        return false;
    }
    let is_pair = matches!(
        (chars[col - 1], chars[col]),
        ('(', ')')
            | ('[', ']')
            | ('{', '}')
            | ('"', '"')
            | ('\'', '\'')
            | ('`', '`')
            | ('$', '$')
            | ('*', '*')
            | ('~', '~')
    );
    if is_pair {
        let cur = ed.cursor();
        ed.replace_char_range(cur - 1, cur + 1, "", cur - 1, None);
        return true;
    }
    false
}

/// Smart Enter for code, Typst, and Markdown:
/// - Expands bracket pairs (`{|}`, `[|]`, `(|)`) across 3 lines with the cursor indented in the middle.
/// - Continues Markdown/Typst list items (`- `, `+ `, `* `, `1. `, `- [ ] `).
/// - Auto-indents after opening delimiters (`{`, `[`, `(`, or `:` in Python/YAML).
/// - Preserves the current line's leading indentation.
pub(super) fn smart_enter(
    ed: &mut EditorState,
    is_markdown: bool,
    is_typst: bool,
    ext: &str,
    indent_width: usize,
) {
    if ed.selection_range().is_some() {
        ed.delete_selection();
    }
    let (line_no, col) = ed.cursor_line_col();
    if line_no >= ed.len_lines() {
        ed.insert_str("\n");
        return;
    }
    let line = ed.line_text(line_no);
    let chars: Vec<char> = line.chars().collect();
    let prev = col.checked_sub(1).and_then(|i| chars.get(i).copied());
    let next = chars.get(col).copied();
    let leading_ws: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let unit = " ".repeat(indent_width);

    // 1. Smart bracket split: `{|}`, `[|]`, `(|)` -> 3-line indented block.
    if matches!((prev, next), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')))
    {
        let cur = ed.cursor();
        let middle = format!("\n{leading_ws}{unit}");
        let insert = format!("{middle}\n{leading_ws}");
        let new_cursor = cur + middle.chars().count();
        ed.replace_char_range(cur, cur, &insert, new_cursor, None);
        return;
    }

    // 2. Markdown / Typst list continuation.
    if is_markdown || is_typst {
        match list_enter_action(ed) {
            ListEnterAction::ClearLine { start, end } => {
                ed.replace_char_range(start, end, "", start, None);
                return;
            }
            ListEnterAction::Insert(text) if text != "\n" => {
                ed.insert_str(&text);
                return;
            }
            _ => {}
        }
    }

    // 3. Auto-indent increase when the line before cursor ends with an opener.
    let before_cursor: String = chars[..col.min(chars.len())].iter().collect();
    let trimmed_before = before_cursor.trim_end();
    let colon_indents = matches!(ext, "py" | "yaml" | "yml");
    let opens_block = trimmed_before.ends_with('{')
        || trimmed_before.ends_with('[')
        || trimmed_before.ends_with('(')
        || (colon_indents && trimmed_before.ends_with(':'));

    // Clamp preserved indent to the cursor column (so Enter inside leading whitespace
    // doesn't duplicate spaces past the cursor).
    let effective_ws: String = leading_ws.chars().take(col).collect();
    if opens_block {
        ed.insert_str(&format!("\n{effective_ws}{unit}"));
    } else {
        ed.insert_str(&format!("\n{effective_ws}"));
    }
}

/// Helper: inclusive `(start_line, end_line)` covered by the current cursor or selection.
fn selected_line_range(ed: &EditorState) -> (usize, usize) {
    if let Some((a, b)) = ed.selection_range() {
        let start_line = ed.char_to_line(a);
        let mut end_line = ed.char_to_line(b);
        if end_line > start_line && ed.line_start_char(end_line) == b {
            end_line -= 1;
        }
        (start_line, end_line)
    } else {
        let l = ed.cursor_line_col().0;
        (l, l)
    }
}

/// Indent the current line or all selected lines by `indent_width` spaces.
pub(super) fn indent_lines(ed: &mut EditorState, indent_width: usize) -> bool {
    let (start_line, end_line) = selected_line_range(ed);
    if start_line >= ed.len_lines() {
        return false;
    }
    let unit = " ".repeat(indent_width);
    let range_start = ed.line_start_char(start_line);
    let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);
    let mut out = String::new();
    for l in start_line..=end_line {
        if l > start_line {
            out.push('\n');
        }
        let text = ed.line_text(l);
        if !text.is_empty() || start_line == end_line {
            out.push_str(&unit);
        }
        out.push_str(&text);
    }
    let new_end = range_start + out.chars().count();
    if ed.selection_range().is_some() {
        ed.replace_char_range(range_start, range_end, &out, new_end, Some(range_start));
    } else {
        let cur = ed.cursor() + indent_width;
        ed.replace_char_range(range_start, range_end, &out, cur, None);
    }
    true
}

/// Outdent the current line or all selected lines by up to `indent_width` spaces (or 1 tab).
pub(super) fn outdent_lines(ed: &mut EditorState, indent_width: usize) -> bool {
    let (start_line, end_line) = selected_line_range(ed);
    if start_line >= ed.len_lines() {
        return false;
    }
    let range_start = ed.line_start_char(start_line);
    let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);
    let mut out = String::new();
    let mut removed_any = false;
    let mut first_removed = 0usize;
    for l in start_line..=end_line {
        if l > start_line {
            out.push('\n');
        }
        let text = ed.line_text(l);
        let strip = if text.starts_with('\t') {
            1
        } else {
            text.bytes()
                .take(indent_width)
                .take_while(|&b| b == b' ')
                .count()
        };
        if strip > 0 {
            removed_any = true;
            if l == start_line {
                first_removed = strip;
            }
        }
        out.push_str(&text[strip..]);
    }
    if !removed_any {
        return false;
    }
    let new_end = range_start + out.chars().count();
    if ed.selection_range().is_some() {
        ed.replace_char_range(range_start, range_end, &out, new_end, Some(range_start));
    } else {
        let cur = ed.cursor().saturating_sub(first_removed).max(range_start);
        ed.replace_char_range(range_start, range_end, &out, cur, None);
    }
    true
}

/// Smart Tab / Shift+Tab:
/// - `Shift+Tab`: outdents current line or selected lines.
/// - `Tab` with multi-line selection: indents all selected lines.
/// - `Tab` with no selection right before a closing delimiter (`)`, `]`, `}`, `"`, `'`, `` ` ``, `$`)
///   and with non-whitespace before cursor: jumps out past the closing delimiter.
/// - `Tab` otherwise: inserts spaces to the next indent stop.
///
/// Returns `true` if buffer text was mutated, `false` if only cursor moved.
pub(super) fn smart_tab(ed: &mut EditorState, shift: bool, indent_width: usize) -> bool {
    if shift {
        return outdent_lines(ed, indent_width);
    }
    if let Some((a, b)) = ed.selection_range() {
        if ed.char_to_line(a) != ed.char_to_line(b) {
            return indent_lines(ed, indent_width);
        }
    } else {
        let (line_no, col) = ed.cursor_line_col();
        if line_no < ed.len_lines() {
            let line = ed.line_text(line_no);
            let chars: Vec<char> = line.chars().collect();
            let next = chars.get(col).copied();
            let has_code_before = chars[..col.min(chars.len())]
                .iter()
                .any(|c| !c.is_whitespace());
            if has_code_before
                && matches!(
                    next,
                    Some(')' | ']' | '}' | '"' | '\'' | '`' | '$')
                )
            {
                ed.move_right(false);
                return false;
            }
            let spaces = indent_width - (col % indent_width);
            ed.insert_str(&" ".repeat(spaces));
            return true;
        }
    }
    ed.insert_str(&" ".repeat(indent_width));
    true
}

/// Toggle line comments (`// `, `# `, `-- `, `% `) on the current line or all
/// selected lines (`Ctrl+/`).
pub(super) fn toggle_line_comment(ed: &mut EditorState, ext: &str) -> bool {
    let Some(prefix) = comment_prefix_for_ext(ext) else {
        return false;
    };
    let trimmed_prefix = prefix.trim_end();
    let (start_line, end_line) = selected_line_range(ed);
    if start_line >= ed.len_lines() {
        return false;
    }

    let mut all_commented = true;
    let mut min_indent = usize::MAX;
    for l in start_line..=end_line {
        let line = ed.line_text(l);
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        min_indent = min_indent.min(indent);
        if !line[indent..].starts_with(trimmed_prefix) {
            all_commented = false;
        }
    }
    if min_indent == usize::MAX {
        min_indent = 0;
        all_commented = false;
    }

    let range_start = ed.line_start_char(start_line);
    let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);
    let mut out = String::new();
    let mut first_delta: isize = 0;

    for l in start_line..=end_line {
        if l > start_line {
            out.push('\n');
        }
        let line = ed.line_text(l);
        if line.trim().is_empty() {
            if start_line == end_line && !all_commented {
                out.push_str(prefix);
                first_delta = prefix.chars().count() as isize;
            } else {
                out.push_str(&line);
            }
            continue;
        }
        if all_commented {
            let indent = line.len() - line.trim_start().len();
            let rest = &line[indent..];
            let stripped = if let Some(after) = rest.strip_prefix(prefix) {
                if l == start_line {
                    first_delta = -(prefix.chars().count() as isize);
                }
                after
            } else if let Some(after) = rest.strip_prefix(trimmed_prefix) {
                if l == start_line {
                    first_delta = -(trimmed_prefix.chars().count() as isize);
                }
                after
            } else {
                rest
            };
            out.push_str(&line[..indent]);
            out.push_str(stripped);
        } else {
            let pos = min_indent.min(line.len());
            out.push_str(&line[..pos]);
            out.push_str(prefix);
            out.push_str(&line[pos..]);
            if l == start_line {
                first_delta = prefix.chars().count() as isize;
            }
        }
    }

    let new_end = range_start + out.chars().count();
    if ed.selection_range().is_some() {
        ed.replace_char_range(range_start, range_end, &out, new_end, Some(range_start));
    } else {
        let new_cur = (ed.cursor() as isize + first_delta).max(range_start as isize) as usize;
        ed.replace_char_range(range_start, range_end, &out, new_cur, None);
    }
    true
}

/// Move the current line (or selected lines) up (`dir < 0`) or down (`dir > 0`).
pub(super) fn move_lines(ed: &mut EditorState, dir: i32) -> bool {
    let (start_line, end_line) = selected_line_range(ed);
    let total = ed.len_lines();
    if dir < 0 {
        if start_line == 0 {
            return false;
        }
        let swap_line = start_line - 1;
        let range_start = ed.line_start_char(swap_line);
        let range_end = ed.line_start_char(end_line) + ed.line_char_len(end_line);
        let above = ed.line_text(swap_line);
        let mut block = Vec::with_capacity(end_line - start_line + 1);
        for l in start_line..=end_line {
            block.push(ed.line_text(l));
        }
        let block_text = block.join("\n");
        let combined = format!("{block_text}\n{above}");
        if ed.selection_range().is_some() {
            let new_end = range_start + block_text.chars().count();
            ed.replace_char_range(range_start, range_end, &combined, new_end, Some(range_start));
        } else {
            let (_, col) = ed.cursor_line_col();
            let new_cur = range_start + col.min(block[0].chars().count());
            ed.replace_char_range(range_start, range_end, &combined, new_cur, None);
        }
        true
    } else {
        if end_line + 1 >= total {
            return false;
        }
        let swap_line = end_line + 1;
        let range_start = ed.line_start_char(start_line);
        let range_end = ed.line_start_char(swap_line) + ed.line_char_len(swap_line);
        let below = ed.line_text(swap_line);
        let mut block = Vec::with_capacity(end_line - start_line + 1);
        for l in start_line..=end_line {
            block.push(ed.line_text(l));
        }
        let block_text = block.join("\n");
        let combined = format!("{below}\n{block_text}");
        let block_start = range_start + below.chars().count() + 1;
        if ed.selection_range().is_some() {
            let new_end = block_start + block_text.chars().count();
            ed.replace_char_range(range_start, range_end, &combined, new_end, Some(block_start));
        } else {
            let (_, col) = ed.cursor_line_col();
            let new_cur = block_start + col.min(block[0].chars().count());
            ed.replace_char_range(range_start, range_end, &combined, new_cur, None);
        }
        true
    }
}

/// Duplicate the current line (or selected lines) directly below (`Ctrl+Shift+D`).
pub(super) fn duplicate_lines(ed: &mut EditorState) -> bool {
    let (start_line, end_line) = selected_line_range(ed);
    if start_line >= ed.len_lines() {
        return false;
    }
    let mut block = Vec::with_capacity(end_line - start_line + 1);
    for l in start_line..=end_line {
        block.push(ed.line_text(l));
    }
    let block_text = block.join("\n");
    let end_pos = ed.line_start_char(end_line) + ed.line_char_len(end_line);
    let insert = format!("\n{block_text}");
    let new_start = end_pos + 1;
    if ed.selection_range().is_some() {
        let new_end = new_start + block_text.chars().count();
        ed.replace_char_range(end_pos, end_pos, &insert, new_end, Some(new_start));
    } else {
        let (_, col) = ed.cursor_line_col();
        let new_cur = new_start + col.min(block[0].chars().count());
        ed.replace_char_range(end_pos, end_pos, &insert, new_cur, None);
    }
    true
}

/// Delete the current line or all selected lines (`Ctrl+Shift+K`).
pub(super) fn delete_lines(ed: &mut EditorState) -> bool {
    let (start_line, end_line) = selected_line_range(ed);
    let total = ed.len_lines();
    if start_line >= total {
        return false;
    }
    let mut start = ed.line_start_char(start_line);
    let mut end = ed.line_start_char(end_line) + ed.line_char_len(end_line);
    if end_line + 1 < total {
        end += 1; // include trailing newline
    } else if start_line > 0 {
        start -= 1; // include preceding newline
    }
    ed.replace_char_range(start, end, "", start, None);
    true
}

/// Compute whether a visual row is the first/last row of a contiguous
/// multi-line blockquote so its left bar renders as one continuous line.
pub(super) fn quote_pos_for_row(
    ed: &EditorState,
    line_no: usize,
    is_first_wrap_row: bool,
    is_last_wrap_row: bool,
) -> markdown::QuotePos {
    let prev_is_quote = line_no > 0 && markdown::is_quote_line(&ed.line_text(line_no - 1));
    let next_is_quote =
        line_no + 1 < ed.len_lines() && markdown::is_quote_line(&ed.line_text(line_no + 1));
    markdown::QuotePos {
        is_first: is_first_wrap_row && !prev_is_quote,
        is_last: is_last_wrap_row && !next_is_quote,
    }
}

/// Compute whether a visual row is the first/last row inside a fenced code
/// block so its top and bottom corners round cleanly.
pub(super) fn code_pos_for_row(
    ed: &EditorState,
    line_no: usize,
    is_first_wrap_row: bool,
    is_last_wrap_row: bool,
) -> markdown::QuotePos {
    let prev_is_fence = line_no == 0 || markdown::is_fence_line(&ed.line_text(line_no - 1));
    let next_is_fence =
        line_no + 1 >= ed.len_lines() || markdown::is_fence_line(&ed.line_text(line_no + 1));
    markdown::QuotePos {
        is_first: is_first_wrap_row && prev_is_fence,
        is_last: is_last_wrap_row && next_is_fence,
    }
}

/// Determine whether `line_no` is part of a Markdown table (header, separator,
/// or body row).
pub(super) fn table_row_kind(ed: &EditorState, line_no: usize) -> markdown::TableRowKind {
    let total = ed.len_lines();
    if line_no >= total {
        return markdown::TableRowKind::None;
    }
    let line = ed.line_text(line_no);
    if markdown::is_table_separator(&line) {
        if line_no > 0 && markdown::parse_table_cells(&ed.line_text(line_no - 1)).is_some() {
            return markdown::TableRowKind::Separator;
        }
        return markdown::TableRowKind::None;
    }
    if markdown::parse_table_cells(&line).is_none() {
        return markdown::TableRowKind::None;
    }
    if line_no + 1 < total && markdown::is_table_separator(&ed.line_text(line_no + 1)) {
        return markdown::TableRowKind::Header;
    }
    let mut up = line_no;
    while up > 0 {
        up -= 1;
        let prev = ed.line_text(up);
        if markdown::is_table_separator(&prev) {
            if up > 0 && markdown::parse_table_cells(&ed.line_text(up - 1)).is_some() {
                let next_is_body = line_no + 1 < total && {
                    let next = ed.line_text(line_no + 1);
                    markdown::parse_table_cells(&next).is_some()
                        && !markdown::is_table_separator(&next)
                };
                return markdown::TableRowKind::Body {
                    is_last: !next_is_body,
                };
            }
            return markdown::TableRowKind::None;
        }
        if markdown::parse_table_cells(&prev).is_none() {
            return markdown::TableRowKind::None;
        }
    }
    markdown::TableRowKind::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_continues_bulleted_numbered_and_task_lists() {
        let mut ed = EditorState::new();
        ed.set_text("- item one");
        ed.line_end(false);
        assert_eq!(list_enter_action(&ed), ListEnterAction::Insert("\n- ".into()));

        ed.set_text("- ");
        ed.line_end(false);
        assert_eq!(
            list_enter_action(&ed),
            ListEnterAction::ClearLine { start: 0, end: 2 }
        );

        ed.set_text("  3. third");
        ed.line_end(false);
        assert_eq!(
            list_enter_action(&ed),
            ListEnterAction::Insert("\n  4. ".into())
        );

        ed.set_text("  4. ");
        ed.line_end(false);
        assert_eq!(
            list_enter_action(&ed),
            ListEnterAction::ClearLine { start: 0, end: 5 }
        );

        ed.set_text("- [x] done");
        ed.line_end(false);
        assert_eq!(
            list_enter_action(&ed),
            ListEnterAction::Insert("\n- [ ] ".into())
        );

        ed.set_text("plain paragraph");
        ed.line_end(false);
        assert_eq!(list_enter_action(&ed), ListEnterAction::Insert("\n".into()));
    }

    #[test]
    fn smart_type_auto_pairs_and_skips_over_closers() {
        let mut ed = EditorState::new();
        // Simulate Ctrl+B (`**|**`) then typing `hi` then `**`.
        ed.replace_char_range(0, 0, "****", 2, None);
        ed.insert_str("hi");
        assert_eq!(ed.text_string(), "**hi**");
        assert_eq!(ed.cursor(), 4);
        assert_eq!(smart_type_char(&mut ed, '*', true, false), Some(false));
        assert_eq!(ed.cursor(), 5);
        assert_eq!(smart_type_char(&mut ed, '*', true, false), Some(false));
        assert_eq!(ed.cursor(), 6);
        assert_eq!(ed.text_string(), "**hi**");

        // Typing `**` from scratch upgrades `*|*` to `**|**`.
        let mut ed2 = EditorState::new();
        assert_eq!(smart_type_char(&mut ed2, '*', true, false), Some(true));
        assert_eq!(ed2.text_string(), "**");
        assert_eq!(ed2.cursor(), 1);
        assert_eq!(smart_type_char(&mut ed2, '*', true, false), Some(true));
        assert_eq!(ed2.text_string(), "****");
        assert_eq!(ed2.cursor(), 2);

        // Backspace inside empty pair deletes both sides.
        assert!(smart_backspace_pair(&mut ed2));
        assert_eq!(ed2.text_string(), "**");
        assert!(smart_backspace_pair(&mut ed2));
        assert_eq!(ed2.text_string(), "");

        // Brackets & inline code skip over closers.
        let mut ed3 = EditorState::new();
        assert_eq!(smart_type_char(&mut ed3, '[', true, false), Some(true));
        ed3.insert_str("link");
        assert_eq!(smart_type_char(&mut ed3, ']', true, false), Some(false));
        assert_eq!(ed3.text_string(), "[link]");
        assert_eq!(ed3.cursor(), 6);

        // Typst `$` auto-pair, skip-over, and wrap selection.
        let mut ed4 = EditorState::new();
        assert_eq!(smart_type_char(&mut ed4, '$', false, true), Some(true));
        ed4.insert_str("x+1");
        assert_eq!(smart_type_char(&mut ed4, '$', false, true), Some(false));
        assert_eq!(ed4.text_string(), "$x+1$");
        assert_eq!(ed4.cursor(), 5);

        // Selection wrap with `(`.
        let mut ed5 = EditorState::new();
        ed5.set_text("alpha");
        ed5.select_char_range(0, 5);
        assert_eq!(smart_type_char(&mut ed5, '(', false, true), Some(true));
        assert_eq!(ed5.text_string(), "(alpha)");
        assert_eq!(ed5.selected_text().as_deref(), Some("alpha"));
    }

    #[test]
    fn code_enter_tab_and_line_actions() {
        // Smart bracket split `{|}` -> 3 lines indented.
        let mut ed = EditorState::new();
        ed.set_text("  fn f() {}");
        ed.select_char_range(10, 10);
        ed.collapse();
        smart_enter(&mut ed, false, false, "rs", 4);
        assert_eq!(ed.text_string(), "  fn f() {\n      \n  }");
        assert_eq!(ed.cursor_line_col(), (1, 6));

        // Tab jumps out of closing paren after code.
        let mut ed2 = EditorState::new();
        ed2.set_text("sin(x)");
        ed2.select_char_range(5, 5);
        ed2.collapse();
        assert!(!smart_tab(&mut ed2, false, 2));
        assert_eq!(ed2.cursor(), 6);

        // Toggle comment on Typst / Rust line.
        let mut ed3 = EditorState::new();
        ed3.set_text("  let x = 1");
        assert!(toggle_line_comment(&mut ed3, "typ"));
        assert_eq!(ed3.text_string(), "  // let x = 1");
        assert!(toggle_line_comment(&mut ed3, "typ"));
        assert_eq!(ed3.text_string(), "  let x = 1");

        // Move line down and back up.
        let mut ed4 = EditorState::new();
        ed4.set_text("one\ntwo\nthree");
        assert!(move_lines(&mut ed4, 1));
        assert_eq!(ed4.text_string(), "two\none\nthree");
        assert!(move_lines(&mut ed4, -1));
        assert_eq!(ed4.text_string(), "one\ntwo\nthree");
    }
}
