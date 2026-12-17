//! Клавиатуры IO. Команды и номера клавиш у всех одни, различия описаны в `BOARDS`.
//!
//! Настройки правятся прямо в прочитанных блоках памяти, поэтому всё, чего
//! приложение не понимает, возвращается в клавиатуру без изменений.

use crate::devices::{ABSENT, ask, open, save_backup, usb_name};
use crate::macros::{Event, Input};
use hidapi::{HidApi, HidDevice};
use std::{
    fs,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
    time::Instant,
};

pub const SONIX: u16 = 0x0C45;
/// Номер Apple, под ним выходят Type 68 Pro.
pub const APPLE: u16 = 0x05AC;
/// Приёмник у всех моделей один, модель видна по имени.
const RECEIVER: (u16, u16) = (SONIX, 0xFEFE);
/// Так приёмник зовётся, пока не узнает имя клавиатуры.
const NAMELESS: &str = "2.4G Dongle";
pub const CUSTOM_68: (u16, u16) = (13357, 60032);
const USAGE_PAGES: [u16; 6] = [0xFF68, 0xFF80, 0xFF60, 0xFF00, 0xFF01, 0xFF1B];

const CMD_INFO: u8 = 16;
const CMD_READ_SETTINGS: u8 = 17;
const CMD_READ_KEYMAP: u8 = 18;
const CMD_READ_EFFECT: u8 = 19;
const CMD_READ_LIT: u8 = 20;
const CMD_READ_MACROS: u8 = 21;
const CMD_READ_FN: u8 = 22;
const CMD_READ_TRAVEL: u8 = 23;
const CMD_READ_DEPTHS: u8 = 24;
const CMD_READ_FACTORY_FN: u8 = 28;
const CMD_WRITE_SETTINGS: u8 = 33;
const CMD_WRITE_KEYMAP: u8 = 34;
const CMD_WRITE_EFFECT: u8 = 35;
const CMD_WRITE_LIT: u8 = 36;
const CMD_WRITE_MACROS: u8 = 37;
const CMD_WRITE_FN: u8 = 38;
const CMD_WRITE_TRAVEL: u8 = 39;
const CMD_WRITE_DEPTHS: u8 = 40;
/// Столько байт данных помещается в один пакет.
const CHUNK: usize = 56;
const TIMEOUT: Duration = Duration::from_secs(2);
/// После смены частоты опроса клавиатура может переподключиться.
const RECONNECT: Duration = Duration::from_secs(8);

const INFO_LEN: usize = 48;
const SETTINGS_LEN: usize = 56;
const KEYMAP_LEN: usize = 512;
const TRAVEL_LEN: usize = 1024;
const EFFECT_LEN: usize = 16;
const LIT_LEN: usize = 512;
const MACRO_SLOTS: usize = 100;
/// Таблица адресов, за ней сами макросы.
const MACRO_TABLE: usize = MACRO_SLOTS * 4;
/// shortcut: под макросы заняты 512 байт, столько производитель считает безопасным
/// для любой прошивки. Больше можно, когда подтвердится размер раздела
const MACROS_LEN: usize = MACRO_TABLE + 512;
const DEPTH_SLOTS: usize = 64;
const DEPTH_LEN: usize = 16;
const DEPTHS_LEN: usize = DEPTH_SLOTS * DEPTH_LEN;
/// Каждая новая версия дописывала своё: слой Fn, подсветку, макросы, действия по глубине,
/// точность хода.
const BACKUP_LENS: [usize; 6] = {
    let first = SETTINGS_LEN + KEYMAP_LEN + TRAVEL_LEN;
    let second = first + KEYMAP_LEN;
    let third = second + EFFECT_LEN + LIT_LEN;
    let fourth = third + MACROS_LEN;
    let fifth = fourth + DEPTHS_LEN;
    [first, second, third, fourth, fifth, fifth + 2]
};
/// Раньше клавиатура может ответить прежней подсветкой.
const LIGHT_SETTLES: Duration = Duration::from_millis(600);

const OFFSET_SLEEP: usize = 3;
const OFFSET_POLLING: usize = 5;
/// Частота опроса по радио, прямо в герцах.
const OFFSET_RADIO_POLLING: usize = 18;
/// Код в памяти и частота опроса по кабелю.
const POLLING: [(u8, u16); 7] = [
    (0, 125),
    (1, 250),
    (2, 500),
    (3, 1000),
    (4, 2000),
    (5, 4000),
    (6, 8000),
];
/// Через сколько минут засыпает беспроводная клавиатура.
pub const SLEEP: [u8; 7] = [1, 2, 3, 5, 10, 15, 30];

const ACTION_KEY: u8 = 2;
const ACTION_MEDIA: u8 = 3;
const ACTION_MACRO: u8 = 6;
const ACTION_DEPTH: u8 = 8;
const ACTION_HOLD_TAP: u8 = 9;
const ACTION_TOGGLE: u8 = 10;
const ACTION_SOCD: u8 = 11;
const ACTION_DEEPER: u8 = 12;
/// Функции самой клавиатуры: подсветка, сброс и другие.
const ACTION_FUNCTION: u8 = 13;
pub const PAIR_DEEPER: u8 = 0;
/// Больше особых назначений сразу производитель не допускает.
const MODES_MAX: usize = 40;
/// Границы удержания в мс, в памяти десятки.
const HOLD: RangeInclusive<u16> = 10..=1000;
/// Самая глубокая точка действий по глубине, десятые доли миллиметра.
const DEPTH_MAX: u8 = 40;
/// Режим SOCD в памяти и подпись. Нулевой хранится как отдельная функция.
pub const PAIR_MODES: [(u8, &str); 5] = [
    (3, "Последняя нажатая"),
    (1, "Первая клавиша"),
    (2, "Вторая клавиша"),
    (4, "Ни одна"),
    (PAIR_DEEPER, "Нажатая глубже"),
];

pub struct Effect {
    pub id: u8,
    pub name: &'static str,
    pub has_color: bool,
    pub has_speed: bool,
    pub has_direction: bool,
}

const fn effect(id: u8, name: &'static str) -> Effect {
    Effect {
        id,
        name,
        has_color: true,
        has_speed: true,
        has_direction: false,
    }
}
const fn directed(id: u8, name: &'static str) -> Effect {
    Effect {
        has_direction: true,
        ..effect(id, name)
    }
}
const fn colorful(id: u8, name: &'static str) -> Effect {
    Effect {
        has_color: false,
        ..effect(id, name)
    }
}
const fn still(id: u8, name: &'static str) -> Effect {
    Effect {
        has_speed: false,
        ..effect(id, name)
    }
}

/// Горят только клавиши, отмеченные в `set_lit`.
pub const EFFECT_BY_KEY: u8 = 20;
pub const EFFECT_OFF: u8 = 21;
/// Этим номером некоторые прошивки отвечают и за два предыдущих.
const EFFECT_VAGUE: u8 = 3;
/// Номера такие, какими их возвращает клавиатура.
pub const EFFECTS: [Effect; 21] = [
    Effect {
        has_color: false,
        ..still(EFFECT_OFF, "Выключена")
    },
    still(1, "Постоянная"),
    still(EFFECT_BY_KEY, "По клавишам"),
    effect(2, "Включение по нажатию"),
    effect(3, "Выключение по нажатию"),
    effect(4, "Звёздная россыпь"),
    effect(5, "Снегопад"),
    colorful(6, "Буйство цветов"),
    effect(7, "Дыхание"),
    colorful(8, "Цветовой круг"),
    effect(9, "Фонтан"),
    directed(10, "Рябь"),
    directed(11, "Волна"),
    directed(12, "Серпантин"),
    effect(13, "Вспышка"),
    effect(14, "Двойной эффект"),
    effect(15, "Расходящиеся круги"),
    directed(16, "Поток"),
    effect(17, "Горные гряды"),
    directed(18, "Косой дождь"),
    effect(19, "Туда-сюда"),
];
pub const BRIGHTNESS: RangeInclusive<u8> = 1..=5;
pub const SPEED: RangeInclusive<u8> = 0..=5;

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    pub effect: u8,
    /// `None`: эффект разноцветный.
    pub color: Option<Rgb>,
    pub brightness: u8,
    pub speed: u8,
    pub reverse: bool,
}

#[derive(Debug, PartialEq)]
pub struct Key {
    pub slot: u8,
    pub label: &'static str,
    /// Заводской HID-код, 0: неизвестен, так у ручек.
    pub usage: u8,
    /// Ширина и отступ слева в четвертях клавиши.
    pub width: u8,
    pub gap: u8,
}

const fn key(slot: u8, label: &'static str, usage: u8) -> Key {
    wide(slot, label, usage, 4)
}
const fn wide(slot: u8, label: &'static str, usage: u8, width: u8) -> Key {
    Key {
        slot,
        label,
        usage,
        width,
        gap: 0,
    }
}
const fn after(gap: u8, key: Key) -> Key {
    Key { gap, ..key }
}

/// Ряды собраны из кусков: у моделей они общие.
type Layout = &'static [&'static [&'static [Key]]];

const ESC: &[Key] = &[key(0, "Esc", 0x29)];
const TILDE: &[Key] = &[key(16, "` ~", 0x35)];
const DIGITS: &[Key] = &[
    key(17, "1", 0x1E),
    key(18, "2", 0x1F),
    key(19, "3", 0x20),
    key(20, "4", 0x21),
    key(21, "5", 0x22),
    key(22, "6", 0x23),
    key(23, "7", 0x24),
    key(24, "8", 0x25),
    key(25, "9", 0x26),
    key(26, "0", 0x27),
    key(27, "-", 0x2D),
    key(28, "=", 0x2E),
    wide(92, "Bksp", 0x2A, 8),
];
const LETTERS_Q: &[Key] = &[
    wide(32, "Tab", 0x2B, 6),
    key(33, "Q", 0x14),
    key(34, "W", 0x1A),
    key(35, "E", 0x08),
    key(36, "R", 0x15),
    key(37, "T", 0x17),
    key(38, "Y", 0x1C),
    key(39, "U", 0x18),
    key(40, "I", 0x0C),
    key(41, "O", 0x12),
    key(42, "P", 0x13),
    key(43, "[", 0x2F),
    key(44, "]", 0x30),
    wide(60, "\\", 0x31, 6),
];
const LETTERS_A: &[Key] = &[
    wide(48, "Caps", 0x39, 7),
    key(49, "A", 0x04),
    key(50, "S", 0x16),
    key(51, "D", 0x07),
    key(52, "F", 0x09),
    key(53, "G", 0x0A),
    key(54, "H", 0x0B),
    key(55, "J", 0x0D),
    key(56, "K", 0x0E),
    key(57, "L", 0x0F),
    key(58, ";", 0x33),
    key(59, "'", 0x34),
    wide(76, "Enter", 0x28, 9),
];
const LETTERS_Z: &[Key] = &[
    wide(64, "Shift", 0xE1, 9),
    key(65, "Z", 0x1D),
    key(66, "X", 0x1B),
    key(67, "C", 0x06),
    key(68, "V", 0x19),
    key(69, "B", 0x05),
    key(70, "N", 0x11),
    key(71, "M", 0x10),
    key(72, ",", 0x36),
    key(73, ".", 0x37),
    key(74, "/", 0x38),
    wide(75, "Shift", 0xE5, 11),
];
const SPACE: &[Key] = &[
    wide(80, "Ctrl", 0xE0, 5),
    wide(81, "Win", 0xE3, 5),
    wide(82, "Alt", 0xE2, 5),
    wide(83, "Space", 0x2C, 25),
    wide(84, "Alt", 0xE6, 5),
    wide(85, "Fn", 0xAF, 5),
];
const CTRL: &[Key] = &[wide(87, "Ctrl", 0xE4, 5)];
const ARROWS: &[Key] = &arrows(2);
const fn arrows(gap: u8) -> [Key; 3] {
    [
        after(gap, key(88, "←", 0x50)),
        key(89, "↓", 0x51),
        key(91, "→", 0x4F),
    ]
}
/// Ряд F1–F12 с отступами слева от каждой четвёрки.
const fn f_row(first: u8, next: u8) -> [Key; 12] {
    [
        after(first, key(1, "F1", 0x3A)),
        key(2, "F2", 0x3B),
        key(3, "F3", 0x3C),
        key(4, "F4", 0x3D),
        after(next, key(5, "F5", 0x3E)),
        key(6, "F6", 0x3F),
        key(7, "F7", 0x40),
        key(8, "F8", 0x41),
        after(next, key(9, "F9", 0x42)),
        key(10, "F10", 0x43),
        key(11, "F11", 0x44),
        key(12, "F12", 0x45),
    ]
}
const F_ROW: &[Key] = &f_row(1, 1);
const PRINT: &[Key] = &[after(1, key(99, "PrtSc", 0x46))];
const HOME_END: &[Key] = &[after(1, key(104, "Home", 0x4A)), key(107, "End", 0x4D)];
const INS_PGUP: &[Key] = &[after(1, key(103, "Ins", 0x49)), key(105, "PgUp", 0x4B)];
const DEL_PGDN: &[Key] = &[after(1, key(106, "Del", 0x4C)), key(108, "PgDn", 0x4E)];
const UP: Key = key(90, "↑", 0x52);

const DIGIT_ROW: &[&[Key]] = &[TILDE, DIGITS, INS_PGUP];
const Q_ROW: &[&[Key]] = &[LETTERS_Q, DEL_PGDN];
const A_ROW: &[&[Key]] = &[LETTERS_A];
const Z_ROW: &[&[Key]] = &[LETTERS_Z, &[after(1, UP)]];
const SPACE_ROW: &[&[Key]] = &[SPACE, CTRL, ARROWS];

const LAYOUT_68: Layout = &[&[ESC, DIGITS, INS_PGUP], Q_ROW, A_ROW, Z_ROW, SPACE_ROW];
const LAYOUT_84: Layout = &[
    &[ESC, F_ROW, PRINT, HOME_END],
    DIGIT_ROW,
    Q_ROW,
    A_ROW,
    Z_ROW,
    SPACE_ROW,
];
/// Вместо Home и End у неё экран.
const LAYOUT_84_PRO: Layout = &[
    &[ESC, F_ROW, PRINT],
    DIGIT_ROW,
    Q_ROW,
    A_ROW,
    Z_ROW,
    SPACE_ROW,
];
const LAYOUT_105: Layout = &[
    &[
        ESC,
        F_ROW,
        PRINT,
        HOME_END,
        &[
            after(1, key(100, "ScrLk", 0x47)),
            key(102, "Pause", 0x48),
            key(117, "Del", 0x4C),
            key(116, "Ins", 0x49),
        ],
    ],
    &[
        TILDE,
        DIGITS,
        INS_PGUP,
        &[
            after(1, key(29, "Num Lk", 0x53)),
            key(30, "Num /", 0x54),
            key(31, "Num *", 0x55),
            key(109, "Num -", 0x56),
        ],
    ],
    &[
        LETTERS_Q,
        DEL_PGDN,
        &[
            after(1, key(45, "Num 7", 0x5F)),
            key(46, "Num 8", 0x60),
            key(47, "Num 9", 0x61),
            key(110, "Num +", 0x57),
        ],
    ],
    &[
        LETTERS_A,
        &[
            after(10, key(61, "Num 4", 0x5C)),
            key(62, "Num 5", 0x5D),
            key(63, "Num 6", 0x5E),
        ],
    ],
    &[
        LETTERS_Z,
        &[
            after(1, UP),
            after(5, key(77, "Num 1", 0x59)),
            key(78, "Num 2", 0x5A),
            key(79, "Num 3", 0x5B),
            key(95, "Num ↵", 0x58),
        ],
    ],
    &[
        SPACE,
        CTRL,
        ARROWS,
        &[after(1, wide(93, "Num 0", 0x62, 8)), key(94, "Num .", 0x63)],
    ],
];
const LAYOUT_TKL: Layout = &[
    &[
        ESC,
        &f_row(4, 2),
        PRINT,
        &[key(100, "ScrLk", 0x47), key(102, "Pause", 0x48)],
    ],
    &[
        TILDE,
        DIGITS,
        &[
            after(1, key(103, "Ins", 0x49)),
            key(104, "Home", 0x4A),
            key(105, "PgUp", 0x4B),
        ],
    ],
    &[
        LETTERS_Q,
        &[
            after(1, key(106, "Del", 0x4C)),
            key(107, "End", 0x4D),
            key(108, "PgDn", 0x4E),
        ],
    ],
    A_ROW,
    &[LETTERS_Z, &[after(5, UP)]],
    &[SPACE, &[wide(86, "Menu", 0x65, 5)], CTRL, &arrows(1)],
];

/// Две съёмные ручки: поворот влево, нажатие, поворот вправо.
const fn knobs(slots: [u8; 6]) -> [Key; 6] {
    [
        wide(slots[0], "1 ↺", 0, 5),
        wide(slots[1], "1 ●", 0, 5),
        wide(slots[2], "1 ↻", 0, 5),
        after(2, wide(slots[3], "2 ↺", 0, 5)),
        wide(slots[4], "2 ●", 0, 5),
        wide(slots[5], "2 ↻", 0, 5),
    ]
}
const MAGNETIC_KNOBS: &[Key] = &knobs([14, 15, 13, 119, 120, 118]);

/// Какие особые режимы клавиш производитель даёт модели.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum Modes {
    Nothing,
    /// Пары SOCD.
    Pairs,
    /// Ещё касание с удержанием и переключатель.
    Keys,
    /// Ещё то, что зависит от глубины нажатия.
    All,
}

#[derive(Debug, PartialEq)]
pub struct Board {
    /// Метка в профилях и копиях настроек.
    pub id: &'static str,
    pub name: &'static str,
    /// Подпись в доке.
    pub short: &'static str,
    usb: &'static [(u16, u16)],
    layout: Layout,
    knobs: &'static [Key],
    /// Магнитные переключатели: у клавиш есть ход.
    pub magnetic: bool,
    /// Наибольший ход в сотых долях миллиметра.
    pub travel_max: u16,
    pub rates: &'static [u16],
    pub modes: Modes,
    /// Подсветка одного цвета, без раскраски по клавишам.
    pub one_color: bool,
    /// Яркость и скорость подсветки меняются.
    pub dimmable: bool,
}

const TYPE_68: Board = Board {
    id: "type68",
    name: "IO Type 68 Magnetic",
    short: "Type 68",
    usb: &[(SONIX, 598)],
    layout: LAYOUT_68,
    knobs: &[],
    magnetic: true,
    travel_max: 320,
    rates: &[1000, 4000, 8000],
    modes: Modes::All,
    one_color: false,
    dimmable: true,
};
const TYPE_68_PRO: Board = Board {
    id: "type68-pro",
    name: "IO Type 68 Pro",
    usb: &[(APPLE, 598), (APPLE, 591)],
    knobs: &knobs([117, 15, 116, 14, 118, 13]),
    magnetic: false,
    rates: &[125, 250, 500, 1000],
    modes: Modes::Pairs,
    ..TYPE_68
};
const TYPE_84: Board = Board {
    id: "type84",
    name: "IO Type 84",
    short: "Type 84",
    usb: &[(SONIX, 32777)],
    layout: LAYOUT_84,
    knobs: &knobs([14, 15, 13, 117, 118, 116]),
    modes: Modes::Keys,
    ..TYPE_68_PRO
};
const TYPE_84_PRO_ID: &str = "type84-pro";
const TYPE_84_MAGNETIC: Board = Board {
    id: "type84-magnetic",
    name: "IO Type 84 Magnetic",
    short: "Type 84",
    usb: &[(SONIX, 32982), (SONIX, 32985)],
    layout: LAYOUT_84,
    ..TYPE_68
};
/// Подходит первая с нужным началом имени, поэтому общие имена ниже частных.
/// На живом устройстве проверена только Type 68 Magnetic, остальные по веб-версии.
pub static BOARDS: [Board; 14] = [
    Board {
        id: "type68-magnetic-pro",
        name: "IO Type 68 Magnetic Pro",
        usb: &[(SONIX, 598), (SONIX, 32970), (SONIX, 32969)],
        knobs: MAGNETIC_KNOBS,
        ..TYPE_68
    },
    TYPE_68,
    TYPE_68_PRO,
    Board {
        id: "type68-se",
        name: "IO Type 68 SE",
        usb: &[(SONIX, 32790)],
        knobs: &[],
        modes: Modes::Nothing,
        one_color: true,
        ..TYPE_68_PRO
    },
    Board {
        id: "type84-magnetic-pro",
        name: "IO Type 84 Magnetic Pro",
        knobs: MAGNETIC_KNOBS,
        ..TYPE_84_MAGNETIC
    },
    Board {
        id: "type84-magnetic-fe",
        name: "IO Type 84 Magnetic FE",
        knobs: MAGNETIC_KNOBS,
        ..TYPE_84_MAGNETIC
    },
    Board {
        id: "type84-magnetic-ghost",
        name: "IO Type 84 Magnetic Ghost",
        travel_max: 330,
        ..TYPE_84_MAGNETIC
    },
    Board {
        id: "type84-magnetic-sakura",
        name: "IO Type 84 Magnetic Sakura",
        travel_max: 330,
        ..TYPE_84_MAGNETIC
    },
    TYPE_84_MAGNETIC,
    Board {
        id: TYPE_84_PRO_ID,
        name: "IO Type 84 Pro",
        layout: LAYOUT_84_PRO,
        ..TYPE_84
    },
    TYPE_84,
    Board {
        id: "type105-magnetic",
        name: "IO Type 105 Magnetic",
        short: "Type 105",
        usb: &[(SONIX, 32775)],
        layout: LAYOUT_105,
        ..TYPE_68
    },
    Board {
        id: "typex-magnetic",
        name: "IO Typex Magnetic",
        short: "Typex",
        usb: &[(SONIX, 32983)],
        layout: LAYOUT_TKL,
        ..TYPE_68
    },
    Board {
        id: "typex",
        name: "IO Typex",
        short: "Typex",
        usb: &[(SONIX, 32790)],
        layout: LAYOUT_TKL,
        knobs: &[],
        one_color: true,
        dimmable: false,
        ..TYPE_68_PRO
    },
];

impl Board {
    /// Ряды сверху вниз, последним ряд ручек, если они бывают.
    pub fn rows(&self) -> Vec<Vec<&'static Key>> {
        let rows = self.layout.iter();
        let rows = rows.map(|row| row.iter().copied().flatten().collect());
        let knobs = (!self.knobs.is_empty()).then(|| self.knobs.iter().collect());
        rows.chain(knobs).collect()
    }

    /// Вместе с ручками.
    pub fn keys(&self) -> impl Iterator<Item = &'static Key> + use<> {
        let rows = self.layout.iter().copied().flatten().copied().flatten();
        rows.chain(self.knobs)
    }

    pub fn label(&self, slot: u8) -> &'static str {
        let key = self.keys().find(|k| k.slot == slot);
        key.map_or("?", |k| k.label)
    }

    /// Код клавиши на схеме. У Fn и ручек его нет.
    pub fn usage(&self, slot: u8) -> Option<u8> {
        self.keys()
            .find(|k| k.slot == slot && k.label != "Fn" && k.usage > 0)
            .map(|k| k.usage)
    }

    fn by_name(name: &str) -> Option<&'static Self> {
        // В USB «IO» в начале бывает не всегда, а Typex написан с маленькой буквы
        let bare = |name: &str| name.trim_start_matches("IO ").to_ascii_lowercase();
        let name = bare(name);
        BOARDS.iter().find(|b| name.starts_with(&bare(b.name)))
    }

    /// Безымянный приёмник пересказывает ответ своей клавиатуры.
    fn by_info(info: &[u8; INFO_LEN]) -> Option<&'static Self> {
        let word = |i: usize| u16::from_le_bytes([info[i], info[i + 1]]);
        let usb = (word(4), word(6));
        match (word(12), word(14)) {
            (7, 0) => BOARDS.iter().find(|b| b.id == TYPE_68_PRO.id),
            (7, _) => BOARDS.iter().find(|b| b.usb.contains(&usb)),
            _ => None,
        }
    }
}

/// Что можно назначить, кроме букв, цифр и знаков: они берутся со схемы.
const KEY_TARGETS: [(&str, u8); 41] = [
    ("F1", 0x3A),
    ("F2", 0x3B),
    ("F3", 0x3C),
    ("F4", 0x3D),
    ("F5", 0x3E),
    ("F6", 0x3F),
    ("F7", 0x40),
    ("F8", 0x41),
    ("F9", 0x42),
    ("F10", 0x43),
    ("F11", 0x44),
    ("F12", 0x45),
    ("Print Screen", 0x46),
    ("Scroll Lock", 0x47),
    ("Pause", 0x48),
    ("Home", 0x4A),
    ("End", 0x4D),
    ("Insert", 0x49),
    ("Delete", 0x4C),
    ("Page Up", 0x4B),
    ("Page Down", 0x4E),
    ("Стрелка вверх", 0x52),
    ("Стрелка вниз", 0x51),
    ("Стрелка влево", 0x50),
    ("Стрелка вправо", 0x4F),
    ("Esc", 0x29),
    ("` ~", 0x35),
    ("Tab", 0x2B),
    ("Caps Lock", 0x39),
    ("Backspace", 0x2A),
    ("Enter", 0x28),
    ("Пробел", 0x2C),
    ("Меню", 0x65),
    ("Левый Ctrl", 0xE0),
    ("Левый Shift", 0xE1),
    ("Левый Alt", 0xE2),
    ("Левый Win", 0xE3),
    ("Правый Ctrl", 0xE4),
    ("Правый Shift", 0xE5),
    ("Правый Alt", 0xE6),
    ("Правый Win", 0xE7),
];
const MEDIA_TARGETS: [(&str, u16); 8] = [
    ("Громче", 0xE9),
    ("Тише", 0xEA),
    ("Без звука", 0xE2),
    ("Воспроизведение / пауза", 0xCD),
    ("Следующий трек", 0xB5),
    ("Предыдущий трек", 0xB6),
    ("Стоп", 0xB7),
    ("Калькулятор", 0x192),
];

/// Известные функции клавиатуры, только для подписи.
const FUNCTIONS: [(u8, &str); 9] = [
    (1, "Сброс настроек"),
    (9, "Режим macOS"),
    (11, "Эффект подсветки"),
    (12, "Цвет подсветки"),
    (13, "Подсветка ярче"),
    (14, "Подсветка тусклее"),
    (15, "Подсветка быстрее"),
    (16, "Подсветка медленнее"),
    (27, "Эффект передней полосы"),
];

pub fn key_name(usage: u8) -> Option<&'static str> {
    macro_keys().find(|k| k.1 == usage).map(|k| k.0)
}

/// Клавиши, которые можно нажать в макросе.
pub fn macro_keys() -> impl Iterator<Item = (&'static str, u8)> {
    targets()
        .filter(|t| t.1[0] == ACTION_KEY)
        .map(|t| (t.0, t.1[2]))
}

fn action_name(action: [u8; 4]) -> String {
    if let [ACTION_MACRO, id, mode, count] = action {
        let number = u16::from(id) + 1;
        return match mode {
            0 => format!("Макрос {number}"),
            1 => format!("Макрос {number} ×{count}"),
            _ => format!("Макрос {number} по кругу"),
        };
    }
    let key = |usage| key_name(usage).unwrap_or("?");
    match action {
        [ACTION_HOLD_TAP, hold, tap, _] => return format!("{} / {}", key(tap), key(hold)),
        [ACTION_TOGGLE, usage, ..] => return format!("Переключатель {}", key(usage)),
        [ACTION_DEPTH, ..] => return "По глубине".into(),
        [ACTION_SOCD | ACTION_DEEPER, _, a, b] => return format!("{} + {}", key(a), key(b)),
        _ => {}
    }
    let function = |id| FUNCTIONS.iter().find(|f| f.0 == id).map(|f| f.1);
    match action {
        [0, 0, 0, 0] => Some("ничего не задано"),
        [ACTION_FUNCTION, 0, 0, id] => function(id),
        _ => targets().find(|t| t.1 == action).map(|t| t.0),
    }
    .unwrap_or("особая функция")
    .into()
}

fn pair_action(mode: u8, first: u8, second: u8) -> [u8; 4] {
    let kind = if mode == PAIR_DEEPER {
        ACTION_DEEPER
    } else {
        ACTION_SOCD
    };
    [kind, mode, first, second]
}

/// Подпись и содержимое ячейки для всего, что можно назначить на клавишу.
pub fn targets() -> impl Iterator<Item = (&'static str, [u8; 4])> {
    let media = MEDIA_TARGETS.iter().map(|&(label, usage)| {
        let [low, high] = usage.to_le_bytes();
        (label, [ACTION_MEDIA, low, high, 0])
    });
    // На этой схеме есть все буквы, знаки и цифровой блок
    let full = LAYOUT_105.iter().copied().flatten().copied().flatten();
    let printed = full
        .filter(|k| k.label.len() == 1 || k.label.starts_with("Num"))
        .map(|k| (k.label, k.usage));
    let keys = KEY_TARGETS.into_iter().chain(printed);
    keys.map(|(label, usage)| (label, [ACTION_KEY, 0, usage, 0]))
        .chain(media)
}

/// Ход клавиши в сотых долях миллиметра.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    /// 0: своя точка не задана.
    pub actuation: u16,
    /// Чувствительность rapid trigger; обе 0, если он выключен.
    pub press: u16,
    pub release: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub first: u8,
    pub second: u8,
    pub mode: u8,
}

/// Особый режим одной клавиши. Клавиши заданы HID-кодами.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Коротко нажали: одна клавиша, держат дольше: другая.
    HoldTap { hold: u8, tap: u8, ms: u16 },
    /// Короткое нажатие зажимает клавишу до следующего.
    Toggle(u8),
    /// Номер ячейки с действиями по глубине.
    Depth(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Nothing,
    Tap,
    /// Держать до следующей точки.
    Hold,
}

/// Действия в четырёх точках хода.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Depth {
    /// Вниз, глубоко, вверх, возврат. Десятые доли миллиметра.
    pub points: [u8; 4],
    /// HID-код, 0: не задан, и что с ним делать в каждой точке.
    pub outputs: [(u8, [Stage; 4]); 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layer {
    Base,
    /// Действует, пока зажата Fn.
    Fn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Memory {
    pub board: &'static Board,
    /// Связь через приёмник, а не по кабелю.
    pub by_radio: bool,
    /// Во сколько раз точки срабатывания и чувствительность в памяти мельче сотых.
    scale: [u16; 2],
    settings: [u8; SETTINGS_LEN],
    keymap: [u8; KEYMAP_LEN],
    fn_keymap: [u8; KEYMAP_LEN],
    /// Заводской слой Fn, только для чтения. Часть прошивок его не отдаёт.
    factory_fn: Option<[u8; KEYMAP_LEN]>,
    travel: [u8; TRAVEL_LEN],
    effect: [u8; EFFECT_LEN],
    /// Номер светодиода и его цвет, по четыре байта.
    lit: [u8; LIT_LEN],
    macros: [u8; MACROS_LEN],
    /// Действия по глубине, по 16 байт на ячейку.
    depths: [u8; DEPTHS_LEN],
}

#[derive(Debug)]
pub struct Keyboard {
    pub firmware: String,
    pub memory: Memory,
}

impl Memory {
    /// `None`, если код частоты незнаком.
    pub fn polling_hz(&self) -> Option<u16> {
        if self.by_radio {
            let bytes = [OFFSET_RADIO_POLLING, OFFSET_RADIO_POLLING + 1].map(|i| self.settings[i]);
            return Some(u16::from_le_bytes(bytes));
        }
        let code = self.settings[OFFSET_POLLING];
        POLLING.iter().find(|p| p.0 == code).map(|p| p.1)
    }

    pub fn set_polling(&mut self, hz: u16) {
        if self.by_radio {
            self.settings[OFFSET_RADIO_POLLING..][..2].copy_from_slice(&hz.to_le_bytes());
        } else if let Some(p) = POLLING.iter().find(|p| p.1 == hz) {
            self.settings[OFFSET_POLLING] = p.0;
        }
    }

    pub fn sleep_minutes(&self) -> u8 {
        self.settings[OFFSET_SLEEP]
    }

    pub fn set_sleep(&mut self, minutes: u8) {
        self.settings[OFFSET_SLEEP] = minutes;
    }

    pub fn light(&self) -> Light {
        Light {
            effect: self.effect[0],
            color: (self.effect[8] == 0).then(|| self.effect[1..4].try_into().unwrap()),
            brightness: self.effect[9],
            speed: self.effect[10],
            reverse: self.effect[11] == 1,
        }
    }

    pub fn set_light(&mut self, light: Light) {
        self.effect[0] = light.effect;
        self.effect[1..4].copy_from_slice(&light.color.unwrap_or([0xFF; 3]));
        self.effect[8] = light.color.is_none().into();
        self.effect[9] = light.brightness;
        self.effect[10] = light.speed;
        self.effect[11] = light.reverse.into();
    }

    /// Цвет клавиши в режиме «По клавишам», чёрный: не горит.
    pub fn lit(&self, slot: u8) -> Rgb {
        self.lit[slot as usize * 4 + 1..][..3].try_into().unwrap()
    }

    pub fn set_lit(&mut self, slot: u8, [r, g, b]: Rgb) {
        self.lit[slot as usize * 4..][..4].copy_from_slice(&[slot, r, g, b]);
    }

    /// Подсветку меняют и клавишами с Fn. Если в `wanted` её не правили, берёт свежую.
    pub fn follow_light(base: &mut Self, wanted: &mut Self, fresh: &Self) {
        if base.effect == wanted.effect {
            base.effect = fresh.effect;
            wanted.effect = fresh.effect;
        }
        if base.lit == wanted.lit {
            base.lit = fresh.lit;
            wanted.lit = fresh.lit;
        }
    }

    pub fn travel(&self, slot: u8) -> Travel {
        let at = slot as usize * 8;
        let value = |i: usize| {
            let raw = u16::from_le_bytes([self.travel[at + i], self.travel[at + i + 1]]);
            // Ноль значит «выключено», поэтому совсем малое до него не округляется
            let least = raw.min(1);
            (raw / self.scale[usize::from(i > 2)]).max(least)
        };
        Travel {
            actuation: value(2),
            press: value(4),
            release: value(6),
        }
    }

    /// Первые два байта ячейки, тип оси и флаги, остаются как были.
    pub fn set_travel(&mut self, slot: u8, travel: Travel) -> Result<(), String> {
        let max = self.board.travel_max;
        let shown = format!("{},{}", max / 100, max / 10 % 10);
        if !(10..=max).contains(&travel.actuation) {
            return Err(format!("Срабатывание должно быть от 0,1 до {shown} мм"));
        }
        let off = travel.press == 0 && travel.release == 0;
        let fits = |v| (1..=max).contains(&v);
        if !off && !(fits(travel.press) && fits(travel.release)) {
            return Err(format!(
                "Чувствительность rapid trigger должна быть от 0,01 до {shown} мм"
            ));
        }
        let old = self.travel(slot);
        let at = slot as usize * 8;
        for (i, was, value) in [
            (2, old.actuation, travel.actuation),
            (4, old.press, travel.press),
            (6, old.release, travel.release),
        ] {
            // Нетронутое значение сохраняет и доли мельче сотых
            if value != was {
                let raw = value * self.scale[usize::from(i > 2)];
                self.travel[at + i..][..2].copy_from_slice(&raw.to_le_bytes());
            }
        }
        Ok(())
    }

    fn action(&self, layer: Layer, slot: u8) -> [u8; 4] {
        let keymap = match layer {
            Layer::Base => &self.keymap,
            Layer::Fn => &self.fn_keymap,
        };
        keymap[slot as usize * 4..][..4].try_into().unwrap()
    }

    fn set_action(&mut self, layer: Layer, slot: u8, action: [u8; 4]) {
        let keymap = match layer {
            Layer::Base => &mut self.keymap,
            Layer::Fn => &mut self.fn_keymap,
        };
        keymap[slot as usize * 4..][..4].copy_from_slice(&action);
    }

    pub fn pairs(&self) -> Vec<Pair> {
        self.board
            .keys()
            .filter_map(|first| {
                let action @ [_, mode, a, b] = self.action(Layer::Base, first.slot);
                if pair_action(mode, a, b) != action || a != first.usage {
                    return None;
                }
                let second = self
                    .board
                    .keys()
                    .find(|k| k.usage == b && self.action(Layer::Base, k.slot) == action)?;
                Some(Pair {
                    first: first.slot,
                    second: second.slot,
                    mode,
                })
            })
            .collect()
    }

    pub fn add_pair(&mut self, pair: Pair) -> Result<(), String> {
        if pair.first == pair.second || !PAIR_MODES.iter().any(|m| m.0 == pair.mode) {
            return Err("Нужны две разные клавиши".into());
        }
        self.room_for_mode()?;
        let action = pair_action(
            pair.mode,
            self.ordinary(pair.first)?,
            self.ordinary(pair.second)?,
        );
        self.set_action(Layer::Base, pair.first, action);
        self.set_action(Layer::Base, pair.second, action);
        Ok(())
    }

    /// Код клавиши, которую никто не занял: снятие режима вернёт её такой же.
    fn ordinary(&self, slot: u8) -> Result<u8, String> {
        let key = self
            .board
            .keys()
            .find(|k| k.slot == slot)
            .ok_or("Нет такой клавиши")?;
        let own = [ACTION_KEY, 0, key.usage, 0];
        if self.board.usage(slot).is_none() || self.action(Layer::Base, slot) != own {
            return Err(format!("Клавиша {} уже занята другой функцией", key.label));
        }
        Ok(key.usage)
    }

    fn room_for_mode(&self) -> Result<(), String> {
        if self.modes().len() + self.pairs().len() >= MODES_MAX {
            return Err(format!("Особых назначений может быть до {MODES_MAX}"));
        }
        Ok(())
    }

    /// Клавиши с особыми режимами.
    pub fn modes(&self) -> Vec<(u8, Mode)> {
        self.board
            .keys()
            .filter_map(|k| {
                let mode = match self.action(Layer::Base, k.slot) {
                    [ACTION_HOLD_TAP, hold, tap, tens] => Mode::HoldTap {
                        hold,
                        tap,
                        ms: u16::from(tens) * 10,
                    },
                    [ACTION_TOGGLE, usage, 0, 0] => Mode::Toggle(usage),
                    [ACTION_DEPTH, id, 0, 0] if usize::from(id) < DEPTH_SLOTS => Mode::Depth(id),
                    _ => return None,
                };
                Some((k.slot, mode))
            })
            .collect()
    }

    /// Коротко: сама клавиша, с удержанием: левый Ctrl.
    pub fn add_hold_tap(&mut self, slot: u8) -> Result<(), String> {
        let tap = self.ordinary(slot)?;
        self.room_for_mode()?;
        self.put_mode(
            slot,
            Mode::HoldTap {
                hold: 0xE0,
                tap,
                ms: 200,
            },
        );
        Ok(())
    }

    pub fn add_toggle(&mut self, slot: u8) -> Result<(), String> {
        let usage = self.ordinary(slot)?;
        self.room_for_mode()?;
        self.put_mode(slot, Mode::Toggle(usage));
        Ok(())
    }

    /// Для начала клавиша работает как обычная, а остальные действия пусты.
    pub fn add_depth(&mut self, slot: u8) -> Result<(), String> {
        let usage = self.ordinary(slot)?;
        self.room_for_mode()?;
        let id = (0..DEPTH_SLOTS as u8)
            .find(|&id| !self.depth_used(id) && self.depth(id) == Depth::default())
            .ok_or("Для действий по глубине больше нет места")?;
        let mut depth = Depth {
            points: [8, 24, 24, 8],
            ..Depth::default()
        };
        depth.outputs[0] = (
            usage,
            [Stage::Hold, Stage::Hold, Stage::Hold, Stage::Nothing],
        );
        self.put_depth(id, depth);
        self.put_mode(slot, Mode::Depth(id));
        Ok(())
    }

    /// Меняет параметры режима, который уже стоит на клавише.
    pub fn set_mode(&mut self, slot: u8, mode: Mode) -> Result<(), String> {
        let same = |m: &(u8, Mode)| {
            m.0 == slot && std::mem::discriminant(&m.1) == std::mem::discriminant(&mode)
        };
        if !self.modes().iter().any(same) {
            return Err("Этого режима на клавише уже нет".into());
        }
        if let Mode::HoldTap { ms, .. } = mode
            && !HOLD.contains(&ms)
        {
            return Err("Удержание бывает от 10 до 1000 мс".into());
        }
        self.put_mode(slot, mode);
        Ok(())
    }

    fn put_mode(&mut self, slot: u8, mode: Mode) {
        let action = match mode {
            Mode::HoldTap { hold, tap, ms } => [ACTION_HOLD_TAP, hold, tap, (ms / 10) as u8],
            Mode::Toggle(usage) => [ACTION_TOGGLE, usage, 0, 0],
            Mode::Depth(id) => [ACTION_DEPTH, id, 0, 0],
        };
        self.set_action(Layer::Base, slot, action);
    }

    fn depth_used(&self, id: u8) -> bool {
        [Layer::Base, Layer::Fn].into_iter().any(|layer| {
            self.board
                .keys()
                .any(|k| self.action(layer, k.slot)[..2] == [ACTION_DEPTH, id])
        })
    }

    pub fn depth(&self, id: u8) -> Depth {
        let cell = &self.depths[usize::from(id) * DEPTH_LEN..][..DEPTH_LEN];
        let stage = |output: usize, point: usize| match cell[12 + point] >> output & 0x11 {
            0 => Stage::Nothing,
            0x10 => Stage::Hold,
            _ => Stage::Tap,
        };
        Depth {
            points: cell[..4].try_into().unwrap(),
            outputs: std::array::from_fn(|i| {
                (
                    cell[5 + i * 2],
                    std::array::from_fn(|point| stage(i, point)),
                )
            }),
        }
    }

    pub fn set_depth(&mut self, id: u8, depth: Depth) -> Result<(), String> {
        let [press, bottom, release, back] = depth.points;
        if depth.points.iter().any(|&p| p == 0 || p > DEPTH_MAX) {
            return Err("Точки бывают от 0,1 до 4 мм".into());
        }
        if press > bottom || back > release {
            return Err(
                "Первая точка не может быть глубже второй, а четвёртая глубже третьей".into(),
            );
        }
        self.put_depth(id, depth);
        Ok(())
    }

    fn put_depth(&mut self, id: u8, depth: Depth) {
        let cell = &mut self.depths[usize::from(id) * DEPTH_LEN..][..DEPTH_LEN];
        cell[..4].copy_from_slice(&depth.points);
        cell[12..].fill(0);
        for (i, (usage, stages)) in depth.outputs.into_iter().enumerate() {
            cell[5 + i * 2] = usage;
            for (point, stage) in stages.into_iter().enumerate() {
                // Младшие четыре бита: нажать, старшие: держать
                cell[12 + point] |= match stage {
                    Stage::Nothing => 0,
                    Stage::Tap => 1 << i,
                    Stage::Hold => 0x10 << i,
                };
            }
        }
    }

    /// `None`, если заводское назначение неизвестно.
    fn factory_action(&self, layer: Layer, key: &Key) -> Option<[u8; 4]> {
        match layer {
            Layer::Base => (key.usage > 0).then_some([ACTION_KEY, 0, key.usage, 0]),
            Layer::Fn => {
                let keymap = self.factory_fn.as_ref()?;
                Some(keymap[key.slot as usize * 4..][..4].try_into().unwrap())
            }
        }
    }

    pub fn function(&self, layer: Layer, slot: u8) -> String {
        action_name(self.action(layer, slot))
    }

    /// Переназначенные клавиши обоих слоёв. Пары сюда не входят.
    pub fn remaps(&self) -> Vec<(Layer, u8)> {
        let pairs = self.pairs();
        let paired = |slot| pairs.iter().any(|p| [p.first, p.second].contains(&slot));
        [Layer::Base, Layer::Fn]
            .into_iter()
            .flat_map(|layer| self.board.keys().map(move |k| (layer, k)))
            .filter(|&(layer, k)| {
                let factory = self.factory_action(layer, k);
                factory.is_some_and(|f| f != self.action(layer, k.slot))
            })
            .filter(|&(layer, k)| layer == Layer::Fn || !paired(k.slot))
            .map(|(layer, k)| (layer, k.slot))
            .collect()
    }

    pub fn remap(&mut self, layer: Layer, slot: u8, action: [u8; 4]) -> Result<(), String> {
        if self.board.label(slot) == "Fn" {
            return Err("Fn переназначить нельзя: пропадёт доступ к её слою".into());
        }
        // SOCD и подобные функции связаны с другими клавишами или таблицами.
        if !matches!(
            self.action(layer, slot)[0],
            0..=ACTION_MEDIA | ACTION_MACRO | ACTION_FUNCTION
        ) {
            return Err(format!(
                "Клавиша {} занята: сначала убери её функцию",
                self.board.label(slot)
            ));
        }
        self.set_action(layer, slot, action);
        Ok(())
    }

    pub fn reset_key(&mut self, layer: Layer, slot: u8) {
        let [kind, id, ..] = self.action(layer, slot);
        let key = self.board.keys().find(|k| k.slot == slot);
        if let Some(factory) = key.and_then(|k| self.factory_action(layer, k)) {
            self.set_action(layer, slot, factory);
        }
        // Иначе ячейка осталась бы занятой навсегда
        if kind == ACTION_DEPTH && usize::from(id) < DEPTH_SLOTS && !self.depth_used(id) {
            self.put_depth(id, Depth::default());
        }
    }

    pub fn remove_pair(&mut self, pair: Pair) {
        for slot in [pair.first, pair.second] {
            self.reset_key(Layer::Base, slot);
        }
    }

    /// Номера и шаги макросов. `None`, если там есть то, чего приложение не понимает.
    pub fn macros(&self) -> Option<Vec<(u8, Vec<Event>)>> {
        let mut found = Vec::new();
        for (id, cell) in self.macros[..MACRO_TABLE].as_chunks().0.iter().enumerate() {
            let at = u32::from_le_bytes(*cell) as usize;
            if at == 0 {
                continue;
            }
            let block = self.macros.get(at..).filter(|_| at >= MACRO_TABLE)?;
            let &[low, high, ..] = block else { return None };
            let count = usize::from(u16::from_le_bytes([low, high]) / 2);
            let events = block.get(4..4 + count * 4).filter(|e| !e.is_empty())?;
            let events = events.as_chunks::<4>().0.iter().map(|e| {
                // Другие виды событий приложение не записывает
                (e[3] >> 4 & 7 == 3).then(|| Event {
                    input: Input::Key(e[2]),
                    press: e[3] & 0x80 != 0,
                    pause: u16::from_le_bytes([e[0], e[1]]),
                })
            });
            found.push((id as u8, events.collect::<Option<_>>()?));
        }
        Some(found)
    }

    pub fn macro_events(&self, id: u8) -> Vec<Event> {
        let mut all = self.macros().unwrap_or_default().into_iter();
        all.find(|m| m.0 == id).map_or(Vec::new(), |m| m.1)
    }

    /// Сколько шагов поместится в этот макрос рядом с остальными.
    pub fn macro_room(&self, id: u8) -> usize {
        let all = self.macros().unwrap_or_default();
        let others = all.iter().filter(|m| m.0 != id);
        let taken: usize = others.map(|m| 4 + m.1.len() * 4).sum();
        (MACROS_LEN - MACRO_TABLE).saturating_sub(taken + 4) / 4
    }

    /// Пустой список удаляет макрос и возвращает его клавишам заводские назначения.
    pub fn set_macro(&mut self, id: u8, events: &[Event]) -> Result<(), String> {
        let mut all = self
            .macros()
            .ok_or("В клавиатуре чужие макросы, приложение их не меняет")?;
        if usize::from(id) >= MACRO_SLOTS || events.len() > self.macro_room(id) {
            return Err("Память для макросов закончилась".into());
        }
        all.retain(|m| m.0 != id);
        if !events.is_empty() {
            all.push((id, events.to_vec()));
        }
        let mut bytes = [0; MACROS_LEN];
        let mut at = MACRO_TABLE;
        for (id, events) in all {
            bytes[usize::from(id) * 4..][..4].copy_from_slice(&(at as u32).to_le_bytes());
            bytes[at..][..2].copy_from_slice(&(events.len() as u16 * 2).to_le_bytes());
            at += 4;
            for event in events {
                let Input::Key(usage) = event.input else {
                    return Err("В макросе клавиатуры бывают только клавиши".into());
                };
                let [low, high] = event.pause.to_le_bytes();
                let kind = if event.press { 0xB0 } else { 0x30 };
                bytes[at..][..4].copy_from_slice(&[low, high, usage, kind]);
                at += 4;
            }
        }
        self.macros = bytes;
        if events.is_empty() {
            for (layer, slot) in self.macro_uses(id) {
                // Где заводское неизвестно, останется пусто, а не ссылка на удалённый макрос
                self.set_action(layer, slot, [0; 4]);
                self.reset_key(layer, slot);
            }
        }
        Ok(())
    }

    /// Клавиши, которые запускают макрос.
    pub fn macro_uses(&self, id: u8) -> Vec<(Layer, u8)> {
        [Layer::Base, Layer::Fn]
            .into_iter()
            .flat_map(|layer| self.board.keys().map(move |k| (layer, k.slot)))
            .filter(|&(layer, slot)| self.action(layer, slot)[..2] == [ACTION_MACRO, id])
            .collect()
    }

    /// Назначения, запускающие записанные макросы.
    pub fn macro_targets(&self) -> Vec<(String, [u8; 4])> {
        let ids = self.macros().unwrap_or_default().into_iter().map(|m| m.0);
        ids.flat_map(|id| [[ACTION_MACRO, id, 0, 0], [ACTION_MACRO, id, 2, 0]])
            .map(|action| (action_name(action), action))
            .collect()
    }

    pub fn to_backup(&self) -> Vec<u8> {
        let mut bytes = self.blocks().concat();
        bytes.extend(self.scale.map(|s| s as u8));
        bytes
    }

    /// Новое дописывается в конец, чтобы старые копии оставались началом новых.
    fn blocks(&self) -> [&[u8]; 8] {
        [
            &self.settings,
            &self.keymap,
            &self.travel,
            &self.fn_keymap,
            &self.effect,
            &self.lit,
            &self.macros,
            &self.depths,
        ]
    }

    fn blocks_mut(&mut self) -> [&mut [u8]; 8] {
        [
            &mut self.settings,
            &mut self.keymap,
            &mut self.travel,
            &mut self.fn_keymap,
            &mut self.effect,
            &mut self.lit,
            &mut self.macros,
            &mut self.depths,
        ]
    }

    /// Правки остаются, а чего они не касались, берётся из `fresh`: иначе запись
    /// вернула бы старые значения.
    pub fn keep_edits(&mut self, base: &Self, fresh: &Self) {
        if self.scale != fresh.scale {
            // Сменилась прошивка, числа значат уже другое
            *self = fresh.clone();
            return;
        }
        self.by_radio = fresh.by_radio;
        self.factory_fn = fresh.factory_fn;
        let known = base.blocks().into_iter().zip(fresh.blocks());
        for (block, (old, new)) in self.blocks_mut().into_iter().zip(known) {
            if *block == *old {
                block.copy_from_slice(new);
            }
        }
    }

    /// Чего в копии нет, остаётся как в `self`.
    pub fn with_backup(&self, bytes: &[u8]) -> Option<Self> {
        if !BACKUP_LENS.contains(&bytes.len()) {
            return None;
        }
        let mut memory = self.clone();
        let mut rest = bytes;
        for block in memory.blocks_mut() {
            let Some((saved, next)) = rest.split_at_checked(block.len()) else {
                break;
            };
            block.copy_from_slice(saved);
            rest = next;
        }
        // Копии без точности сделаны, когда ход всегда был в сотых
        let saved = if let &[a, b] = rest { [a, b] } else { [1, 1] };
        if saved.contains(&0) {
            return None;
        }
        for (i, raw) in memory.travel.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            // В ячейке из четырёх чисел первое не про ход
            let Some(part) = [None, Some(0), Some(1), Some(1)][i % 4] else {
                continue;
            };
            let old = u32::from(u16::from_le_bytes(*raw));
            let new = old * u32::from(self.scale[part]) / u32::from(saved[part]);
            // Ноль значит «выключено», поэтому совсем малое до него не округляется
            *raw = u16::try_from(new.max(old.min(1))).ok()?.to_le_bytes();
        }
        Some(memory)
    }
}

/// `backup` даёт путь к копии настроек модели, рядом лежит последняя записанная подсветка.
pub fn read(api: &HidApi, backup: impl Fn(&str) -> Option<PathBuf>) -> Result<Keyboard, String> {
    let link = connect(api)?;
    Ok(Keyboard {
        firmware: parse_firmware(&link.info),
        memory: read_memory(&link, backup(link.board.id).as_deref(), None)?,
    })
}

/// Записывает изменённые блоки и сверяет память. `base` нужен, чтобы не
/// затереть правки, сделанные другой программой после чтения.
pub fn apply(base: &Memory, wanted: &Memory, backup: &Path) -> Result<(), String> {
    let hid = || HidApi::new().map_err(|e| format!("HID недоступен: {e}"));
    let link = connect(&hid()?)?;
    if link.board != base.board {
        return Err("Подключена другая клавиатура, перечитай настройки".into());
    }
    let current = read_memory(&link, Some(backup), Some(base))?;
    let (mut base, mut wanted) = (base.clone(), wanted.clone());
    Memory::follow_light(&mut base, &mut wanted, &current);
    if current != base {
        return Err("Настройки клавиатуры успели измениться, проверь их и повтори".into());
    }
    if !backup.exists() {
        save_backup(backup, &current.to_backup())?;
    }
    // Неполную копию дополняет: прежние версии остального не меняли.
    let original = load_backup(backup, &current)?.to_backup();
    if fs::read(backup).is_ok_and(|bytes| bytes != original) {
        save_backup(backup, &original)?;
    }
    // Раньше назначений: клавиша не должна ссылаться на пустое место
    if current.macros != wanted.macros {
        write_block(&link.device, CMD_WRITE_MACROS, &wanted.macros)?;
    }
    if current.depths != wanted.depths {
        write_block(&link.device, CMD_WRITE_DEPTHS, &wanted.depths)?;
    }
    if current.travel != wanted.travel {
        write_block(&link.device, CMD_WRITE_TRAVEL, &wanted.travel)?;
    }
    if current.keymap != wanted.keymap {
        write_block(&link.device, CMD_WRITE_KEYMAP, &wanted.keymap)?;
    }
    if current.fn_keymap != wanted.fn_keymap {
        write_block(&link.device, CMD_WRITE_FN, &wanted.fn_keymap)?;
    }
    if current.lit != wanted.lit {
        write_block(&link.device, CMD_WRITE_LIT, &wanted.lit)?;
        sleep(LIGHT_SETTLES);
    }
    if current.effect != wanted.effect {
        write_block(
            &link.device,
            CMD_WRITE_EFFECT,
            &effect_to_write(wanted.effect),
        )?;
        sleep(LIGHT_SETTLES);
        let [effect, r, g, b, _, _, _, _, many, ..] = wanted.effect;
        let answer = read_block::<EFFECT_LEN>(&link.device, CMD_READ_EFFECT);
        let vague = answer.is_ok_and(|a| a[0] == EFFECT_VAGUE);
        let hidden = if vague { effect } else { 0 };
        save_backup(&color_path(backup), &[r, g, b, many, hidden])?;
    }
    let reconnects = current.settings != wanted.settings;
    if reconnects {
        // Ответ может пропасть из-за переподключения, итог покажет сверка.
        write_block(&link.device, CMD_WRITE_SETTINGS, &wanted.settings).ok();
    }
    drop(link);

    let deadline = Instant::now()
        + if reconnects {
            RECONNECT
        } else {
            Duration::ZERO
        };
    loop {
        sleep(Duration::from_millis(100));
        let actual =
            connect(&hid()?).and_then(|link| read_memory(&link, Some(backup), Some(&wanted)));
        match actual {
            Ok(actual) if actual == wanted => return Ok(()),
            _ if Instant::now() < deadline => {}
            Ok(_) => return Err("Клавиатура сохранила не те значения, что были отправлены".into()),
            Err(e) => return Err(e),
        }
    }
}

/// Часть байтов клавиатура ждёт не такими, какими возвращает.
fn effect_to_write(mut effect: [u8; EFFECT_LEN]) -> [u8; EFFECT_LEN] {
    effect[0] = match effect[0] {
        EFFECT_BY_KEY => 128,
        EFFECT_OFF => 0,
        id => id,
    };
    effect[4] = 0xFF;
    effect[14..].copy_from_slice(&[0xAA, 0x55]);
    effect
}

/// `current` даёт то, чего нет в копии.
pub fn load_backup(path: &Path, current: &Memory) -> Result<Memory, String> {
    let bytes = fs::read(path).map_err(|e| format!("Не удалось прочитать копию настроек: {e}"))?;
    current
        .with_backup(&bytes)
        .ok_or("Копия настроек клавиатуры повреждена".into())
}

struct Link {
    board: &'static Board,
    by_radio: bool,
    info: [u8; INFO_LEN],
    device: HidDevice,
}

fn connect(api: &HidApi) -> Result<Link, String> {
    let find = |by_radio: bool| {
        USAGE_PAGES.iter().find_map(|&page| {
            open(api, |d| {
                let (usb, name) = ((d.vendor_id(), d.product_id()), usb_name(d));
                let board = Board::by_name(name);
                let known = if by_radio {
                    usb == RECEIVER && (board.is_some() || name == NAMELESS)
                } else {
                    board.is_some_and(|b| b.usb.contains(&usb))
                };
                known && d.usage_page() == page
            })
        })
    };
    let wired = find(false);
    let by_radio = wired.is_none();
    let (name, device) = wired.or_else(|| find(true)).ok_or_else(|| {
        let custom = api
            .device_list()
            .any(|d| (d.vendor_id(), d.product_id()) == CUSTOM_68);
        if custom {
            "IO Custom 68 настраивается в программе Vial, сайт IO отправляет туда же"
        } else {
            ABSENT
        }
    })??;
    let info: [u8; INFO_LEN] = read_block(&device, CMD_INFO).map_err(|e| {
        if by_radio {
            "Приёмник есть, но клавиатура спит или выключена".into()
        } else {
            e
        }
    })?;
    if info[32] != 0 {
        return Err(
            "Прошивка клавиатуры повреждена, сначала восстанови её на web.io.vision".into(),
        );
    }
    let board = Board::by_name(&name)
        .or_else(|| Board::by_info(&info))
        .ok_or("Приёмник не сказал, какая у него клавиатура. Подключи её кабелем")?;
    Ok(Link {
        board,
        by_radio,
        info,
        device,
    })
}

fn color_path(backup: &Path) -> PathBuf {
    backup.with_extension("color")
}

/// После записи с компьютера клавиатура вместо цвета эффекта всегда отвечает
/// «белый, разноцветный». Настоящий цвет она называет, только если его сменили на ней.
/// shortcut: разноцветный, включённый клавишами Fn, неотличим от этого ответа,
/// и приложение покажет прежний цвет, пока прошивка не научится отвечать честно
fn recall_light(effect: &mut [u8; EFFECT_LEN], saved: &[u8]) {
    let silent = effect[1..4] == [0xFF; 3] && effect[8] == 1;
    if let (true, &[r, g, b, many @ 0..=1, ..]) = (silent, saved) {
        effect[1..4].copy_from_slice(&[r, g, b]);
        effect[8] = many;
    }
    if let (EFFECT_VAGUE, Some(&hidden @ 1..)) = (effect[0], saved.get(4)) {
        effect[0] = hidden;
    }
}

/// Приводит ответы разных прошивок к номерам и шагам из `EFFECTS`, `BRIGHTNESS` и `SPEED`.
fn tidy_effect(effect: &mut [u8; EFFECT_LEN], board: &Board, firmware: &str) {
    effect[0] = match effect[0] {
        128 => EFFECT_BY_KEY,
        0 => EFFECT_OFF,
        id => id,
    };
    if board.id != TYPE_84_PRO_ID {
        return;
    }
    if firmware == "1.32" && effect[9] == 255 {
        effect[9] = 0;
    }
    effect[10] = match (firmware, effect[0], effect[10]) {
        ("1.32", _, speed @ 1..=6) | ("1.36", 11, speed @ 5..=6) => speed - 1,
        ("1.36", 12, 6) => 5,
        ("1.32", _, 11) | ("1.36", 12, 11) => 6,
        ("1.32", _, 16) => 11,
        (_, _, speed) => speed,
    };
}

/// `known` прочитан раньше с той же клавиатуры. Заводской слой берётся из него: он не
/// меняется, а прошивки без него молчат на запрос шесть секунд.
fn read_memory(
    link: &Link,
    backup: Option<&Path>,
    known: Option<&Memory>,
) -> Result<Memory, String> {
    let (board, info, device) = (link.board, &link.info, &link.device);
    let mut effect = read_block(device, CMD_READ_EFFECT)?;
    tidy_effect(&mut effect, board, &parse_firmware(info));
    if let Some(saved) = backup.and_then(|b| fs::read(color_path(b)).ok()) {
        recall_light(&mut effect, &saved);
    }
    // У обычных переключателей хода нет, эти блоки остаются нулями и не пишутся
    let (mut travel, mut depths) = ([0; TRAVEL_LEN], [0; DEPTHS_LEN]);
    if board.magnetic {
        travel = read_block(device, CMD_READ_TRAVEL)?;
        depths = read_block(device, CMD_READ_DEPTHS)?;
    }
    let finer = |yes| if yes { 10 } else { 1 };
    Ok(Memory {
        board,
        by_radio: link.by_radio,
        scale: [finer(info[29] == 2), finer(info[29] > 0)],
        settings: read_block(device, CMD_READ_SETTINGS)?,
        keymap: read_block(device, CMD_READ_KEYMAP)?,
        fn_keymap: read_block(device, CMD_READ_FN)?,
        factory_fn: match known {
            Some(known) => known.factory_fn,
            None => read_block(device, CMD_READ_FACTORY_FN).ok(),
        },
        travel,
        effect,
        lit: read_block(device, CMD_READ_LIT)?,
        macros: read_block(device, CMD_READ_MACROS)?,
        depths,
    })
}

fn read_block<const N: usize>(device: &HidDevice, command: u8) -> Result<[u8; N], String> {
    let mut block = [0; N];
    for (i, part) in block.chunks_mut(CHUNK).enumerate() {
        let at = i * CHUNK;
        let request = request(command, at, part.len(), at + CHUNK >= N, &[]);
        let reply = ask(device, &request, TIMEOUT, |r| reply(r, command, at))?;
        part.copy_from_slice(&reply[8..8 + part.len()]);
    }
    Ok(block)
}

fn write_block(device: &HidDevice, command: u8, block: &[u8]) -> Result<(), String> {
    for (i, part) in block.chunks(CHUNK).enumerate() {
        let at = i * CHUNK;
        let request = request(command, at, part.len(), at + CHUNK >= block.len(), part);
        ask(device, &request, TIMEOUT, |r| reply(r, command, at))?;
    }
    Ok(())
}

/// Номер отчёта 0, 0xAA, команда, длина, адрес (2), 0, признак последнего пакета, 0, данные.
fn request(command: u8, address: usize, len: usize, last: bool, data: &[u8]) -> [u8; 65] {
    let mut report = [0; 65];
    let [low, high] = (address as u16).to_le_bytes();
    report[..8].copy_from_slice(&[0, 0xAA, command, len as u8, low, high, 0, last as u8]);
    report[9..9 + data.len()].copy_from_slice(data);
    report
}

fn reply(report: &[u8], command: u8, address: usize) -> Option<[u8; 64]> {
    let report: [u8; 64] = report.try_into().ok()?;
    let [low, high] = (address as u16).to_le_bytes();
    (report[..2] == [0x55, command] && report[3..5] == [low, high]).then_some(report)
}

/// Версия в BCD: 0x33, 0x01 -> 1.33.
fn parse_firmware(info: &[u8; INFO_LEN]) -> String {
    format!("{:x}.{:02x}", info[9], info[8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factory() -> Memory {
        factory_of("IO Type 68 Magnetic WH")
    }

    fn factory_of(name: &str) -> Memory {
        let board = Board::by_name(name).unwrap();
        let mut memory = Memory {
            board,
            by_radio: false,
            scale: [1, 1],
            settings: [7; SETTINGS_LEN],
            keymap: [0; KEYMAP_LEN],
            fn_keymap: [0; KEYMAP_LEN],
            factory_fn: Some([0; KEYMAP_LEN]),
            travel: [9; TRAVEL_LEN],
            // С живой клавиатуры: снегопад, яркость 1, скорость 5.
            effect: [5, 255, 255, 255, 0, 0, 0, 0, 1, 1, 5, 0, 0, 0, 0, 0],
            lit: [0; LIT_LEN],
            macros: [0; MACROS_LEN],
            depths: [0; DEPTHS_LEN],
        };
        for key in board.keys() {
            memory.set_action(Layer::Base, key.slot, [ACTION_KEY, 0, key.usage, 0]);
        }
        memory
    }

    #[test]
    fn firmware_from_a_real_reply() {
        let mut report = [0; 64];
        report[..18].copy_from_slice(&[
            0x55, 0x10, 0x30, 0, 0, 0, 1, 0, 0, 0, 0, 0x92, 0x45, 0x0C, 0x56, 0x02, 0x33, 0x01,
        ]);
        let body = reply(&report, CMD_INFO, 0).unwrap();
        assert_eq!(parse_firmware(&body[8..56].try_into().unwrap()), "1.33");
        assert_eq!(reply(&report, CMD_READ_KEYMAP, 0), None);
        assert_eq!(reply(&report, CMD_INFO, 56), None);
        assert_eq!(reply(&report[..20], CMD_INFO, 0), None);
    }

    #[test]
    fn layouts_have_distinct_keys_and_even_rows() {
        for board in &BOARDS {
            let mut slots: Vec<u8> = board.keys().map(|k| k.slot).collect();
            let count = slots.len();
            slots.sort();
            slots.dedup();
            assert_eq!(slots.len(), count, "{}", board.id);
            assert!(slots.iter().all(|&s| s < 126));
        }
        let shape = |layout: Layout| {
            let rows = layout.iter().map(|row| row.iter().copied().flatten());
            let count = rows.clone().flatten().count();
            let units = rows.map(|r| r.map(|k| k.gap + k.width).sum::<u8>());
            (count, units.collect::<Vec<_>>())
        };
        assert_eq!(shape(LAYOUT_68), (68, vec![69, 69, 60, 65, 69]));
        assert_eq!(shape(LAYOUT_84), (84, vec![69, 69, 69, 60, 65, 69]));
        assert_eq!(shape(LAYOUT_84_PRO).0, 82);
        assert_eq!(shape(LAYOUT_105), (105, vec![86, 86, 86, 82, 86, 82]));
        assert_eq!(shape(LAYOUT_TKL), (87, vec![73, 73, 73, 60, 69, 73]));
    }

    #[test]
    fn every_supported_name_finds_its_board() {
        for (name, id) in [
            ("IO Type 68 Magnetic WH", "type68"),
            ("Type 68 Magnetic Pro BL", "type68-magnetic-pro"),
            ("Type 68 Magnetic Pro WH 2.4G", "type68-magnetic-pro"),
            ("IO Type 68 Pro ICE", "type68-pro"),
            ("IO Type 68 Pro 2.4G", "type68-pro"),
            ("IO Type 68 SE WH", "type68-se"),
            ("IO typex", "typex"),
            ("Typex Magnetic Black", "typex-magnetic"),
            ("IO Type 84 Pro Wireless Ice Cream", "type84-pro"),
            ("IO Type 84 Pro BL 2.4G", "type84-pro"),
            ("IO Type 84 Ice Cream", "type84"),
            ("IO Type 84 Magnetic Black", "type84-magnetic"),
            ("Type 84 Magnetic FE", "type84-magnetic-fe"),
            ("Type 84 Magnetic Ghost", "type84-magnetic-ghost"),
            ("Type 84 Magnetic Sakura", "type84-magnetic-sakura"),
            ("Type 84 Magnetic Pro WH 2.4G", "type84-magnetic-pro"),
            ("Type 105 Magnetic", "type105-magnetic"),
        ] {
            assert_eq!(Board::by_name(name).map(|b| b.id), Some(id), "{name}");
        }
        for other in [NAMELESS, "USB Keyboard", "Magic Keyboard", ""] {
            assert_eq!(Board::by_name(other), None);
        }
        let dongle = |vid: u16, pid: u16, maker: u8, product: u8| {
            let mut info = [0; INFO_LEN];
            info[4..6].copy_from_slice(&vid.to_le_bytes());
            info[6..8].copy_from_slice(&pid.to_le_bytes());
            (info[12], info[14]) = (maker, product);
            Board::by_info(&info).map(|b| b.id)
        };
        assert_eq!(dongle(0, 0, 7, 0), Some("type68-pro"));
        assert_eq!(dongle(SONIX, 32777, 7, 23), Some("type84-pro"));
        assert_eq!(dongle(SONIX, 32969, 7, 35), Some("type68-magnetic-pro"));
        assert_eq!(dongle(SONIX, 32969, 8, 35), None);
    }

    #[test]
    fn finer_travel_scale_and_radio_settings() {
        let mut memory = factory();
        memory.scale = [10, 10];
        let mut travel = Travel {
            actuation: 120,
            press: 10,
            release: 20,
        };
        memory.set_travel(34, travel).unwrap();
        assert_eq!(memory.travel[274..276], 1200u16.to_le_bytes());
        // Доли мельче сотых у нетронутых значений остаются
        memory.travel[276] = 105;
        travel.actuation = 130;
        memory.set_travel(34, travel).unwrap();
        assert_eq!(memory.travel[276], 105);
        memory.travel[276] = 5;
        assert_eq!(memory.travel(34).press, 1, "включено, а не ноль");

        memory.by_radio = true;
        let cable = memory.settings[OFFSET_POLLING];
        memory.set_polling(8000);
        memory.set_sleep(10);
        assert_eq!(memory.polling_hz(), Some(8000));
        assert_eq!(memory.sleep_minutes(), 10);
        assert_eq!(memory.settings[18..20], [0x40, 0x1F]);
        assert_eq!(memory.settings[OFFSET_POLLING], cable);
    }

    #[test]
    fn unknown_factory_actions_are_never_invented() {
        let mut memory = factory_of("Type 68 Magnetic Pro BL");
        memory.factory_fn = None;
        let volume = [3, 0xE9, 0, 0];
        // Заводское назначение ручки видно только в самой клавиатуре
        memory.set_action(Layer::Base, 13, volume);
        memory.set_action(Layer::Fn, 33, volume);
        assert_eq!(memory.remaps(), []);
        let before = memory.clone();
        memory.reset_key(Layer::Base, 13);
        memory.reset_key(Layer::Fn, 33);
        assert_eq!(memory, before);
        assert!(memory.add_toggle(13).is_err());
        memory.remap(Layer::Base, 13, [2, 0, 4, 0]).unwrap();
        assert_eq!(memory.function(Layer::Base, 13), "A");

        memory.set_macro(0, &taps(1)).unwrap();
        let start = memory.macro_targets()[0].1;
        memory.remap(Layer::Base, 13, start).unwrap();
        memory.set_macro(0, &[]).unwrap();
        assert_eq!(memory.action(Layer::Base, 13), [0; 4]);
    }

    #[test]
    fn light_answers_of_other_firmwares() {
        let tidy = |name, firmware, mode, brightness, speed| {
            let mut effect = [0; EFFECT_LEN];
            (effect[0], effect[9], effect[10]) = (mode, brightness, speed);
            tidy_effect(&mut effect, Board::by_name(name).unwrap(), firmware);
            (effect[0], effect[9], effect[10])
        };
        let (plain, pro) = ("Type 84 Black", "Type 84 Pro BL");
        assert_eq!(tidy(plain, "1.32", 128, 255, 6), (20, 255, 6));
        assert_eq!(tidy(plain, "1.32", 0, 1, 1), (21, 1, 1));
        assert_eq!(tidy(pro, "1.32", 5, 255, 6), (5, 0, 5));
        assert_eq!(tidy(pro, "1.32", 5, 3, 1), (5, 3, 0));
        assert_eq!(tidy(pro, "1.36", 11, 3, 5), (11, 3, 4));
        assert_eq!(tidy(pro, "1.36", 12, 3, 11), (12, 3, 6));
        assert_eq!(tidy(pro, "1.36", 5, 3, 5), (5, 3, 5));
        let recalled = |mode, saved: &[u8]| {
            let mut effect = [0; EFFECT_LEN];
            effect[0] = mode;
            recall_light(&mut effect, saved);
            effect[0]
        };
        assert_eq!(recalled(3, &[0, 0, 0, 0, 20]), 20);
        assert_eq!(recalled(3, &[0, 0, 0, 0, 0]), 3);
        assert_eq!(recalled(5, &[0, 0, 0, 0, 20]), 5);
    }

    #[test]
    fn travel_touches_only_its_own_bytes() {
        let before = factory();
        let mut memory = before.clone();
        let travel = Travel {
            actuation: 120,
            press: 10,
            release: 300,
        };
        memory.set_travel(34, travel).unwrap();
        assert_eq!(memory.travel(34), travel);
        assert_eq!(memory.travel[272..280], [9, 9, 120, 0, 10, 0, 44, 1]);
        let changed = (0..TRAVEL_LEN).filter(|&i| memory.travel[i] != before.travel[i]);
        assert!(changed.into_iter().all(|i| (274..280).contains(&i)));

        for bad in [
            (9, 0, 0),
            (321, 0, 0),
            (0, 0, 0),
            (120, 0, 10),
            (120, 10, 321),
        ] {
            let (actuation, press, release) = bad;
            let unchanged = memory.clone();
            assert!(
                memory
                    .set_travel(
                        34,
                        Travel {
                            actuation,
                            press,
                            release
                        }
                    )
                    .is_err()
            );
            assert_eq!(memory, unchanged);
        }
    }

    #[test]
    fn socd_pairs_round_trip() {
        let before = factory();
        let mut memory = before.clone();
        let pair = Pair {
            first: 49,
            second: 51,
            mode: 3,
        };
        memory.add_pair(pair).unwrap();
        // Так пару A и D хранит живая клавиатура.
        assert_eq!(memory.action(Layer::Base, 49), [11, 3, 4, 7]);
        assert_eq!(memory.action(Layer::Base, 51), [11, 3, 4, 7]);
        assert_eq!(memory.pairs(), [pair]);
        assert!(
            memory
                .add_pair(Pair {
                    first: 49,
                    second: 50,
                    mode: 1
                })
                .is_err()
        );
        assert!(
            memory
                .add_pair(Pair {
                    first: 50,
                    second: 50,
                    mode: 1
                })
                .is_err()
        );
        assert!(
            memory
                .add_pair(Pair {
                    first: 50,
                    second: 85,
                    mode: 1
                })
                .is_err()
        );
        memory.remove_pair(pair);
        assert_eq!(memory, before);
    }

    #[test]
    fn remap_round_trip() {
        let before = factory();
        let mut memory = before.clone();
        let target = |name| targets().find(|t| t.0 == name).unwrap().1;
        assert_eq!(target("Калькулятор"), [3, 0x92, 1, 0]);
        assert_eq!(target("F12"), [2, 0, 0x45, 0]);
        memory.remap(Layer::Base, 48, target("Esc")).unwrap();
        memory.remap(Layer::Base, 103, target("Громче")).unwrap();
        assert_eq!(memory.remaps(), [(Layer::Base, 103), (Layer::Base, 48)]);
        assert_eq!(memory.function(Layer::Base, 103), "Громче");
        // Переназначенная клавиша не годится для SOCD, а занятая SOCD для назначения.
        let pair = |first, second| Pair {
            first,
            second,
            mode: 3,
        };
        assert!(memory.add_pair(pair(48, 50)).is_err());
        memory.add_pair(pair(49, 51)).unwrap();
        assert_eq!(memory.remaps().len(), 2);
        assert!(memory.remap(Layer::Base, 49, target("Esc")).is_err());
        assert!(memory.remap(Layer::Base, 85, target("Esc")).is_err());
        memory.remove_pair(pair(49, 51));
        memory.reset_key(Layer::Base, 48);
        memory.reset_key(Layer::Base, 103);
        assert_eq!(memory, before);
    }

    #[test]
    fn fn_layer_is_separate_and_resets_to_factory() {
        let mut before = factory();
        // Заводские Fn+Del и Fn+1 с живой клавиатуры.
        before.set_action(Layer::Fn, 106, [13, 0, 0, 1]);
        before.set_action(Layer::Fn, 17, [2, 0, 0x3A, 0]);
        before.factory_fn = Some(before.fn_keymap);
        assert_eq!(before.remaps(), []);
        assert_eq!(before.function(Layer::Fn, 106), "Сброс настроек");
        assert_eq!(before.function(Layer::Fn, 17), "F1");
        assert_eq!(before.function(Layer::Fn, 33), "ничего не задано");

        let mut memory = before.clone();
        for slot in [106, 17, 33] {
            memory.remap(Layer::Fn, slot, [3, 0xE9, 0, 0]).unwrap();
        }
        assert!(memory.remap(Layer::Fn, 85, [3, 0xE9, 0, 0]).is_err());
        assert_eq!(memory.keymap, before.keymap);
        assert_eq!(memory.remaps().len(), 3);
        for (layer, slot) in memory.remaps() {
            memory.reset_key(layer, slot);
        }
        assert_eq!(memory, before);
    }

    #[test]
    fn targets_are_distinct_and_cover_the_layout() {
        let all: Vec<_> = targets().collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[..i].iter().all(|b| a.0 != b.0 && a.1 != b.1), "{}", a.0);
        }
        let keys = BOARDS.iter().flat_map(Board::keys);
        for key in keys.filter(|k| k.label != "Fn" && k.usage > 0) {
            let own = [ACTION_KEY, 0, key.usage, 0];
            assert!(all.iter().any(|t| t.1 == own), "{}", key.label);
        }
    }

    #[test]
    fn polling_and_backup() {
        let mut memory = factory();
        assert_eq!(memory.polling_hz(), None);
        memory.set_polling(4000);
        assert_eq!((memory.polling_hz(), memory.settings[5]), (Some(4000), 5));
        // Старая копия без слоя Fn оставляет текущий слой.
        let mut other = factory();
        other.remap(Layer::Fn, 33, [2, 0, 4, 0]).unwrap();
        let bytes = memory.to_backup();
        assert_eq!(other.with_backup(&bytes), Some(memory.clone()));
        other.set_lit(34, [255; 3]);
        let old = other.with_backup(&bytes[..BACKUP_LENS[0]]).unwrap();
        assert_eq!(old.settings, memory.settings);
        assert_eq!(old.fn_keymap, other.fn_keymap);
        let without_light = other.with_backup(&bytes[..BACKUP_LENS[1]]).unwrap();
        assert_eq!(without_light.fn_keymap, memory.fn_keymap);
        assert_eq!(without_light.lit, other.lit);
        other.set_macro(3, &taps(1)).unwrap();
        let without_macros = other.with_backup(&bytes[..BACKUP_LENS[2]]).unwrap();
        assert_eq!(without_macros.macros, other.macros);
        other.add_depth(49).unwrap();
        let without_depths = other.with_backup(&bytes[..BACKUP_LENS[3]]).unwrap();
        assert_eq!(without_depths.depths, other.depths);
        assert_eq!(other.with_backup(&bytes[1..]), None);
    }

    #[test]
    fn backup_keeps_travel_when_firmware_precision_changes() {
        let travel = Travel {
            actuation: 120,
            press: 1,
            release: 0,
        };
        let mut plain = factory();
        for key in TYPE_68.keys() {
            plain
                .set_travel(
                    key.slot,
                    Travel {
                        release: 1,
                        ..travel
                    },
                )
                .unwrap();
        }
        let mut finer = plain.clone();
        finer.scale = [10, 10];
        let bytes = plain.to_backup();
        // И в копии без точности ход в сотых
        for bytes in [&bytes[..], &bytes[..BACKUP_LENS[4]]] {
            let moved = finer.with_backup(bytes).unwrap();
            assert_eq!(moved.travel(34), plain.travel(34));
            assert_eq!(moved.travel[274..276], 1200u16.to_le_bytes());
            assert_eq!(moved.travel[272..274], plain.travel[272..274]);
            let back = plain.with_backup(&moved.to_backup()).unwrap();
            assert_eq!(back.travel(34), plain.travel(34));
        }
    }

    #[test]
    fn edits_survive_a_cable_swap_and_outside_changes() {
        let base = factory();
        let mut draft = base.clone();
        draft.remap(Layer::Base, 34, [2, 0, 4, 0]).unwrap();
        let mut fresh = base.clone();
        fresh.by_radio = true;
        fresh.set_polling(4000);
        fresh.remap(Layer::Fn, 33, [2, 0, 5, 0]).unwrap();
        let mut expected = fresh.clone();
        expected.remap(Layer::Base, 34, [2, 0, 4, 0]).unwrap();
        draft.keep_edits(&base, &fresh);
        assert_eq!(draft, expected);
        // После смены точности прежние числа хода опасны
        fresh.scale = [10, 10];
        draft.keep_edits(&base, &fresh);
        assert_eq!(draft, fresh);
    }

    fn taps(count: usize) -> Vec<Event> {
        let mut events = Vec::new();
        (0..count).for_each(|_| crate::macros::tap(&mut events, Input::Key(4)));
        events
    }

    #[test]
    fn macros_round_trip_and_release_their_keys() {
        let before = factory();
        let mut memory = before.clone();
        let mut first = taps(1);
        first[1].pause = 300;
        memory.set_macro(2, &first).unwrap();
        // Адрес в таблице. Длина, потом пауза, код и нажатие 0xB0 или отпускание 0x30.
        assert_eq!(memory.macros[8..12], [0x90, 1, 0, 0]);
        assert_eq!(
            memory.macros[400..412],
            [4, 0, 0, 0, 0, 0, 4, 0xB0, 0x2C, 1, 4, 0x30]
        );
        memory.set_macro(0, &taps(3)).unwrap();
        assert_eq!(memory.macros(), Some(vec![(0, taps(3)), (2, first)]));

        let targets = memory.macro_targets();
        assert_eq!(targets[2].0, "Макрос 3");
        assert_eq!(targets[3].0, "Макрос 3 по кругу");
        memory.remap(Layer::Fn, 33, targets[2].1).unwrap();
        assert_eq!(memory.function(Layer::Fn, 33), "Макрос 3");
        assert_eq!(memory.macro_uses(2), [(Layer::Fn, 33)]);

        let room = memory.macro_room(0);
        assert!(memory.set_macro(0, &taps(room / 2 + 1)).is_err());
        memory.set_macro(0, &taps(room / 2)).unwrap();
        for id in [0, 2] {
            memory.set_macro(id, &[]).unwrap();
        }
        assert_eq!(memory, before);
    }

    #[test]
    fn modes_round_trip() {
        let before = factory();
        let mut memory = before.clone();
        let deeper = Pair {
            first: 49,
            second: 51,
            mode: PAIR_DEEPER,
        };
        memory.add_pair(deeper).unwrap();
        assert_eq!(memory.action(Layer::Base, 51), [12, 0, 4, 7]);
        assert_eq!(memory.pairs(), [deeper]);
        memory.remove_pair(deeper);

        memory.add_hold_tap(48).unwrap();
        assert_eq!(memory.action(Layer::Base, 48), [9, 0xE0, 0x39, 20]);
        let mode = Mode::HoldTap {
            hold: 0xE1,
            tap: 0x29,
            ms: 1000,
        };
        memory.set_mode(48, mode).unwrap();
        assert_eq!(memory.function(Layer::Base, 48), "Esc / Левый Shift");
        memory.add_toggle(67).unwrap();
        assert_eq!(memory.action(Layer::Base, 67), [10, 6, 0, 0]);
        memory.add_depth(34).unwrap();
        memory.add_depth(50).unwrap();
        assert_eq!(
            memory.modes(),
            [
                (34, Mode::Depth(0)),
                (48, mode),
                (50, Mode::Depth(1)),
                (67, Mode::Toggle(6)),
            ]
        );
        let valid = memory.clone();
        assert!(
            memory.set_mode(48, Mode::Toggle(4)).is_err(),
            "другой режим"
        );
        let long = Mode::HoldTap {
            hold: 1,
            tap: 1,
            ms: 1010,
        };
        assert!(memory.set_mode(48, long).is_err());
        assert!(memory.add_toggle(48).is_err(), "клавиша занята");
        assert!(memory.add_depth(85).is_err(), "Fn не трогаем");
        assert_eq!(memory, valid);

        memory.remove_pair(deeper);
        for slot in [34, 48, 50, 67] {
            memory.reset_key(Layer::Base, slot);
        }
        assert_eq!(memory, before);
    }

    #[test]
    fn depth_round_trip() {
        let mut memory = factory();
        let mut depth = Depth {
            points: [10, 36, 36, 10],
            ..Depth::default()
        };
        depth.outputs[0] = (
            0x1A,
            [Stage::Hold, Stage::Nothing, Stage::Nothing, Stage::Tap],
        );
        depth.outputs[3] = (0xE1, [Stage::Nothing, Stage::Tap, Stage::Hold, Stage::Hold]);
        memory.set_depth(2, depth).unwrap();
        // Точки, коды через один, затем по байту на точку: биты нажатия и удержания.
        assert_eq!(
            memory.depths[32..48],
            [
                10, 36, 36, 10, 0, 0x1A, 0, 0, 0, 0, 0, 0xE1, 0x10, 0x08, 0x80, 0x81
            ]
        );
        assert_eq!(memory.depth(2), depth);
        for points in [[0, 1, 1, 1], [1, 41, 1, 1], [9, 8, 9, 9], [1, 9, 8, 9]] {
            assert!(memory.set_depth(2, Depth { points, ..depth }).is_err());
        }
        assert_eq!(memory.depth(2), depth);
    }

    #[test]
    #[ignore = "пишет режимы в подключённую клавиатуру и возвращает всё обратно"]
    fn real_keyboard_modes_and_restore() {
        let dump = || read(&HidApi::new().unwrap(), |_| None).unwrap().memory;
        let before = dump();
        let backup = std::env::temp_dir().join(format!("galileo-mod-{}.bin", std::process::id()));
        let mut wanted = before.clone();
        // Ins, PgUp, Del, PgDn, U: их случайно не нажмут.
        wanted.add_hold_tap(103).unwrap();
        wanted.add_toggle(105).unwrap();
        wanted.add_depth(106).unwrap();
        let mut depth = wanted.depth(0);
        depth.outputs[3] = (0xE1, [Stage::Nothing, Stage::Tap, Stage::Hold, Stage::Hold]);
        wanted.set_depth(0, depth).unwrap();
        wanted
            .add_pair(Pair {
                first: 108,
                second: 39,
                mode: PAIR_DEEPER,
            })
            .unwrap();
        let written = apply(&before, &wanted, &backup);
        let during = dump();
        let restored = apply(&during, &load_backup(&backup, &during).unwrap(), &backup);
        println!("{written:?} {restored:?}");
        assert_eq!(dump(), before, "память клавиатуры отличается от исходной");
        assert_eq!(during, wanted);
        written.and(restored).unwrap();
        fs::remove_file(backup).unwrap();
    }

    #[test]
    fn foreign_macros_are_left_alone() {
        // Адрес за краем, адрес внутри таблицы, событие мыши, нулевая длина.
        let broken: [(usize, &[u8]); 4] = [
            (0, &[0, 0x80, 0, 0]),
            (0, &[8, 0, 0, 0]),
            (407, &[0x90]),
            (400, &[0, 0]),
        ];
        for (at, bytes) in broken {
            let mut memory = factory();
            memory.set_macro(0, &taps(1)).unwrap();
            memory.macros[at..][..bytes.len()].copy_from_slice(bytes);
            let before = memory.clone();
            assert_eq!(memory.macros(), None, "{at}");
            assert!(memory.set_macro(1, &taps(1)).is_err());
            assert_eq!(memory, before);
        }
    }

    #[test]
    #[ignore = "пишет макрос в подключённую клавиатуру и возвращает всё обратно"]
    fn real_keyboard_macro_and_restore() {
        let dump = || read(&HidApi::new().unwrap(), |_| None).unwrap().memory;
        let before = dump();
        let backup = std::env::temp_dir().join(format!("galileo-mac-{}.bin", std::process::id()));
        let mut wanted = before.clone();
        wanted
            .set_macro(0, &taps(wanted.macro_room(0) / 2))
            .unwrap();
        let written = apply(&before, &wanted, &backup);
        let during = dump();
        let restored = apply(&during, &load_backup(&backup, &during).unwrap(), &backup);
        println!("{written:?} {restored:?}");
        assert_eq!(dump(), before, "память клавиатуры отличается от исходной");
        assert_eq!(during.macros, wanted.macros);
        written.and(restored).unwrap();
        fs::remove_file(backup).unwrap();
    }

    #[test]
    fn light_is_written_the_way_the_keyboard_expects() {
        let mut memory = factory();
        let light = Light {
            effect: EFFECT_BY_KEY,
            color: Some([1, 2, 3]),
            brightness: 3,
            speed: 4,
            reverse: true,
        };
        memory.set_light(light);
        assert_eq!(memory.light(), light);
        // Такой ответ и такая запись проверены на живой клавиатуре.
        assert_eq!(
            effect_to_write(memory.effect),
            [128, 1, 2, 3, 255, 0, 0, 0, 0, 3, 4, 1, 0, 0, 0xAA, 0x55]
        );
        memory.set_lit(34, [9, 0, 7]);
        assert_eq!(memory.lit[136..140], [34, 9, 0, 7]);
        assert_eq!(
            [33, 34, 35].map(|s| memory.lit(s)),
            [[0; 3], [9, 0, 7], [0; 3]]
        );
    }

    #[test]
    fn saved_color_replaces_only_the_silent_answer() {
        let recalled = |color: [u8; 3], many, saved: &[u8]| {
            let mut effect = factory().effect;
            effect[1..4].copy_from_slice(&color);
            effect[8] = many;
            recall_light(&mut effect, saved);
            let mut memory = factory();
            memory.effect = effect;
            memory.light().color
        };
        assert_eq!(recalled([255; 3], 1, &[255, 0, 0, 0]), Some([255, 0, 0]));
        assert_eq!(recalled([255; 3], 1, &[255, 255, 255, 1]), None);
        assert_eq!(recalled([255; 3], 1, &[255, 0]), None, "файл повреждён");
        // Так клавиатура ответила после Fn+Enter.
        assert_eq!(recalled([0, 0, 255], 0, &[255, 0, 0, 0]), Some([0, 0, 255]));
    }

    #[test]
    fn light_changed_by_fn_keys_does_not_conflict_with_other_edits() {
        let old = factory();
        let mut fresh = old.clone();
        fresh.effect[9] = 5;
        let (mut base, mut wanted) = (old.clone(), old.clone());
        wanted.set_polling(4000);
        Memory::follow_light(&mut base, &mut wanted, &fresh);
        assert_eq!(base, fresh);
        assert_eq!(
            (wanted.light().brightness, wanted.polling_hz()),
            (5, Some(4000))
        );
        // Свои правки подсветки чужими не затираются.
        let (mut base, mut wanted) = (old.clone(), old.clone());
        wanted.effect[9] = 2;
        Memory::follow_light(&mut base, &mut wanted, &fresh);
        assert_eq!((base.effect[9], wanted.effect[9]), (1, 2));
    }

    #[test]
    #[ignore = "меняет подсветку подключённой клавиатуры и возвращает обратно"]
    fn real_keyboard_light_and_restore() {
        let backup = std::env::temp_dir().join(format!("galileo-light-{}.bin", std::process::id()));
        let dump = || {
            read(&HidApi::new().unwrap(), |_| Some(backup.clone()))
                .unwrap()
                .memory
        };
        let before = dump();
        let mut results = Vec::new();
        for effect in EFFECTS.iter().map(|e| e.id) {
            let now = dump();
            let mut wanted = now.clone();
            wanted.set_light(Light {
                effect,
                color: Some([255, 0, 0]),
                brightness: 3,
                speed: 2,
                reverse: false,
            });
            if effect == EFFECT_BY_KEY {
                [34, 49, 50, 51]
                    .iter()
                    .for_each(|&s| wanted.set_lit(s, [0, 255, 0]));
            }
            results.push((effect, apply(&now, &wanted, &backup)));
        }
        let now = dump();
        let restored = apply(&now, &load_backup(&backup, &now).unwrap(), &backup);
        println!("{results:?} {restored:?}");
        assert_eq!(dump(), before, "память клавиатуры отличается от исходной");
        assert!(restored.is_ok() && results.iter().all(|r| r.1.is_ok()));
        fs::remove_file(color_path(&backup)).unwrap();
        fs::remove_file(backup).unwrap();
    }

    #[test]
    #[ignore = "нужна подключённая клавиатура, только чтение"]
    fn real_keyboard_read() {
        let keyboard = read(&HidApi::new().unwrap(), |_| None).unwrap();
        let memory = &keyboard.memory;
        println!(
            "{} {} {:?} Гц",
            memory.board.name,
            keyboard.firmware,
            memory.polling_hz()
        );
        println!("{:?}", memory.pairs());
        for key in memory.board.keys() {
            if memory.action(Layer::Base, key.slot) != [ACTION_KEY, 0, key.usage, 0] {
                println!(
                    "{}: назначение {:02x?}",
                    key.label,
                    memory.action(Layer::Base, key.slot)
                );
            }
            if memory.travel(key.slot).actuation != 0 {
                println!("{}: {:?}", key.label, memory.travel(key.slot));
            }
        }
    }

    #[test]
    #[ignore = "пишет в подключённую клавиатуру и возвращает всё обратно"]
    fn real_keyboard_write_and_restore() {
        let dump = || read(&HidApi::new().unwrap(), |_| None).unwrap().memory;
        let before = dump();
        let backup = std::env::temp_dir().join(format!("galileo-kbd-{}.bin", std::process::id()));
        let mut wanted = before.clone();
        let (insert, page_up) = (103, 105);
        wanted
            .set_travel(
                insert,
                Travel {
                    actuation: 150,
                    press: 30,
                    release: 40,
                },
            )
            .unwrap();
        wanted
            .add_pair(Pair {
                first: insert,
                second: page_up,
                mode: 4,
            })
            .unwrap();
        let keys_written = apply(&before, &wanted, &backup);
        let mut faster = dump();
        faster.set_polling(if before.polling_hz() == Some(1000) {
            4000
        } else {
            1000
        });
        let started = Instant::now();
        let polling_written = apply(&dump(), &faster, &backup);
        println!("смена частоты: {:?}", started.elapsed());
        let during = dump();
        let restored = apply(&during, &load_backup(&backup, &during).unwrap(), &backup);
        let after = dump();
        println!("{keys_written:?} {polling_written:?} {restored:?}");
        println!(
            "{:?} Гц, {:?}, {:?}",
            during.polling_hz(),
            during.pairs(),
            during.travel(insert)
        );
        assert_eq!(after, before, "память клавиатуры отличается от исходной");
        assert_eq!(during, faster);
        keys_written.and(polling_written).and(restored).unwrap();
        fs::remove_file(backup).unwrap();
    }
}
