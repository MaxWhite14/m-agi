//! Configurable chat keyboard shortcuts, multi-stroke matching, and live key recorder.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// User-configurable chat actions bound to keyboard chords or short key sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChatAction {
    ClearInput,
    InsertNewline,
    DeleteWord,
    DeleteForward,
    WordLeft,
    WordRight,
    LineHome,
    LineEnd,
    PasteClipboard,
    ToggleChips,
    ToggleThinking,
    CopyChat,
    ClearChat,
    CancelStream,
    CloseSession,
    NewSession,
    PrevSession,
    NextSession,
    Session1,
    Session2,
    Session3,
    Session4,
    Session5,
    Session6,
    Session7,
    Session8,
    Session9,
}

impl ChatAction {
    /// Returns all chat actions in canonical display order.
    pub const fn all() -> [Self; 27] {
        [
            Self::ClearInput,
            Self::InsertNewline,
            Self::DeleteWord,
            Self::DeleteForward,
            Self::WordLeft,
            Self::WordRight,
            Self::LineHome,
            Self::LineEnd,
            Self::PasteClipboard,
            Self::ToggleChips,
            Self::ToggleThinking,
            Self::CopyChat,
            Self::ClearChat,
            Self::CancelStream,
            Self::CloseSession,
            Self::NewSession,
            Self::PrevSession,
            Self::NextSession,
            Self::Session1,
            Self::Session2,
            Self::Session3,
            Self::Session4,
            Self::Session5,
            Self::Session6,
            Self::Session7,
            Self::Session8,
            Self::Session9,
        ]
    }

    /// Parses a persisted snake_case action identifier.
    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim() {
            "clear_input" => Some(Self::ClearInput),
            "insert_newline" => Some(Self::InsertNewline),
            "delete_word" => Some(Self::DeleteWord),
            "delete_forward" => Some(Self::DeleteForward),
            "word_left" => Some(Self::WordLeft),
            "word_right" => Some(Self::WordRight),
            "line_home" => Some(Self::LineHome),
            "line_end" => Some(Self::LineEnd),
            "paste_clipboard" => Some(Self::PasteClipboard),
            "toggle_chips" => Some(Self::ToggleChips),
            "toggle_thinking" => Some(Self::ToggleThinking),
            "copy_chat" => Some(Self::CopyChat),
            "clear_chat" => Some(Self::ClearChat),
            "cancel_stream" => Some(Self::CancelStream),
            "close_session" => Some(Self::CloseSession),
            "new_session" => Some(Self::NewSession),
            "prev_session" => Some(Self::PrevSession),
            "next_session" => Some(Self::NextSession),
            "session_1" => Some(Self::Session1),
            "session_2" => Some(Self::Session2),
            "session_3" => Some(Self::Session3),
            "session_4" => Some(Self::Session4),
            "session_5" => Some(Self::Session5),
            "session_6" => Some(Self::Session6),
            "session_7" => Some(Self::Session7),
            "session_8" => Some(Self::Session8),
            "session_9" => Some(Self::Session9),
            _ => None,
        }
    }

    /// Returns the stable TOML configuration key for this action.
    pub const fn id(self) -> &'static str {
        match self {
            Self::ClearInput => "clear_input",
            Self::InsertNewline => "insert_newline",
            Self::DeleteWord => "delete_word",
            Self::DeleteForward => "delete_forward",
            Self::WordLeft => "word_left",
            Self::WordRight => "word_right",
            Self::LineHome => "line_home",
            Self::LineEnd => "line_end",
            Self::PasteClipboard => "paste_clipboard",
            Self::ToggleChips => "toggle_chips",
            Self::ToggleThinking => "toggle_thinking",
            Self::CopyChat => "copy_chat",
            Self::ClearChat => "clear_chat",
            Self::CancelStream => "cancel_stream",
            Self::CloseSession => "close_session",
            Self::NewSession => "new_session",
            Self::PrevSession => "prev_session",
            Self::NextSession => "next_session",
            Self::Session1 => "session_1",
            Self::Session2 => "session_2",
            Self::Session3 => "session_3",
            Self::Session4 => "session_4",
            Self::Session5 => "session_5",
            Self::Session6 => "session_6",
            Self::Session7 => "session_7",
            Self::Session8 => "session_8",
            Self::Session9 => "session_9",
        }
    }

    /// Returns the zero-based session slot index (`0..=8`) for `Session1..=Session9`.
    pub const fn session_index(self) -> Option<usize> {
        match self {
            Self::Session1 => Some(0),
            Self::Session2 => Some(1),
            Self::Session3 => Some(2),
            Self::Session4 => Some(3),
            Self::Session5 => Some(4),
            Self::Session6 => Some(5),
            Self::Session7 => Some(6),
            Self::Session8 => Some(7),
            Self::Session9 => Some(8),
            _ => None,
        }
    }

    /// Maps a zero-based session slot index (`0..=8`) to `Session1..=Session9`.
    pub const fn for_session_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::Session1),
            1 => Some(Self::Session2),
            2 => Some(Self::Session3),
            3 => Some(Self::Session4),
            4 => Some(Self::Session5),
            5 => Some(Self::Session6),
            6 => Some(Self::Session7),
            7 => Some(Self::Session8),
            8 => Some(Self::Session9),
            _ => None,
        }
    }

    /// Returns `true` when the action manages chat sessions rather than editor or log state.
    pub const fn is_session_action(self) -> bool {
        matches!(
            self,
            Self::CloseSession
                | Self::NewSession
                | Self::PrevSession
                | Self::NextSession
                | Self::Session1
                | Self::Session2
                | Self::Session3
                | Self::Session4
                | Self::Session5
                | Self::Session6
                | Self::Session7
                | Self::Session8
                | Self::Session9
        )
    }

    /// Returns the localized UI category badge for grouping shortcuts in settings.
    pub fn category_ru(self) -> &'static str {
        match self {
            Self::ClearInput
            | Self::InsertNewline
            | Self::DeleteWord
            | Self::DeleteForward
            | Self::WordLeft
            | Self::WordRight
            | Self::LineHome
            | Self::LineEnd => crate::i18n::tr("INPUT & CURSOR", "ВВОД И КУРСОР"),
            Self::PasteClipboard
            | Self::ToggleChips
            | Self::ToggleThinking
            | Self::CopyChat
            | Self::ClearChat
            | Self::CancelStream => crate::i18n::tr("CHAT & CLIPBOARD", "ЧАТ И БУФЕР"),
            Self::CloseSession
            | Self::NewSession
            | Self::PrevSession
            | Self::NextSession
            | Self::Session1
            | Self::Session2
            | Self::Session3
            | Self::Session4
            | Self::Session5
            | Self::Session6
            | Self::Session7
            | Self::Session8
            | Self::Session9 => crate::i18n::tr("CHAT SESSIONS", "СЕССИИ ЧАТА"),
        }
    }

    /// Returns the localized UI title shown in the shortcut settings modal.
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::ClearInput => {
                crate::i18n::tr("Clear entire input line", "Стереть всю строку ввода")
            }
            Self::InsertNewline => crate::i18n::tr(
                "Insert newline (multi-line input)",
                "Перенос строки (многострочный ввод)",
            ),
            Self::DeleteWord => crate::i18n::tr(
                "Delete word left of cursor",
                "Удалить слово слева от курсора",
            ),
            Self::DeleteForward => crate::i18n::tr(
                "Delete character right of cursor",
                "Удалить символ справа от курсора",
            ),
            Self::WordLeft => crate::i18n::tr("Move cursor one word left", "Курсор на слово влево"),
            Self::WordRight => {
                crate::i18n::tr("Move cursor one word right", "Курсор на слово вправо")
            }
            Self::LineHome => {
                crate::i18n::tr("Move cursor to start of line", "Курсор в начало строки")
            }
            Self::LineEnd => crate::i18n::tr("Move cursor to end of line", "Курсор в конец строки"),
            Self::PasteClipboard => crate::i18n::tr(
                "Paste from clipboard ([IMAGE_N] / [PASTE_N])",
                "Вставить из буфера ([IMAGE_N] / [PASTE_N])",
            ),
            Self::ToggleChips => crate::i18n::tr(
                "Expand / collapse inline chips",
                "Развернуть / свернуть чипы",
            ),
            Self::ToggleThinking => {
                crate::i18n::tr("Show / hide thinking", "Показать / скрыть thinking")
            }
            Self::CopyChat => crate::i18n::tr(
                "Copy selection / last reply",
                "Скопировать выделение / ответ",
            ),
            Self::ClearChat => crate::i18n::tr(
                "Clear current session chat log",
                "Очистить историю текущей сессии",
            ),
            Self::CancelStream => crate::i18n::tr(
                "Stop reply / script / clear selection",
                "Остановить ответ / скрипт / сброс",
            ),
            Self::CloseSession => {
                crate::i18n::tr("Close active chat session", "Удалить активную сессию чата")
            }
            Self::NewSession => {
                crate::i18n::tr("Create new chat session", "Создать новую сессию чата")
            }
            Self::PrevSession => crate::i18n::tr("Previous chat session", "Предыдущая сессия чата"),
            Self::NextSession => crate::i18n::tr("Next chat session", "Следующая сессия чата"),
            Self::Session1 => crate::i18n::tr(
                "Chat session #1 (switch / create)",
                "Сессия чата #1 (переключить / создать)",
            ),
            Self::Session2 => crate::i18n::tr(
                "Chat session #2 (switch / create)",
                "Сессия чата #2 (переключить / создать)",
            ),
            Self::Session3 => crate::i18n::tr(
                "Chat session #3 (switch / create)",
                "Сессия чата #3 (переключить / создать)",
            ),
            Self::Session4 => crate::i18n::tr(
                "Chat session #4 (switch / create)",
                "Сессия чата #4 (переключить / создать)",
            ),
            Self::Session5 => crate::i18n::tr(
                "Chat session #5 (switch / create)",
                "Сессия чата #5 (переключить / создать)",
            ),
            Self::Session6 => crate::i18n::tr(
                "Chat session #6 (switch / create)",
                "Сессия чата #6 (переключить / создать)",
            ),
            Self::Session7 => crate::i18n::tr(
                "Chat session #7 (switch / create)",
                "Сессия чата #7 (переключить / создать)",
            ),
            Self::Session8 => crate::i18n::tr(
                "Chat session #8 (switch / create)",
                "Сессия чата #8 (переключить / создать)",
            ),
            Self::Session9 => crate::i18n::tr(
                "Chat session #9 (switch / create)",
                "Сессия чата #9 (переключить / создать)",
            ),
        }
    }

    /// Returns the localized UI description explaining what the action does.
    pub fn description_ru(self) -> &'static str {
        match self {
            Self::ClearInput => crate::i18n::tr(
                "Clears all text in the chat input box (fallback: Ctrl+U).",
                "Полностью очищает текущий текст в поле ввода чата (резерв: Ctrl+U).",
            ),
            Self::InsertNewline => crate::i18n::tr(
                "Inserts a newline in INPUT without sending (fallback in standard terminals: Alt+Enter / Ctrl+J).",
                "Вставляет новую строку в поле INPUT без отправки сообщения (резерв в обычных терминалах: Alt+Enter / Ctrl+J).",
            ),
            Self::DeleteWord => crate::i18n::tr(
                "Deletes one word left of the cursor in INPUT (fallback: Ctrl+Backspace / Alt+Backspace).",
                "Удаляет одно слово слева от курсора в поле ввода (резерв: Ctrl+Backspace / Alt+Backspace).",
            ),
            Self::DeleteForward => crate::i18n::tr(
                "Deletes one character right of the cursor in INPUT.",
                "Удаляет один символ справа от курсора в поле ввода.",
            ),
            Self::WordLeft => crate::i18n::tr(
                "Moves cursor one word left in INPUT (fallback: Ctrl+Left / Alt+B).",
                "Перемещает курсор на одно слово влево в поле ввода (резерв: Ctrl+Left / Alt+B).",
            ),
            Self::WordRight => crate::i18n::tr(
                "Moves cursor one word right in INPUT (fallback: Ctrl+Right / Alt+F).",
                "Перемещает курсор на одно слово вправо в поле ввода (резерв: Ctrl+Right / Alt+F).",
            ),
            Self::LineHome => crate::i18n::tr(
                "Moves cursor to the start of the current input line (fallback: Ctrl+A).",
                "Перемещает курсор в начало текущей строки ввода (резерв: Ctrl+A).",
            ),
            Self::LineEnd => crate::i18n::tr(
                "Moves cursor to the end of the current input line.",
                "Перемещает курсор в конец текущей строки ввода.",
            ),
            Self::PasteClipboard => crate::i18n::tr(
                "Reads image or text from system clipboard and collapses large pastes into chips (fallback: Alt+V).",
                "Читает изображение или текст из системного буфера обмена и сворачивает большие вставки в чипы (резерв: Alt+V).",
            ),
            Self::ToggleChips => crate::i18n::tr(
                "Toggles expansion of [IMAGE_N] and [PASTE_N] blocks in input or the last message.",
                "Переключает раскрытие вложенных блоков [IMAGE_N] и [PASTE_N] в вводе или последнем сообщении.",
            ),
            Self::ToggleThinking => crate::i18n::tr(
                "Expands or hides model reasoning (thinking) in chat while streaming and in history.",
                "Разворачивает или скрывает рассуждения (thinking) модели в чате во время ответа и в истории.",
            ),
            Self::CopyChat => crate::i18n::tr(
                "Copies active chat text selection or the last agent reply to the system clipboard.",
                "Копирует активное выделение текста чата или последний ответ агента в системный буфер.",
            ),
            Self::ClearChat => crate::i18n::tr(
                "Clears the visible message log of the current session on 1:CHAT.",
                "Очищает визуальный лог сообщений текущей сессии на экране 1:CHAT.",
            ),
            Self::CancelStream => crate::i18n::tr(
                "Clears text selection, closes popups, or cancels active response streaming.",
                "Снимает выделение текста, закрывает подсказку или прерывает активную генерацию ответа.",
            ),
            Self::CloseSession => crate::i18n::tr(
                "Closes the active chat session and switches to an adjacent one.",
                "Удаляет активную сессию чата и переключается на соседнюю.",
            ),
            Self::NewSession => crate::i18n::tr(
                "Creates a new empty chat session (fallback: Alt++).",
                "Создаёт новую пустую сессию чата (резерв: Alt++).",
            ),
            Self::PrevSession => crate::i18n::tr(
                "Switches chat to the previous open session.",
                "Переключает чат на предыдущую открытую сессию.",
            ),
            Self::NextSession => crate::i18n::tr(
                "Switches chat to the next open session.",
                "Переключает чат на следующую открытую сессию.",
            ),
            Self::Session1 => crate::i18n::tr(
                "Switches to session #1 or creates missing slots.",
                "Переключается на сессию #1 или создаёт недостающие слоты.",
            ),
            Self::Session2 => crate::i18n::tr(
                "Switches to session #2 or creates missing slots.",
                "Переключается на сессию #2 или создаёт недостающие слоты.",
            ),
            Self::Session3 => crate::i18n::tr(
                "Switches to session #3 or creates missing slots.",
                "Переключается на сессию #3 или создаёт недостающие слоты.",
            ),
            Self::Session4 => crate::i18n::tr(
                "Switches to session #4 or creates missing slots.",
                "Переключается на сессию #4 или создаёт недостающие слоты.",
            ),
            Self::Session5 => crate::i18n::tr(
                "Switches to session #5 or creates missing slots.",
                "Переключается на сессию #5 или создаёт недостающие слоты.",
            ),
            Self::Session6 => crate::i18n::tr(
                "Switches to session #6 or creates missing slots.",
                "Переключается на сессию #6 или создаёт недостающие слоты.",
            ),
            Self::Session7 => crate::i18n::tr(
                "Switches to session #7 or creates missing slots.",
                "Переключается на сессию #7 или создаёт недостающие слоты.",
            ),
            Self::Session8 => crate::i18n::tr(
                "Switches to session #8 or creates missing slots.",
                "Переключается на сессию #8 или создаёт недостающие слоты.",
            ),
            Self::Session9 => crate::i18n::tr(
                "Switches to session #9 or creates missing slots.",
                "Переключается на сессию #9 или создаёт недостающие слоты.",
            ),
        }
    }

    /// Returns the built-in default keyboard binding for this action.
    pub fn default_binding(self) -> ShortcutBinding {
        match self {
            Self::ClearInput => ShortcutBinding::single(KeyCode::Delete, KeyModifiers::CONTROL),
            Self::InsertNewline => ShortcutBinding::single(KeyCode::Enter, KeyModifiers::SHIFT),
            Self::DeleteWord => ShortcutBinding::single(KeyCode::Char('w'), KeyModifiers::CONTROL),
            Self::DeleteForward => ShortcutBinding::single(KeyCode::Delete, KeyModifiers::NONE),
            Self::WordLeft => ShortcutBinding::single(KeyCode::Left, KeyModifiers::ALT),
            Self::WordRight => ShortcutBinding::single(KeyCode::Right, KeyModifiers::ALT),
            Self::LineHome => ShortcutBinding::single(KeyCode::Home, KeyModifiers::NONE),
            Self::LineEnd => ShortcutBinding::single(KeyCode::End, KeyModifiers::NONE),
            Self::PasteClipboard => {
                ShortcutBinding::single(KeyCode::Char('v'), KeyModifiers::CONTROL)
            }
            Self::ToggleChips => ShortcutBinding::single(KeyCode::Char('e'), KeyModifiers::CONTROL),
            Self::ToggleThinking => {
                ShortcutBinding::single(KeyCode::Char('o'), KeyModifiers::CONTROL)
            }
            Self::CopyChat => ShortcutBinding::single(KeyCode::Char('y'), KeyModifiers::CONTROL),
            Self::ClearChat => ShortcutBinding::single(KeyCode::Char('l'), KeyModifiers::CONTROL),
            Self::CancelStream => ShortcutBinding::single(KeyCode::Esc, KeyModifiers::NONE),
            Self::CloseSession => ShortcutBinding::single(KeyCode::Char('-'), KeyModifiers::ALT),
            Self::NewSession => ShortcutBinding::single(KeyCode::Char('='), KeyModifiers::ALT),
            Self::PrevSession => ShortcutBinding::single(KeyCode::Char('['), KeyModifiers::ALT),
            Self::NextSession => ShortcutBinding::single(KeyCode::Char(']'), KeyModifiers::ALT),
            Self::Session1 => ShortcutBinding::single(KeyCode::Char('1'), KeyModifiers::ALT),
            Self::Session2 => ShortcutBinding::single(KeyCode::Char('2'), KeyModifiers::ALT),
            Self::Session3 => ShortcutBinding::single(KeyCode::Char('3'), KeyModifiers::ALT),
            Self::Session4 => ShortcutBinding::single(KeyCode::Char('4'), KeyModifiers::ALT),
            Self::Session5 => ShortcutBinding::single(KeyCode::Char('5'), KeyModifiers::ALT),
            Self::Session6 => ShortcutBinding::single(KeyCode::Char('6'), KeyModifiers::ALT),
            Self::Session7 => ShortcutBinding::single(KeyCode::Char('7'), KeyModifiers::ALT),
            Self::Session8 => ShortcutBinding::single(KeyCode::Char('8'), KeyModifiers::ALT),
            Self::Session9 => ShortcutBinding::single(KeyCode::Char('9'), KeyModifiers::ALT),
        }
    }
}

const TRACKED_MODIFIERS: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SHIFT);

/// Maps Russian JCUKEN letters (lowercase or uppercase) to physical QWERTY lowercase ASCII letters.
pub fn normalize_cyrillic_hotkey_char(c: char) -> Option<char> {
    match c {
        'й' | 'Й' => Some('q'),
        'ц' | 'Ц' => Some('w'),
        'у' | 'У' => Some('e'),
        'к' | 'К' => Some('r'),
        'е' | 'Е' => Some('t'),
        'н' | 'Н' => Some('y'),
        'г' | 'Г' => Some('u'),
        'ш' | 'Ш' => Some('i'),
        'щ' | 'Щ' => Some('o'),
        'з' | 'З' => Some('p'),
        'ф' | 'Ф' => Some('a'),
        'ы' | 'Ы' => Some('s'),
        'в' | 'В' => Some('d'),
        'а' | 'А' => Some('f'),
        'п' | 'П' => Some('g'),
        'р' | 'Р' => Some('h'),
        'о' | 'О' => Some('j'),
        'л' | 'Л' => Some('k'),
        'д' | 'Д' => Some('l'),
        'я' | 'Я' => Some('z'),
        'ч' | 'Ч' => Some('x'),
        'с' | 'С' => Some('c'),
        'м' | 'М' => Some('v'),
        'и' | 'И' => Some('b'),
        'т' | 'Т' => Some('n'),
        'ь' | 'Ь' => Some('m'),
        'х' | 'Х' => Some('['),
        'ъ' | 'Ъ' => Some(']'),
        _ => None,
    }
}

fn normalize_stroke(code: KeyCode, modifiers: KeyModifiers) -> Option<KeyStroke> {
    let mut mods = modifiers & TRACKED_MODIFIERS;
    let normalized_code = match code {
        KeyCode::Modifier(_)
        | KeyCode::Null
        | KeyCode::CapsLock
        | KeyCode::NumLock
        | KeyCode::ScrollLock => return None,
        KeyCode::BackTab => {
            mods |= KeyModifiers::SHIFT;
            KeyCode::Tab
        }
        KeyCode::Char(c) if c.is_ascii_alphabetic() => {
            if c.is_ascii_uppercase() {
                mods |= KeyModifiers::SHIFT;
            }
            KeyCode::Char(c.to_ascii_lowercase())
        }
        KeyCode::Char(c)
            if !c.is_ascii() && mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            if let Some(ascii_lower) = normalize_cyrillic_hotkey_char(c) {
                if c.is_uppercase() {
                    mods |= KeyModifiers::SHIFT;
                }
                KeyCode::Char(ascii_lower)
            } else {
                KeyCode::Char(c)
            }
        }
        other => other,
    };
    Some(KeyStroke {
        code: normalized_code,
        modifiers: mods,
    })
}

/// Normalized single key press with modifier flags (`Ctrl`, `Alt`, `Shift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyStroke {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyStroke {
    /// Converts a crossterm `KeyEvent` into a normalized `KeyStroke`, ignoring bare modifiers.
    pub fn from_key_event(ev: KeyEvent) -> Option<Self> {
        normalize_stroke(ev.code, ev.modifiers)
    }

    /// Counts physical buttons pressed simultaneously (active modifiers + main key).
    pub fn button_count(self) -> usize {
        let mut mods = 0usize;
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            mods += 1;
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            mods += 1;
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            mods += 1;
        }
        mods + 1
    }

    /// Formats the stroke in canonical `Ctrl+Alt+Shift+Key` notation.
    pub fn format_label(self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            parts.push("Alt".to_string());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            parts.push("Shift".to_string());
        }
        let key_name = match self.code {
            KeyCode::Enter => "Enter".to_string(),
            KeyCode::Delete => "Delete".to_string(),
            KeyCode::Backspace => "Backspace".to_string(),
            KeyCode::Tab | KeyCode::BackTab => "Tab".to_string(),
            KeyCode::Esc => "Esc".to_string(),
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Up => "Up".to_string(),
            KeyCode::Down => "Down".to_string(),
            KeyCode::Left => "Left".to_string(),
            KeyCode::Right => "Right".to_string(),
            KeyCode::Home => "Home".to_string(),
            KeyCode::End => "End".to_string(),
            KeyCode::PageUp => "PageUp".to_string(),
            KeyCode::PageDown => "PageDown".to_string(),
            KeyCode::Insert => "Insert".to_string(),
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Char(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
            KeyCode::Char(c) => c.to_string(),
            other => format!("{other:?}"),
        };
        parts.push(key_name);
        parts.join("+")
    }

    /// Parses a single stroke token such as `"Ctrl+Shift+Delete"` or `"K"` case-insensitively.
    pub fn parse_label(token: &str) -> Option<Self> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut parts: Vec<&str> = trimmed.split('+').collect();
        if parts.len() >= 2 && parts.last() == Some(&"") && parts[parts.len() - 2].is_empty() {
            parts.pop();
            if let Some(last) = parts.last_mut() {
                *last = "+";
            }
        }
        let key_part = parts.pop()?;
        if key_part.is_empty() {
            return None;
        }
        let mut modifiers = KeyModifiers::NONE;
        for mod_part in parts {
            match mod_part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= KeyModifiers::CONTROL,
                "alt" | "option" | "meta" => modifiers |= KeyModifiers::ALT,
                "shift" => modifiers |= KeyModifiers::SHIFT,
                _ => return None,
            }
        }
        let lower_key = key_part.trim().to_ascii_lowercase();
        let code = match lower_key.as_str() {
            "enter" | "return" => KeyCode::Enter,
            "del" | "delete" => KeyCode::Delete,
            "bs" | "backspace" => KeyCode::Backspace,
            "tab" => KeyCode::Tab,
            "backtab" => {
                modifiers |= KeyModifiers::SHIFT;
                KeyCode::Tab
            }
            "esc" | "escape" => KeyCode::Esc,
            "space" => KeyCode::Char(' '),
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pgup" | "pageup" | "page_up" => KeyCode::PageUp,
            "pgdn" | "pagedown" | "page_down" => KeyCode::PageDown,
            "ins" | "insert" => KeyCode::Insert,
            "plus" => KeyCode::Char('+'),
            _ => {
                if let Some(num) = lower_key
                    .strip_prefix('f')
                    .and_then(|s| s.parse::<u8>().ok())
                {
                    if (1..=24).contains(&num) {
                        KeyCode::F(num)
                    } else {
                        return None;
                    }
                } else {
                    let key_trimmed = key_part.trim();
                    let mut chars = key_trimmed.chars();
                    let c = chars.next()?;
                    if chars.next().is_some() || c.is_control() {
                        return None;
                    }
                    if c.is_ascii_alphabetic() {
                        KeyCode::Char(c.to_ascii_lowercase())
                    } else {
                        KeyCode::Char(c)
                    }
                }
            }
        };
        Some(Self { code, modifiers })
    }
}

/// One to three key strokes forming a valid shortcut binding within the 3-button budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub strokes: Vec<KeyStroke>,
}

impl ShortcutBinding {
    /// Maximum simultaneous and sequential physical buttons allowed per shortcut.
    pub const MAX_BUTTONS: usize = 3;

    /// Creates a single-stroke shortcut binding with normalized code and modifier flags.
    pub fn single(code: KeyCode, modifiers: KeyModifiers) -> Self {
        let stroke = normalize_stroke(code, modifiers).unwrap_or(KeyStroke {
            code,
            modifiers: modifiers & TRACKED_MODIFIERS,
        });
        Self {
            strokes: vec![stroke],
        }
    }

    /// Returns the total physical button count summed across all strokes in the binding.
    pub fn total_buttons(&self) -> usize {
        self.strokes.iter().map(|s| s.button_count()).sum()
    }

    /// Checks that the binding is non-empty and stays within `MAX_BUTTONS`.
    pub fn is_valid(&self) -> bool {
        !self.strokes.is_empty()
            && self.strokes.len() <= Self::MAX_BUTTONS
            && self.total_buttons() <= Self::MAX_BUTTONS
    }

    /// Formats the binding as space-separated canonical stroke labels.
    pub fn display(&self) -> String {
        self.strokes
            .iter()
            .map(|s| s.format_label())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Parses whitespace-separated key strokes and enforces the 3-button ceiling.
    pub fn parse(raw: &str) -> Option<Self> {
        let strokes: Vec<KeyStroke> = raw
            .split_whitespace()
            .map(KeyStroke::parse_label)
            .collect::<Option<Vec<_>>>()?;
        let binding = Self { strokes };
        binding.is_valid().then_some(binding)
    }
}

/// Result of feeding a `KeyEvent` through `ShortcutMap::match_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchOutcome {
    Matched(ChatAction),
    PendingPrefix,
    NoMatch,
}

/// Active shortcut table mapping each `ChatAction` to a unique `ShortcutBinding`.
#[derive(Debug, Clone)]
pub struct ShortcutMap {
    bindings: BTreeMap<ChatAction, ShortcutBinding>,
}

impl Default for ShortcutMap {
    fn default() -> Self {
        Self::from_overrides(&BTreeMap::new())
    }
}

impl ShortcutMap {
    /// Builds a shortcut map from built-in defaults plus valid TOML overrides.
    pub fn from_overrides(overrides: &BTreeMap<String, String>) -> Self {
        let mut map = Self {
            bindings: ChatAction::all()
                .into_iter()
                .map(|a| (a, a.default_binding()))
                .collect(),
        };
        for (id, raw_binding) in overrides {
            if let (Some(action), Some(binding)) =
                (ChatAction::from_id(id), ShortcutBinding::parse(raw_binding))
            {
                let _ = map.set_binding(action, binding);
            }
        }
        map
    }

    /// Returns the active binding for `action`.
    pub fn binding_for(&self, action: ChatAction) -> &ShortcutBinding {
        self.bindings
            .get(&action)
            .expect("ShortcutMap always contains all ChatAction variants")
    }

    /// Assigns `binding` to `action`, resolving any duplicate by resetting or swapping the prior owner.
    pub fn set_binding(
        &mut self,
        action: ChatAction,
        binding: ShortcutBinding,
    ) -> Option<ChatAction> {
        if self.bindings.get(&action) == Some(&binding) {
            return None;
        }
        let conflict = self
            .bindings
            .iter()
            .find(|(&other, b)| other != action && **b == binding)
            .map(|(&other, _)| other);
        let prev = self.bindings.insert(action, binding.clone());
        if let Some(other) = conflict {
            let other_def = other.default_binding();
            let def_taken = other_def == binding
                || self
                    .bindings
                    .iter()
                    .any(|(&a, b)| a != other && *b == other_def);
            if !def_taken {
                self.bindings.insert(other, other_def);
            } else if let Some(prev_binding) = prev {
                self.bindings.insert(other, prev_binding);
            }
        }
        conflict
    }

    /// Restores `action` to its default binding, swapping if another action currently holds it.
    pub fn reset_action(&mut self, action: ChatAction) {
        let _ = self.set_binding(action, action.default_binding());
    }

    /// Restores all actions to their built-in default bindings.
    pub fn reset_all(&mut self) {
        for action in ChatAction::all() {
            self.bindings.insert(action, action.default_binding());
        }
    }

    /// Exports only non-default bindings keyed by `action.id()`.
    pub fn export_overrides(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for action in ChatAction::all() {
            let binding = self.binding_for(action);
            if *binding != action.default_binding() {
                out.insert(action.id().to_string(), binding.display());
            }
        }
        out
    }

    fn match_trial(&self, trial: &[KeyStroke]) -> MatchOutcome {
        for (&action, binding) in &self.bindings {
            if binding.strokes == trial {
                return MatchOutcome::Matched(action);
            }
        }
        if self
            .bindings
            .values()
            .any(|b| b.strokes.len() > trial.len() && b.strokes.starts_with(trial))
        {
            return MatchOutcome::PendingPrefix;
        }
        MatchOutcome::NoMatch
    }

    fn match_terminal_fallback(&self, stroke: KeyStroke) -> MatchOutcome {
        if self.bindings.values().any(|b| b.strokes == [stroke]) {
            return MatchOutcome::NoMatch;
        }
        if *self.binding_for(ChatAction::InsertNewline)
            == ChatAction::InsertNewline.default_binding()
        {
            let is_alt_enter =
                stroke.code == KeyCode::Enter && stroke.modifiers == KeyModifiers::ALT;
            let is_ctrl_j = matches!(stroke.code, KeyCode::Char('j') | KeyCode::Char('\n'))
                && stroke.modifiers == KeyModifiers::CONTROL;
            if is_alt_enter || is_ctrl_j {
                return MatchOutcome::Matched(ChatAction::InsertNewline);
            }
        }
        if *self.binding_for(ChatAction::ClearInput) == ChatAction::ClearInput.default_binding()
            && stroke.code == KeyCode::Char('u')
            && stroke.modifiers == KeyModifiers::CONTROL
        {
            return MatchOutcome::Matched(ChatAction::ClearInput);
        }
        if *self.binding_for(ChatAction::DeleteWord) == ChatAction::DeleteWord.default_binding()
            && stroke.code == KeyCode::Backspace
            && (stroke.modifiers == KeyModifiers::CONTROL || stroke.modifiers == KeyModifiers::ALT)
        {
            return MatchOutcome::Matched(ChatAction::DeleteWord);
        }
        if *self.binding_for(ChatAction::WordLeft) == ChatAction::WordLeft.default_binding()
            && ((stroke.code == KeyCode::Left && stroke.modifiers == KeyModifiers::CONTROL)
                || (stroke.code == KeyCode::Char('b') && stroke.modifiers == KeyModifiers::ALT))
        {
            return MatchOutcome::Matched(ChatAction::WordLeft);
        }
        if *self.binding_for(ChatAction::WordRight) == ChatAction::WordRight.default_binding()
            && ((stroke.code == KeyCode::Right && stroke.modifiers == KeyModifiers::CONTROL)
                || (stroke.code == KeyCode::Char('f') && stroke.modifiers == KeyModifiers::ALT))
        {
            return MatchOutcome::Matched(ChatAction::WordRight);
        }
        if *self.binding_for(ChatAction::LineHome) == ChatAction::LineHome.default_binding()
            && stroke.code == KeyCode::Char('a')
            && stroke.modifiers == KeyModifiers::CONTROL
        {
            return MatchOutcome::Matched(ChatAction::LineHome);
        }
        if *self.binding_for(ChatAction::PasteClipboard)
            == ChatAction::PasteClipboard.default_binding()
            && stroke.code == KeyCode::Char('v')
            && stroke.modifiers == KeyModifiers::ALT
        {
            return MatchOutcome::Matched(ChatAction::PasteClipboard);
        }
        if *self.binding_for(ChatAction::NewSession) == ChatAction::NewSession.default_binding()
            && stroke.code == KeyCode::Char('+')
            && (stroke.modifiers == KeyModifiers::ALT
                || stroke.modifiers == (KeyModifiers::ALT | KeyModifiers::SHIFT))
        {
            return MatchOutcome::Matched(ChatAction::NewSession);
        }
        MatchOutcome::NoMatch
    }

    /// Matches an incoming `KeyEvent` against active bindings, multi-stroke prefixes, and fallbacks.
    pub fn match_key(&self, pending: &mut Vec<KeyStroke>, ev: KeyEvent) -> MatchOutcome {
        let Some(stroke) = KeyStroke::from_key_event(ev) else {
            return MatchOutcome::NoMatch;
        };
        let mut trial = pending.clone();
        trial.push(stroke);
        match self.match_trial(&trial) {
            MatchOutcome::Matched(action) => {
                pending.clear();
                return MatchOutcome::Matched(action);
            }
            MatchOutcome::PendingPrefix => {
                *pending = trial;
                return MatchOutcome::PendingPrefix;
            }
            MatchOutcome::NoMatch => {}
        }
        if !pending.is_empty() {
            pending.clear();
            let single = [stroke];
            match self.match_trial(&single) {
                MatchOutcome::Matched(action) => return MatchOutcome::Matched(action),
                MatchOutcome::PendingPrefix => {
                    pending.push(stroke);
                    return MatchOutcome::PendingPrefix;
                }
                MatchOutcome::NoMatch => {}
            }
        }
        self.match_terminal_fallback(stroke)
    }
}

/// Step returned by `ShortcutRecorder::feed_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordStep {
    Continue,
    Commit(ShortcutBinding),
    Cancel,
}

/// Interactive key recorder enforcing the 3-button ceiling and safe first-stroke rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRecorder {
    pub action: ChatAction,
    pub strokes: Vec<KeyStroke>,
    pub notice: Option<String>,
}

impl ShortcutRecorder {
    /// Starts a new live recording session for `action`.
    pub fn new(action: ChatAction) -> Self {
        Self {
            action,
            strokes: Vec::new(),
            notice: None,
        }
    }

    /// Returns the total number of physical buttons already recorded across strokes.
    pub fn recorded_buttons(&self) -> usize {
        self.strokes.iter().map(|s| s.button_count()).sum()
    }

    /// Formats the live preview string shown inside the recorder modal.
    pub fn preview_label(&self) -> String {
        if self.strokes.is_empty() {
            crate::i18n::tr("press up to 3 keys...", "нажмите до 3 кнопок...").to_string()
        } else {
            ShortcutBinding {
                strokes: self.strokes.clone(),
            }
            .display()
        }
    }

    /// Feeds one `KeyEvent` into the recorder, returning whether to continue, commit, or cancel.
    pub fn feed_key(&mut self, ev: KeyEvent) -> RecordStep {
        let Some(stroke) = KeyStroke::from_key_event(ev) else {
            return RecordStep::Continue;
        };
        if stroke.code == KeyCode::Esc && stroke.modifiers.is_empty() {
            return RecordStep::Cancel;
        }
        if stroke.code == KeyCode::Enter && stroke.modifiers.is_empty() {
            if !self.strokes.is_empty() {
                return RecordStep::Commit(ShortcutBinding {
                    strokes: self.strokes.clone(),
                });
            }
            self.notice = Some(
                crate::i18n::tr(
                    "Plain Enter sends the message; press a key with Ctrl/Alt/Shift.",
                    "Enter без модификаторов отправляет сообщение; нажмите клавишу с Ctrl/Alt/Shift.",
                )
                .to_string(),
            );
            return RecordStep::Continue;
        }
        if stroke.code == KeyCode::Backspace
            && stroke.modifiers.is_empty()
            && !self.strokes.is_empty()
        {
            self.strokes.pop();
            self.notice = None;
            return RecordStep::Continue;
        }
        if self.strokes.is_empty()
            && matches!(stroke.code, KeyCode::Char(_))
            && !stroke
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.notice = Some(
                crate::i18n::tr(
                    "First key with a letter/symbol requires Ctrl or Alt (to avoid blocking chat typing).",
                    "Первая клавиша с буквой/символом требует Ctrl или Alt (чтобы не блокировать ввод текста в чате).",
                )
                .to_string(),
            );
            return RecordStep::Continue;
        }
        if self.strokes.is_empty()
            && matches!(stroke.code, KeyCode::F(1..=6))
            && stroke.modifiers.is_empty()
        {
            self.notice = Some(
                crate::i18n::tr(
                    "F1..F6 are reserved for switching HUD screen tabs.",
                    "F1..F6 зарезервированы под переключение вкладок экрана.",
                )
                .to_string(),
            );
            return RecordStep::Continue;
        }
        let used = self.recorded_buttons();
        let need = stroke.button_count();
        if used + need > ShortcutBinding::MAX_BUTTONS
            || self.strokes.len() >= ShortcutBinding::MAX_BUTTONS
        {
            self.notice = Some(if crate::i18n::active_lang() == crate::i18n::UiLang::En {
                format!(
                    "3-button limit ({used}/3 already recorded). Press [Enter] to save, [Backspace] to undo, or [Esc] to cancel."
                )
            } else {
                format!(
                    "Лимит 3 кнопки ({used}/3 уже записано). Нажмите [Enter] сохранить, [Backspace] стереть или [Esc] отмена."
                )
            });
            return RecordStep::Continue;
        }
        self.strokes.push(stroke);
        self.notice = None;
        RecordStep::Continue
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn default_bindings_round_trip_all_actions() {
        let expected = [
            (ChatAction::ClearInput, "clear_input", "Ctrl+Delete"),
            (ChatAction::InsertNewline, "insert_newline", "Shift+Enter"),
            (ChatAction::DeleteWord, "delete_word", "Ctrl+W"),
            (ChatAction::DeleteForward, "delete_forward", "Delete"),
            (ChatAction::WordLeft, "word_left", "Alt+Left"),
            (ChatAction::WordRight, "word_right", "Alt+Right"),
            (ChatAction::LineHome, "line_home", "Home"),
            (ChatAction::LineEnd, "line_end", "End"),
            (ChatAction::PasteClipboard, "paste_clipboard", "Ctrl+V"),
            (ChatAction::ToggleChips, "toggle_chips", "Ctrl+E"),
            (ChatAction::ToggleThinking, "toggle_thinking", "Ctrl+O"),
            (ChatAction::CopyChat, "copy_chat", "Ctrl+Y"),
            (ChatAction::ClearChat, "clear_chat", "Ctrl+L"),
            (ChatAction::CancelStream, "cancel_stream", "Esc"),
            (ChatAction::CloseSession, "close_session", "Alt+-"),
            (ChatAction::NewSession, "new_session", "Alt+="),
            (ChatAction::PrevSession, "prev_session", "Alt+["),
            (ChatAction::NextSession, "next_session", "Alt+]"),
            (ChatAction::Session1, "session_1", "Alt+1"),
            (ChatAction::Session2, "session_2", "Alt+2"),
            (ChatAction::Session3, "session_3", "Alt+3"),
            (ChatAction::Session4, "session_4", "Alt+4"),
            (ChatAction::Session5, "session_5", "Alt+5"),
            (ChatAction::Session6, "session_6", "Alt+6"),
            (ChatAction::Session7, "session_7", "Alt+7"),
            (ChatAction::Session8, "session_8", "Alt+8"),
            (ChatAction::Session9, "session_9", "Alt+9"),
        ];
        assert_eq!(ChatAction::all().len(), expected.len());
        assert_eq!(ChatAction::all()[0], ChatAction::ClearInput);
        assert_eq!(ChatAction::all()[1], ChatAction::InsertNewline);
        for (idx, (action, expected_id, expected_label)) in expected.into_iter().enumerate() {
            assert_eq!(ChatAction::all()[idx], action);
            assert_eq!(action.id(), expected_id);
            assert_eq!(ChatAction::from_id(expected_id), Some(action));
            assert!(!action.label_ru().is_empty());
            assert!(!action.description_ru().is_empty());
            assert!(!action.category_ru().is_empty());
            let def = action.default_binding();
            assert_eq!(def.display(), expected_label);
            let parsed = ShortcutBinding::parse(&def.display()).expect("parse default binding");
            assert_eq!(parsed, def);
        }
        assert_eq!(ChatAction::Session1.session_index(), Some(0));
        assert_eq!(ChatAction::Session9.session_index(), Some(8));
        assert_eq!(ChatAction::ClearInput.session_index(), None);
        assert_eq!(ChatAction::for_session_index(0), Some(ChatAction::Session1));
        assert_eq!(ChatAction::for_session_index(8), Some(ChatAction::Session9));
        assert_eq!(ChatAction::for_session_index(9), None);
        assert!(ChatAction::CloseSession.is_session_action());
        assert!(ChatAction::Session5.is_session_action());
        assert!(!ChatAction::LineHome.is_session_action());
    }

    #[test]
    fn three_button_limit_enforced_in_parse_and_recorder() {
        let three = ShortcutBinding::parse("Ctrl+Shift+Delete").expect("3 buttons allowed");
        assert_eq!(three.total_buttons(), 3);
        assert_eq!(three.display(), "Ctrl+Shift+Delete");
        assert!(ShortcutBinding::parse("Ctrl+Alt+Shift+Delete").is_none());
        assert!(ShortcutBinding::parse("A B C D").is_none());

        let mut rec = ShortcutRecorder::new(ChatAction::ClearInput);
        let four_btn = KeyEvent::new(
            KeyCode::Delete,
            KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT,
        );
        assert_eq!(rec.feed_key(four_btn), RecordStep::Continue);
        assert!(rec.strokes.is_empty());
        assert!(rec
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("3-button limit")));

        let three_btn = KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        assert_eq!(rec.feed_key(three_btn), RecordStep::Continue);
        assert_eq!(rec.recorded_buttons(), 3);
        assert_eq!(rec.preview_label(), "Ctrl+Shift+Delete");
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            RecordStep::Commit(three)
        );
    }

    #[test]
    fn sequential_chord_record_commit_and_match() {
        let mut rec = ShortcutRecorder::new(ChatAction::ClearChat);
        assert_eq!(rec.preview_label(), "press up to 3 keys...");
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            RecordStep::Continue
        );
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)),
            RecordStep::Continue
        );
        assert_eq!(rec.recorded_buttons(), 3);
        assert_eq!(rec.preview_label(), "Ctrl+X K");

        let committed = match rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)) {
            RecordStep::Commit(b) => b,
            other => panic!("expected Commit, got {other:?}"),
        };
        assert_eq!(committed.display(), "Ctrl+X K");

        let mut map = ShortcutMap::default();
        assert_eq!(map.set_binding(ChatAction::ClearChat, committed), None);

        let mut pending = Vec::new();
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::PendingPrefix
        );
        assert_eq!(pending.len(), 1);
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)
            ),
            MatchOutcome::Matched(ChatAction::ClearChat)
        );
        assert!(pending.is_empty());

        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::PendingPrefix
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::DeleteWord)
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn shift_enter_records_then_plain_enter_commits() {
        let mut rec = ShortcutRecorder::new(ChatAction::InsertNewline);
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            RecordStep::Continue
        );
        assert_eq!(rec.recorded_buttons(), 2);
        assert_eq!(rec.preview_label(), "Shift+Enter");
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            RecordStep::Commit(ShortcutBinding::single(KeyCode::Enter, KeyModifiers::SHIFT))
        );
    }

    #[test]
    fn bare_letter_and_f1_to_f6_rejected_as_first_stroke() {
        let mut rec = ShortcutRecorder::new(ChatAction::CopyChat);
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            RecordStep::Continue
        );
        assert!(rec.strokes.is_empty());
        assert!(rec
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("requires Ctrl or Alt")));

        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT)),
            RecordStep::Continue
        );
        assert!(rec.strokes.is_empty());

        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE)),
            RecordStep::Continue
        );
        assert!(rec.strokes.is_empty());
        assert!(rec.notice.as_deref().is_some_and(|n| n.contains("F1..F6")));
    }

    #[test]
    fn conflict_swap_and_terminal_fallbacks_behave_consistently() {
        let mut map = ShortcutMap::default();
        let swapped = map.set_binding(
            ChatAction::ClearChat,
            ShortcutBinding::single(KeyCode::Char('w'), KeyModifiers::CONTROL),
        );
        assert_eq!(swapped, Some(ChatAction::DeleteWord));
        assert_eq!(map.binding_for(ChatAction::ClearChat).display(), "Ctrl+W");
        assert_eq!(map.binding_for(ChatAction::DeleteWord).display(), "Ctrl+L");

        let mut pending = Vec::new();
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::InsertNewline)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::InsertNewline)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('\n'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::InsertNewline)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::ClearInput)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL)
            ),
            MatchOutcome::NoMatch
        );

        map.reset_action(ChatAction::ClearChat);
        assert_eq!(map.binding_for(ChatAction::ClearChat).display(), "Ctrl+L");
        assert_eq!(map.binding_for(ChatAction::DeleteWord).display(), "Ctrl+W");
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::DeleteWord)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::WordLeft)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::WordLeft)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::WordRight)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::WordRight)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::LineHome)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('+'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::NewSession)
        );

        let _ = map.set_binding(
            ChatAction::CopyChat,
            ShortcutBinding::single(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::CopyChat)
        );
    }

    #[test]
    fn app_config_toml_round_trip_with_shortcuts_table() {
        let mut cfg = AppConfig::default_with_presets();
        let mut map = ShortcutMap::default();
        let custom = ShortcutBinding::parse("Ctrl+Shift+Delete").expect("valid binding");
        map.set_binding(ChatAction::ClearInput, custom);
        cfg.shortcuts = map.export_overrides();
        assert_eq!(
            cfg.shortcuts.get("clear_input").map(String::as_str),
            Some("Ctrl+Shift+Delete")
        );

        let path =
            std::env::temp_dir().join(format!("m_agi_shortcuts_cfg_{}.toml", std::process::id()));
        cfg.save_to_path(&path).expect("save config with shortcuts");
        let raw = fs::read_to_string(&path).expect("read saved toml");
        assert!(raw.contains("[shortcuts]"));
        assert!(raw.contains("clear_input = \"Ctrl+Shift+Delete\""));

        let loaded = AppConfig::load_from_path(&path).expect("reload config with shortcuts");
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, cfg);

        let reloaded_map = ShortcutMap::from_overrides(&loaded.shortcuts);
        assert_eq!(
            reloaded_map.binding_for(ChatAction::ClearInput).display(),
            "Ctrl+Shift+Delete"
        );
        assert_eq!(
            reloaded_map.binding_for(ChatAction::CancelStream).display(),
            "Esc"
        );
    }

    #[test]
    fn cyrillic_jcuken_ctrl_and_alt_hotkeys_normalize_to_qwerty() {
        let map = ShortcutMap::default();
        let mut pending = Vec::new();

        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('м'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::PasteClipboard)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('м'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::PasteClipboard)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('у'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::ToggleChips)
        );
        assert_eq!(
            ChatAction::ToggleThinking.default_binding().display(),
            "Ctrl+O"
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::ToggleThinking)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('щ'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::ToggleThinking)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('ц'), KeyModifiers::CONTROL)
            ),
            MatchOutcome::Matched(ChatAction::DeleteWord)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('х'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::PrevSession)
        );
        assert_eq!(
            map.match_key(
                &mut pending,
                KeyEvent::new(KeyCode::Char('ъ'), KeyModifiers::ALT)
            ),
            MatchOutcome::Matched(ChatAction::NextSession)
        );

        let plain_ru =
            KeyStroke::from_key_event(KeyEvent::new(KeyCode::Char('м'), KeyModifiers::NONE))
                .expect("plain cyrillic stroke");
        assert_eq!(plain_ru.code, KeyCode::Char('м'));

        let mut rec = ShortcutRecorder::new(ChatAction::PasteClipboard);
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Char('м'), KeyModifiers::CONTROL)),
            RecordStep::Continue
        );
        assert_eq!(rec.preview_label(), "Ctrl+V");
        assert_eq!(
            rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            RecordStep::Commit(ShortcutBinding::single(
                KeyCode::Char('v'),
                KeyModifiers::CONTROL
            ))
        );
    }

    #[test]
    fn recorder_allows_navigation_session_and_f8_first_strokes() {
        let cases = [
            (KeyCode::Home, KeyModifiers::NONE, "Home"),
            (KeyCode::End, KeyModifiers::NONE, "End"),
            (KeyCode::Delete, KeyModifiers::NONE, "Delete"),
            (KeyCode::Char('-'), KeyModifiers::ALT, "Alt+-"),
            (KeyCode::Char('='), KeyModifiers::ALT, "Alt+="),
            (KeyCode::Char('['), KeyModifiers::ALT, "Alt+["),
            (KeyCode::Char(']'), KeyModifiers::ALT, "Alt+]"),
            (KeyCode::Char('1'), KeyModifiers::ALT, "Alt+1"),
            (KeyCode::Left, KeyModifiers::ALT, "Alt+Left"),
            (KeyCode::F(8), KeyModifiers::NONE, "F8"),
        ];
        for (code, mods, expected_label) in cases {
            let mut rec = ShortcutRecorder::new(ChatAction::NewSession);
            assert_eq!(
                rec.feed_key(KeyEvent::new(code, mods)),
                RecordStep::Continue
            );
            assert_eq!(rec.preview_label(), expected_label);
            assert_eq!(
                rec.feed_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
                RecordStep::Commit(ShortcutBinding::single(code, mods))
            );
        }
    }
}
