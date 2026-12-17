//! Шаги макроса, общие для мыши и клавиатуры.

use crate::keyboard;

/// Пауза добавленных вручную шагов, мс.
pub const STEP_PAUSE: u16 = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    /// HID-код клавиши.
    Key(u8),
    /// Кнопка мыши из `CLICKS`.
    Click(u8),
}

pub const CLICKS: [(&str, u8); 5] = [
    ("Левый клик", 1),
    ("Правый клик", 2),
    ("Клик колесом", 4),
    ("Назад", 8),
    ("Вперёд", 16),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub input: Input,
    pub press: bool,
    /// Пауза перед шагом, мс.
    pub pause: u16,
}

pub fn name(input: Input) -> String {
    let known = match input {
        Input::Key(usage) => keyboard::key_name(usage),
        Input::Click(button) => CLICKS.iter().find(|c| c.1 == button).map(|c| c.0),
    };
    known.map_or_else(|| format!("{input:?}"), str::to_owned)
}

/// Нажать и отпустить.
pub fn tap(events: &mut Vec<Event>, input: Input) {
    for press in [true, false] {
        events.push(Event {
            input,
            press,
            pause: if events.is_empty() { 0 } else { STEP_PAUSE },
        });
    }
}

/// Убирает шаг вместе с его парой, чтобы клавиша не осталась зажатой.
pub fn remove(events: &mut Vec<Event>, index: usize) {
    let Some(step) = events.get(index).copied() else {
        return;
    };
    let pair = |i: &usize| events[*i].input == step.input && events[*i].press != step.press;
    let other = if step.press {
        (index + 1..events.len()).find(pair)
    } else {
        (0..index).rev().find(pair)
    };
    let mut at = 0;
    events.retain(|_| {
        let keep = at != index && Some(at) != other;
        at += 1;
        keep
    });
}

const RUSSIAN: [(u8, &str); 19] = [
    (0x1E, "!"),
    (0x1F, "\""),
    (0x20, "№"),
    (0x21, ";"),
    (0x22, "%"),
    (0x23, ":"),
    (0x24, "?"),
    (0x25, "*"),
    (0x26, "("),
    (0x27, ")"),
    (0x2F, "х"),
    (0x30, "ъ"),
    (0x31, "/"),
    (0x33, "ж"),
    (0x34, "э"),
    (0x35, "ё"),
    (0x36, "б"),
    (0x37, "ю"),
    (0x38, ".,"),
];
const ENGLISH: [(u8, &str); 21] = [
    (0x1E, "1!"),
    (0x1F, "2@"),
    (0x20, "3#"),
    (0x21, "4$"),
    (0x22, "5%"),
    (0x23, "6^"),
    (0x24, "7&"),
    (0x25, "8*"),
    (0x26, "9("),
    (0x27, "0)"),
    (0x2D, "-_"),
    (0x2E, "=+"),
    (0x2F, "[{"),
    (0x30, "]}"),
    (0x31, "\\|"),
    (0x33, ";:"),
    (0x34, "'\""),
    (0x35, "`~"),
    (0x36, ",<"),
    (0x37, ".>"),
    (0x38, "/?"),
];
const NAMED: [(u8, &str); 16] = [
    (0x28, "enter"),
    (0x29, "escape"),
    (0x2A, "backspace"),
    (0x2B, "tab"),
    (0x2C, "space"),
    (0x49, "insert"),
    (0x4A, "home"),
    (0x4B, "pageup"),
    (0x4C, "delete"),
    (0x4D, "end"),
    (0x4E, "pagedown"),
    (0x4F, "right"),
    (0x50, "left"),
    (0x51, "down"),
    (0x52, "up"),
    (0x65, "menu"),
];

/// HID-код по имени клавиши от системы. Буквы она называет латинскими,
/// а имя знака зависит от раскладки.
pub fn usage(key: &str, russian: bool) -> Option<u8> {
    if let Some(named) = NAMED.iter().find(|k| k.1 == key) {
        return Some(named.0);
    }
    if let Some(n @ 1..=12) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return Some(0x3A + n - 1);
    }
    let mut chars = key.chars().flat_map(char::to_lowercase);
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    if c.is_ascii_lowercase() {
        return Some(4 + c as u8 - b'a');
    }
    let local: &[_] = if russian { &RUSSIAN } else { &[] };
    let mut table = local.iter().chain(&ENGLISH);
    table.find(|k| k.1.contains(c)).map(|k| k.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_added_and_removed_in_pairs() {
        let (ctrl, c) = (Input::Key(0xE0), Input::Key(6));
        let mut events = Vec::new();
        tap(&mut events, ctrl);
        assert_eq!(events[0].pause, 0);
        let release = events.pop().unwrap();
        tap(&mut events, c);
        events.push(release);
        tap(&mut events, c);
        // Отпускание Ctrl уносит и его нажатие.
        let mut without_ctrl = events.clone();
        remove(&mut without_ctrl, 3);
        assert!(without_ctrl.iter().all(|e| e.input == c) && without_ctrl.len() == 4);
        remove(&mut events, 1);
        let left: Vec<_> = events.iter().map(|e| (e.input, e.press)).collect();
        assert_eq!(left, [(ctrl, true), (ctrl, false), (c, true), (c, false)]);
        remove(&mut events, 9);
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn recorded_names_give_physical_keys_in_both_layouts() {
        let table = [
            ("a", false, 0x04),
            ("f", false, 0x09),
            ("f12", false, 0x45),
            ("@", false, 0x1F),
            (";", false, 0x33),
            (".", false, 0x37),
            ("a", true, 0x04),
            // Эти знаки в русской раскладке живут на других клавишах.
            ("\"", true, 0x1F),
            (";", true, 0x21),
            ("Ж", true, 0x33),
            (".", true, 0x38),
            ("-", true, 0x2D),
        ];
        for (key, russian, expected) in table {
            assert_eq!(usage(key, russian), Some(expected), "{key} {russian}");
        }
        for unknown in ["shift", "f13", "", "€"] {
            assert_eq!(usage(unknown, false), None, "{unknown}");
        }
    }
}
