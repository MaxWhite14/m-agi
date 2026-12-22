//! UTF-8-safe, chip-aware cursor navigation and text editing engine for `1:CHAT`.

use super::state::{InlineChip, UiModel};

const INPUT_HISTORY_CAP: usize = 200;

fn end_history_browsing(model: &mut UiModel) {
    model.input_history_idx = None;
    model.input_history_draft.clear();
}

fn apply_input_text(model: &mut UiModel, text: String) {
    let len = text.len();
    model.input_buffer = text;
    model.input_cursor = len;
    model.input_tracked_len = len;
    model.input_preferred_col = None;
    model.last_input_activity_tick = model.anim_tick;
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn byte_offset_for_char_col(line: &str, col_chars: usize) -> usize {
    line.char_indices()
        .nth(col_chars)
        .map_or(line.len(), |(idx, _)| idx)
}

fn chip_start_before(buf: &str, chips: &[InlineChip], cur: usize) -> Option<usize> {
    let before = &buf[..cur];
    if let Some(tok_len) = chips
        .iter()
        .filter(|c| before.ends_with(&c.token))
        .map(|c| c.token.len())
        .max()
    {
        return Some(cur - tok_len);
    }
    if let Some(trimmed) = before.strip_suffix(' ') {
        if let Some(tok_len) = chips
            .iter()
            .filter(|c| trimmed.ends_with(&c.token))
            .map(|c| c.token.len())
            .max()
        {
            return Some(trimmed.len() - tok_len);
        }
    }
    None
}

fn chip_len_at(after: &str, chips: &[InlineChip]) -> Option<usize> {
    chips
        .iter()
        .filter(|c| after.starts_with(&c.token))
        .map(|c| c.token.len())
        .max()
}

/// Synchronizes `model.input_cursor` with `model.effective_input_cursor()` and returns the byte offset.
pub fn sync_cursor(model: &mut UiModel) -> usize {
    let c = model.effective_input_cursor();
    model.input_cursor = c;
    model.input_tracked_len = model.input_buffer.len();
    c
}

/// Clears `input_buffer`, resets cursor and slash popup selection, and marks input activity.
pub fn clear_input_buffer(model: &mut UiModel) {
    model.input_buffer.clear();
    model.input_cursor = 0;
    model.input_tracked_len = 0;
    model.input_preferred_col = None;
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

/// Replaces `input_buffer` with `text`, placing the cursor at the end and marking activity.
pub fn replace_input_buffer(model: &mut UiModel, text: String) {
    apply_input_text(model, text);
    end_history_browsing(model);
}

/// Inserts a single `char` at the current cursor byte offset and advances the cursor.
pub fn insert_char_at_cursor(model: &mut UiModel, ch: char) {
    let cur = sync_cursor(model);
    model.input_buffer.insert(cur, ch);
    model.input_cursor = cur + ch.len_utf8();
    model.input_tracked_len = model.input_buffer.len();
    model.input_preferred_col = None;
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

/// Inserts `s` at the current cursor byte offset and advances the cursor by `s.len()`.
pub fn insert_str_at_cursor(model: &mut UiModel, s: &str) {
    let cur = sync_cursor(model);
    model.input_buffer.insert_str(cur, s);
    model.input_cursor = cur + s.len();
    model.input_tracked_len = model.input_buffer.len();
    model.input_preferred_col = None;
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

/// Moves the cursor one character (or one inline chip token) to the left.
pub fn move_cursor_left(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur == 0 {
        return;
    }
    let before = &model.input_buffer[..cur];
    let next = if let Some(tok_len) = model
        .chips
        .iter()
        .filter(|c| before.ends_with(&c.token))
        .map(|c| c.token.len())
        .max()
    {
        cur - tok_len
    } else {
        before.char_indices().next_back().map_or(0, |(i, _)| i)
    };
    model.set_input_cursor(next);
}

/// Moves the cursor one character (or one inline chip token) to the right.
pub fn move_cursor_right(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur >= model.input_buffer.len() {
        return;
    }
    let after = &model.input_buffer[cur..];
    let next = if let Some(tok_len) = chip_len_at(after, &model.chips) {
        cur + tok_len
    } else {
        let step = after.chars().next().map_or(0, char::len_utf8);
        cur + step
    };
    model.set_input_cursor(next);
}

/// Jumps the cursor left across trailing non-word characters and the preceding word (`Alt+Left` / `Ctrl+Left`).
pub fn move_cursor_word_left(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur == 0 {
        return;
    }
    let before = &model.input_buffer[..cur];
    let mut iter = before.char_indices().rev().peekable();
    while let Some(&(_, ch)) = iter.peek() {
        if is_word_char(ch) {
            break;
        }
        iter.next();
    }
    let mut next = 0;
    for (idx, ch) in iter {
        if !is_word_char(ch) {
            next = idx + ch.len_utf8();
            break;
        }
    }
    model.set_input_cursor(next);
}

/// Jumps the cursor right to the end of the current or next word (`Alt+Right` / `Ctrl+Right`).
pub fn move_cursor_word_right(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur >= model.input_buffer.len() {
        return;
    }
    let after = &model.input_buffer[cur..];
    let mut iter = after.char_indices().peekable();
    let first_is_word = iter.peek().is_some_and(|&(_, ch)| is_word_char(ch));
    if !first_is_word {
        while let Some(&(_, ch)) = iter.peek() {
            if is_word_char(ch) {
                break;
            }
            iter.next();
        }
    }
    while let Some(&(_, ch)) = iter.peek() {
        if !is_word_char(ch) {
            break;
        }
        iter.next();
    }
    let next = iter
        .peek()
        .map_or(model.input_buffer.len(), |&(idx, _)| cur + idx);
    model.set_input_cursor(next);
}

/// Moves the cursor to the start of the current line.
pub fn move_cursor_home(model: &mut UiModel) {
    let cur = sync_cursor(model);
    let line_start = model.input_buffer[..cur].rfind('\n').map_or(0, |i| i + 1);
    model.set_input_cursor(line_start);
}

/// Moves the cursor to the end of the current line.
pub fn move_cursor_end(model: &mut UiModel) {
    let cur = sync_cursor(model);
    let line_end = model.input_buffer[cur..]
        .find('\n')
        .map_or(model.input_buffer.len(), |rel| cur + rel);
    model.set_input_cursor(line_end);
}

/// Moves the cursor one line up preserving sticky character column; returns `false` if already on line 0.
pub fn move_cursor_up_line(model: &mut UiModel) -> bool {
    let cur = sync_cursor(model);
    let Some(prev_nl) = model.input_buffer[..cur].rfind('\n') else {
        return false;
    };
    let cur_line_start = prev_nl + 1;
    let col_chars = model
        .input_preferred_col
        .unwrap_or_else(|| model.input_buffer[cur_line_start..cur].chars().count());
    let prev_line_start = model.input_buffer[..prev_nl]
        .rfind('\n')
        .map_or(0, |i| i + 1);
    let prev_line = &model.input_buffer[prev_line_start..prev_nl];
    let rel = byte_offset_for_char_col(prev_line, col_chars);
    model.set_input_cursor(prev_line_start + rel);
    model.input_preferred_col = Some(col_chars);
    true
}

/// Moves the cursor one line down preserving sticky character column; returns `false` if already on the last line.
pub fn move_cursor_down_line(model: &mut UiModel) -> bool {
    let cur = sync_cursor(model);
    let Some(rel_nl) = model.input_buffer[cur..].find('\n') else {
        return false;
    };
    let cur_line_start = model.input_buffer[..cur].rfind('\n').map_or(0, |i| i + 1);
    let col_chars = model
        .input_preferred_col
        .unwrap_or_else(|| model.input_buffer[cur_line_start..cur].chars().count());
    let next_line_start = cur + rel_nl + 1;
    let next_line_end = model.input_buffer[next_line_start..]
        .find('\n')
        .map_or(model.input_buffer.len(), |r| next_line_start + r);
    let next_line = &model.input_buffer[next_line_start..next_line_end];
    let rel = byte_offset_for_char_col(next_line, col_chars);
    model.set_input_cursor(next_line_start + rel);
    model.input_preferred_col = Some(col_chars);
    true
}

/// Deletes one character (or an entire inline chip token) immediately before the cursor.
pub fn backspace_at_cursor(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur == 0 {
        return;
    }
    let start = if let Some(chip_start) = chip_start_before(&model.input_buffer, &model.chips, cur)
    {
        chip_start
    } else {
        model.input_buffer[..cur]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    };
    model.input_buffer.drain(start..cur);
    model.input_cursor = start;
    model.input_tracked_len = model.input_buffer.len();
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

/// Deletes one character (or an entire inline chip token) immediately at/after the cursor (`Delete`).
pub fn delete_forward_at_cursor(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur >= model.input_buffer.len() {
        return;
    }
    let end = if let Some(tok_len) = chip_len_at(&model.input_buffer[cur..], &model.chips) {
        cur + tok_len
    } else {
        let step = model.input_buffer[cur..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        cur + step
    };
    model.input_buffer.drain(cur..end);
    model.input_cursor = cur;
    model.input_tracked_len = model.input_buffer.len();
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

/// Deletes the word, punctuation run, chip token, or newline immediately before the cursor (`Ctrl+W`).
pub fn delete_word_left_at_cursor(model: &mut UiModel) {
    let cur = sync_cursor(model);
    if cur == 0 {
        return;
    }
    let start = if model.input_buffer[..cur].ends_with('\n') {
        cur - 1
    } else {
        let mut word_end = cur;
        for (idx, ch) in model.input_buffer[..cur].char_indices().rev() {
            if ch == ' ' || ch == '\t' {
                word_end = idx;
            } else {
                break;
            }
        }
        if word_end == 0 || model.input_buffer[..word_end].ends_with('\n') {
            word_end
        } else if let Some(tok_len) = model
            .chips
            .iter()
            .filter(|c| model.input_buffer[..word_end].ends_with(&c.token))
            .map(|c| c.token.len())
            .max()
        {
            word_end - tok_len
        } else {
            let last_is_word = model.input_buffer[..word_end]
                .chars()
                .next_back()
                .is_some_and(is_word_char);
            let mut s = 0;
            for (idx, ch) in model.input_buffer[..word_end].char_indices().rev() {
                if ch == '\n' || ch == ' ' || ch == '\t' || is_word_char(ch) != last_is_word {
                    s = idx + ch.len_utf8();
                    break;
                }
            }
            s
        }
    };
    model.input_buffer.drain(start..cur);
    model.input_cursor = start;
    model.input_tracked_len = model.input_buffer.len();
    model.slash_cursor = 0;
    model.last_input_activity_tick = model.anim_tick;
    end_history_browsing(model);
}

impl UiModel {
    /// Records a submitted non-empty `1:CHAT` input (deduping consecutive repeats, capped at 200) and resets browsing.
    pub fn push_input_history(&mut self, text: &str) {
        end_history_browsing(self);
        if text.trim().is_empty() {
            return;
        }
        if self.input_history.last().is_some_and(|last| last == text) {
            return;
        }
        self.input_history.push(text.to_string());
        if self.input_history.len() > INPUT_HISTORY_CAP {
            let excess = self.input_history.len() - INPUT_HISTORY_CAP;
            self.input_history.drain(..excess);
        }
    }

    /// Recalls an older entry from `input_history` when the caret is on the first line; returns `true` if handled.
    pub fn history_prev(&mut self) -> bool {
        if self.input_history.is_empty() {
            return false;
        }
        let cur = sync_cursor(self);
        if self.input_buffer[..cur].contains('\n') {
            return false;
        }
        let next_idx = match self.input_history_idx {
            None => {
                self.input_history_draft = self.input_buffer.clone();
                self.input_history.len() - 1
            }
            Some(0) => return true,
            Some(idx) => idx.saturating_sub(1).min(self.input_history.len() - 1),
        };
        let entry = self.input_history[next_idx].clone();
        self.input_history_idx = Some(next_idx);
        self.slash_cursor = 0;
        apply_input_text(self, entry);
        true
    }

    /// Moves forward through `input_history` or restores `input_history_draft` when on the last line; returns `true` if handled.
    pub fn history_next(&mut self) -> bool {
        let Some(idx) = self.input_history_idx else {
            return false;
        };
        let cur = sync_cursor(self);
        if self.input_buffer[cur..].contains('\n') {
            return false;
        }
        self.slash_cursor = 0;
        if idx + 1 < self.input_history.len() {
            let next_idx = idx + 1;
            let entry = self.input_history[next_idx].clone();
            self.input_history_idx = Some(next_idx);
            apply_input_text(self, entry);
        } else {
            let draft = std::mem::take(&mut self.input_history_draft);
            self.input_history_idx = None;
            apply_input_text(self, draft);
        }
        true
    }
}

/// Maps `(buf, byte_cursor)` to `(line_index, byte_offset_within_that_line)` over `buf.split('\n')`.
pub fn cursor_line_and_byte_offset(buf: &str, byte_cursor: usize) -> (usize, usize) {
    let mut clamped = byte_cursor.min(buf.len());
    while clamped > 0 && !buf.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let prefix = &buf[..clamped];
    let line_idx = prefix.bytes().filter(|&b| b == b'\n').count();
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    (line_idx, clamped - line_start)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::AppConfig;
    use crate::loadout_bridge::{BridgeState, Budget, Loadout};
    use crate::tui::state::ActiveScreen;
    use crate::ImageAttachment;

    fn test_model() -> UiModel {
        let state = BridgeState {
            target: ".".into(),
            adapters: Vec::new(),
            loadout: Loadout {
                schema_version: 1,
                adapter: "codex".into(),
                preset: "default".into(),
                packs: Vec::new(),
                disabled_skills: Vec::new(),
                rules: BTreeMap::new(),
                context: BTreeMap::new(),
                custom_skills: Vec::new(),
                custom_rules: Vec::new(),
            },
            working_context: String::new(),
            budget: Budget {
                enabled_core: 0,
                total_core: 0,
                enabled_pack_skills: 0,
                total_pack_skills: 0,
                custom_skills: 0,
                catalog_tokens: 0,
                policy_tokens: 0,
                working_context_tokens: 0,
                working_context_lines: 0,
                total_startup_tokens: 100,
                soft_ceiling: 1000,
                fill_ratio: 0.1,
                status: "OK".into(),
            },
            core_groups: Vec::new(),
            packs: BTreeMap::new(),
            rule_defs: Vec::new(),
            context_defs: Vec::new(),
            presets: Vec::new(),
        };
        UiModel::new(
            ActiveScreen::Chat,
            AppConfig::default_with_presets(),
            Vec::new(),
            state,
        )
    }

    #[test]
    fn utf8_left_right_and_mid_word_insertion() {
        let mut m = test_model();
        insert_str_at_cursor(&mut m, "привет");
        assert_eq!(m.input_cursor, "привет".len());

        move_cursor_left(&mut m);
        move_cursor_left(&mut m);
        assert_eq!(&m.input_buffer[..m.input_cursor], "прив");

        insert_char_at_cursor(&mut m, '!');
        assert_eq!(m.input_buffer, "прив!ет");
        assert_eq!(&m.input_buffer[m.input_cursor..], "ет");

        move_cursor_right(&mut m);
        assert_eq!(&m.input_buffer[m.input_cursor..], "т");
    }

    #[test]
    fn word_jumps_across_russian_words() {
        let mut m = test_model();
        replace_input_buffer(&mut m, "привет мир тест".into());

        move_cursor_word_left(&mut m);
        assert_eq!(&m.input_buffer[m.input_cursor..], "тест");
        move_cursor_word_left(&mut m);
        assert_eq!(&m.input_buffer[m.input_cursor..], "мир тест");
        move_cursor_word_left(&mut m);
        assert_eq!(m.input_cursor, 0);

        move_cursor_word_right(&mut m);
        assert_eq!(&m.input_buffer[..m.input_cursor], "привет");
        move_cursor_word_right(&mut m);
        assert_eq!(&m.input_buffer[..m.input_cursor], "привет мир");
        move_cursor_word_right(&mut m);
        assert_eq!(m.input_cursor, m.input_buffer.len());
    }

    #[test]
    fn backspace_forward_delete_and_ctrl_w_mid_string() {
        let mut m = test_model();
        replace_input_buffer(&mut m, "alpha beta gamma".into());
        move_cursor_word_left(&mut m);
        assert_eq!(&m.input_buffer[m.input_cursor..], "gamma");

        backspace_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "alpha betagamma");

        delete_forward_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "alpha betaamma");

        delete_word_left_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "alpha amma");
        assert_eq!(m.input_cursor, "alpha ".len());
    }

    #[test]
    fn multiline_up_down_preserves_char_column_and_line_offset() {
        let mut m = test_model();
        replace_input_buffer(&mut m, "первая строка\nкорот\nтретья линия".into());
        move_cursor_home(&mut m);
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (2, 0)
        );

        for _ in 0..8 {
            move_cursor_right(&mut m);
        }
        assert!(move_cursor_up_line(&mut m));
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (1, "корот".len())
        );

        assert!(move_cursor_up_line(&mut m));
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (0, "первая с".len())
        );
        assert!(!move_cursor_up_line(&mut m));

        assert!(move_cursor_down_line(&mut m));
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (1, "корот".len())
        );
        assert!(move_cursor_down_line(&mut m));
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (2, "третья л".len())
        );
        assert!(!move_cursor_down_line(&mut m));
    }

    #[test]
    fn caret_solid_while_typing_and_blinks_when_idle() {
        let mut m = test_model();
        m.anim_tick = 100;
        insert_char_at_cursor(&mut m, 'a');
        assert!(m.is_caret_visible());

        m.anim_tick = 106;
        assert!(m.is_caret_visible());

        m.anim_tick = 107;
        assert!(!m.is_caret_visible());

        m.anim_tick = 112;
        assert!(m.is_caret_visible());
    }

    #[test]
    fn chip_navigation_and_deletion_are_atomic() {
        let mut m = test_model();
        insert_str_at_cursor(&mut m, "look");
        let tok = m.attach_image_chip(ImageAttachment {
            path: "/tmp/a.png".into(),
            filename: "a.png".into(),
            mime_type: "image/png".into(),
            byte_len: 42,
        });
        assert_eq!(tok, "[IMAGE_1]");
        assert_eq!(m.input_buffer, "look [IMAGE_1] ");

        move_cursor_left(&mut m);
        move_cursor_left(&mut m);
        assert_eq!(&m.input_buffer[m.input_cursor..], "[IMAGE_1] ");

        delete_forward_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "look  ");

        replace_input_buffer(&mut m, "look [IMAGE_1] ".into());
        backspace_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "look ");
    }

    #[test]
    fn input_history_push_dedup_and_cap() {
        let mut m = test_model();
        m.input_history_idx = Some(0);
        m.input_history_draft = "stale".into();

        m.push_input_history("   ");
        assert!(m.input_history.is_empty());
        assert_eq!(m.input_history_idx, None);
        assert!(m.input_history_draft.is_empty());

        m.push_input_history("first");
        m.push_input_history("first");
        m.push_input_history("  keep raw  ");
        m.push_input_history("first");
        assert_eq!(m.input_history, vec!["first", "  keep raw  ", "first"]);

        let mut capped = test_model();
        for i in 0..205 {
            capped.push_input_history(&format!("entry-{i}"));
        }
        assert_eq!(capped.input_history.len(), 200);
        assert_eq!(
            capped.input_history.first().map(String::as_str),
            Some("entry-5")
        );
        assert_eq!(
            capped.input_history.last().map(String::as_str),
            Some("entry-204")
        );
    }

    #[test]
    fn input_history_prev_next_and_draft_restore() {
        let mut m = test_model();
        assert!(!m.history_prev());
        assert!(!m.history_next());

        m.push_input_history("one");
        m.push_input_history("!git status");
        m.push_input_history("/help");
        replace_input_buffer(&mut m, "wip draft".into());

        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "/help");
        assert_eq!(m.input_cursor, "/help".len());
        assert_eq!(m.input_history_idx, Some(2));
        assert_eq!(m.input_history_draft, "wip draft");

        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "!git status");
        assert_eq!(m.input_history_idx, Some(1));

        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "one");
        assert_eq!(m.input_history_idx, Some(0));

        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "one");
        assert_eq!(m.input_history_idx, Some(0));

        assert!(m.history_next());
        assert_eq!(m.input_buffer, "!git status");
        assert_eq!(m.input_history_idx, Some(1));

        assert!(m.history_next());
        assert_eq!(m.input_buffer, "/help");
        assert_eq!(m.input_history_idx, Some(2));

        assert!(m.history_next());
        assert_eq!(m.input_buffer, "wip draft");
        assert_eq!(m.input_cursor, "wip draft".len());
        assert_eq!(m.input_history_idx, None);
        assert!(m.input_history_draft.is_empty());

        assert!(!m.history_next());
    }

    #[test]
    fn input_history_multiline_caret_movement_takes_precedence() {
        let mut m = test_model();
        m.push_input_history("older");
        m.push_input_history("top\nbottom");
        replace_input_buffer(&mut m, "line1\nline2".into());

        assert!(!m.history_prev());
        assert_eq!(m.input_buffer, "line1\nline2");

        assert!(move_cursor_up_line(&mut m));
        assert_eq!(
            cursor_line_and_byte_offset(&m.input_buffer, m.input_cursor),
            (0, "line1".len())
        );

        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "top\nbottom");
        assert_eq!(m.input_history_idx, Some(1));
        assert_eq!(m.input_cursor, "top\nbottom".len());

        assert!(!m.history_prev());
        assert!(move_cursor_up_line(&mut m));
        assert!(m.history_prev());
        assert_eq!(m.input_buffer, "older");
        assert_eq!(m.input_history_idx, Some(0));

        assert!(m.history_next());
        assert_eq!(m.input_buffer, "top\nbottom");
        assert!(move_cursor_up_line(&mut m));
        assert!(!m.history_next());
        assert!(move_cursor_down_line(&mut m));
        assert!(m.history_next());
        assert_eq!(m.input_buffer, "line1\nline2");
        assert_eq!(m.input_history_idx, None);
    }

    #[test]
    fn input_history_editing_ends_browsing() {
        let mut m = test_model();
        m.push_input_history("alpha beta");

        replace_input_buffer(&mut m, "draft".into());
        assert!(m.history_prev());
        insert_char_at_cursor(&mut m, '!');
        assert_eq!(m.input_buffer, "alpha beta!");
        assert_eq!(m.input_history_idx, None);
        assert!(!m.history_next());

        assert!(m.history_prev());
        backspace_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "alpha bet");
        assert_eq!(m.input_history_idx, None);

        assert!(m.history_prev());
        move_cursor_home(&mut m);
        assert_eq!(m.input_history_idx, Some(0));
        delete_forward_at_cursor(&mut m);
        assert_eq!(m.input_buffer, "lpha beta");
        assert_eq!(m.input_history_idx, None);

        assert!(m.history_prev());
        assert!(m.paste_text_into_input(" gamma").is_none());
        assert_eq!(m.input_buffer, "alpha beta gamma");
        assert_eq!(m.input_history_idx, None);

        assert!(m.history_prev());
        clear_input_buffer(&mut m);
        assert!(m.input_buffer.is_empty());
        assert_eq!(m.input_history_idx, None);
    }
}
