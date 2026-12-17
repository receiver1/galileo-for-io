//! Мыши IO: заряд и настройки в памяти. Память у всех устроена одинаково.

use crate::devices::{ABSENT, ask, open, save_backup, usb_name};
use crate::macros::{Event, Input};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::{fs, path::Path, time::Duration};

pub const VID: u16 = 0x3554;
/// Сначала по кабелю: так мышь на связи всегда. Затем приёмники.
const WIRED_PIDS: [u16; 4] = [0xFB3F, 0xFB09, 0xF511, 0xF57D];
const RECEIVER_PIDS: [u16; 5] = [0xFB40, 0xFB08, 0xF5D5, 0xF57C, 0xF57E];
pub const AIROX: [(u16, u16); 3] = [(9370, 23599), (9354, 23854), (9354, 24110)];
/// Номер производителя в ответе мыши.
const VENDOR: u8 = 26;
const USAGE_PAGE: u16 = 0xFF02;
const REPORT_ID: u8 = 8;

const CMD_IDENTITY: u8 = 1;
const CMD_ONLINE: u8 = 3;
const CMD_BATTERY: u8 = 4;
const CMD_WRITE: u8 = 7;
const CMD_READ: u8 = 8;
/// Столько байт данных помещается в один пакет.
const CHUNK: usize = 10;
const TIMEOUT: Duration = Duration::from_millis(500);

const ADDR_POLLING: u16 = 0;
const ADDR_STAGE_COUNT: u16 = 2;
const ADDR_ACTIVE_STAGE: u16 = 4;
const ADDR_LOD: u16 = 10;
const ADDR_DPI: u16 = 12;
const ADDR_BUTTONS: u16 = 96;
const ADDR_DEBOUNCE: u16 = 169;
const ADDR_MOTION_SYNC: u16 = 171;
const ADDR_SLEEP: u16 = 173;
const ADDR_ANGLE_SNAP: u16 = 175;
const ADDR_RIPPLE: u16 = 177;
const ADDR_BOOST: u16 = 181;
const ADDR_BOOST_TIME: u16 = 183;
const ADDR_SENSOR_MODE: u16 = 185;
const ADDR_MACROS: u16 = 768;
/// Место под один макрос: имя, число событий, события по пять байт, сумма.
const MACRO_LEN: usize = 384;
const MACRO_SLOTS: u8 = 16;
const MACRO_COUNT_AT: usize = 31;
pub const MACRO_EVENTS: usize = 70;
/// Второй параметр действия «макрос».
pub const REPEATS: [(u8, &str); 3] = [
    (1, "Один раз"),
    (254, "Пока держишь"),
    (253, "До повторного нажатия"),
];
pub const ACTION_MACRO: u8 = 6;
/// Область настроек целиком; макросы лежат дальше.
const IMAGE_LEN: usize = 256;

/// Код в памяти и частота опроса в Гц.
const POLLING: [(u8, u16); 7] = [
    (8, 125),
    (4, 250),
    (2, 500),
    (1, 1000),
    (16, 2000),
    (32, 4000),
    (64, 8000),
];
/// Вид связи из ответа мыши и наибольшая частота опроса.
const LINKS: [(u8, u16); 4] = [(1, 4000), (3, 8000), (4, 2000), (5, 8000)];
/// У остальных видов связи и у молчащих моделей.
const SLOW_LINK: u16 = 1000;
/// Десятки секунд и подпись.
pub const SLEEP: [(u8, &str); 8] = [
    (1, "10 с"),
    (3, "30 с"),
    (6, "1 мин"),
    (12, "2 мин"),
    (18, "3 мин"),
    (30, "5 мин"),
    (60, "10 мин"),
    (90, "15 мин"),
];
pub const SENSOR_MODES: [(u8, &str); 2] = [(0, "Экономный"), (1, "Производительный")];
/// С этой частоты опроса режим сенсора всегда производительный.
pub const FAST_POLLING: u16 = 2000;

/// Вид действия и два его параметра.
pub type Action = [u8; 3];
const LEFT_CLICK: Action = [1, 1, 0];
/// Кнопки в порядке ячеек памяти и их заводские действия.
type Buttons = [(&'static str, Action); BUTTON_COUNT];
const BUTTON_COUNT: usize = 6;
const BUTTONS: Buttons = [
    ("Левая", LEFT_CLICK),
    ("Правая", [1, 2, 0]),
    ("Колесо", [1, 4, 0]),
    ("Боковая задняя", [1, 8, 0]),
    ("Боковая передняя", [1, 16, 0]),
    ("Кнопка DPI", [2, 1, 0]),
];

/// От сенсора зависит запись DPI и часть настроек.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sensor {
    S3950,
    S3395,
    S3311,
}

#[derive(Debug, PartialEq)]
pub struct Model {
    /// Метка в профилях и копиях настроек.
    pub id: &'static str,
    pub name: &'static str,
    /// Подпись в доке.
    pub short: &'static str,
    /// Номера модели в ответе мыши.
    numbers: &'static [u8],
    sensor: Sensor,
    /// В памяти восемь ячеек, но производитель отдаёт моделям меньше.
    pub stages: usize,
    /// До этого DPI шаг 50, дальше 100.
    fine_dpi: u32,
    pub max_dpi: u32,
    pub buttons: Buttons,
}

const AURORA_PRO: Model = Model {
    id: "aurora",
    name: "IO Aurora Pro",
    short: "Aurora",
    numbers: &[4, 5],
    sensor: Sensor::S3950,
    stages: 4,
    fine_dpi: 26000,
    max_dpi: 30000,
    buttons: BUTTONS,
};
/// Из них на живом устройстве проверена только Aurora Pro, остальные по веб-версии.
pub static MODELS: [Model; 5] = [
    AURORA_PRO,
    Model {
        id: "aurora-3395",
        name: "IO Aurora",
        numbers: &[2],
        sensor: Sensor::S3395,
        max_dpi: 26000,
        ..AURORA_PRO
    },
    Model {
        id: "ergo-pro",
        name: "IO Ergo Pro",
        short: "Ergo",
        numbers: &[7, 8, 9],
        fine_dpi: 30000,
        ..AURORA_PRO
    },
    Model {
        id: "ergo-se",
        name: "IO Ergo SE",
        short: "Ergo",
        numbers: &[10],
        sensor: Sensor::S3311,
        fine_dpi: 10000,
        max_dpi: 12000,
        ..AURORA_PRO
    },
    Model {
        id: "nova",
        name: "IO Nova",
        short: "Nova",
        numbers: &[1],
        sensor: Sensor::S3395,
        stages: 6,
        max_dpi: 32000,
        // Боковые в памяти стоят наоборот
        buttons: [
            BUTTONS[0], BUTTONS[1], BUTTONS[2], BUTTONS[4], BUTTONS[3], BUTTONS[5],
        ],
        ..AURORA_PRO
    },
];
/// Имена USB тех, кто на вопрос о модели не отвечает: номер модели и частота.
const SILENT: [(&str, u8, u16); 5] = [
    ("IO Aurora", 2, 1000),
    ("IO Aurora Receiver", 2, 1000),
    ("IO Aurora Pro", 4, 8000),
    ("IO Aurora Pro 8K Receiver", 5, 8000),
    ("NOVA", 1, 1000),
];

impl Model {
    /// Значение в памяти и подпись. Пусто, если сенсор этого не умеет.
    pub fn lod(&self) -> &'static [(u8, &'static str)] {
        match self.sensor {
            Sensor::S3950 => &[(3, "0,7 мм"), (1, "1 мм"), (2, "2 мм")],
            Sensor::S3395 => &[(1, "1 мм"), (2, "2 мм")],
            Sensor::S3311 => &[],
        }
    }

    pub fn has_motion_sync(&self) -> bool {
        self.sensor != Sensor::S3311
    }

    fn valid_dpi(&self, dpi: u32) -> bool {
        let step = if dpi > self.fine_dpi { 100 } else { DPI_MIN };
        (DPI_MIN..=self.max_dpi).contains(&dpi) && dpi.is_multiple_of(step)
    }

    /// Ближайшее значение, которое примет мышь.
    pub fn snap_dpi(&self, value: f32) -> u32 {
        let step = if value > self.fine_dpi as f32 {
            100
        } else {
            DPI_MIN
        };
        ((value / step as f32).round() as u32 * step).clamp(DPI_MIN, self.max_dpi)
    }

    /// Младшие байты X и Y, старшие биты обеих осей с множителем, контрольный байт.
    fn encode_dpi(&self, dpi: u32) -> [u8; 4] {
        // Биты множителя: каждый удваивает значение
        let (raw, double) = match self.sensor {
            Sensor::S3950 => (dpi / 50 - 1, 0),
            Sensor::S3395 if dpi > 26000 => (dpi / 100 - 1, 1),
            Sensor::S3395 => (dpi / 50 - 1, 0),
            Sensor::S3311 if dpi > 10000 => (step_3311(dpi / 100 - 1), 2),
            Sensor::S3311 => (step_3311(dpi / 50 - 1), 0),
        };
        let low = raw as u8;
        let high = (raw >> 8) as u8 & 3;
        let high = high << 2 | high << 6 | double | double << 4;
        let sum = low.wrapping_add(low).wrapping_add(high);
        [low, low, high, 0x55u8.wrapping_sub(sum)]
    }

    /// DPI по оси X: приложение пишет в обе оси одно и то же.
    fn decode_dpi(&self, cell: [u8; 4]) -> Option<u32> {
        if cell.iter().fold(0u8, |s, b| s.wrapping_add(*b)) != 0x55 {
            return None;
        }
        let raw = u32::from(cell[0]) | u32::from(cell[2] >> 2 & 3) << 8;
        let index = match self.sensor {
            Sensor::S3311 => (0..200).find(|&i| step_3311(i) == raw)?,
            _ => raw,
        };
        Some(((index + 1) * 50) << (cell[2] & 1) << (cell[2] >> 1 & 1))
    }
}

/// Сенсор 3311 считает DPI своими шагами, чуть крупнее пятидесяти.
fn step_3311(index: u32) -> u32 {
    // Вместо таблицы производителя: прямая совпадает с ней во всех 200 точках
    ((index + 1) * 213 - 12) / 181
}
/// Группа, подпись и действие. У серии кликов: сколько раз (0: пока нажата) и пауза в мс.
pub const ACTIONS: [(&str, &str, Action); 16] = [
    ("Клики", "Левый клик", LEFT_CLICK),
    ("Клики", "Правый клик", [1, 2, 0]),
    ("Клики", "Клик колесом", [1, 4, 0]),
    ("Клики", "Назад", [1, 8, 0]),
    ("Клики", "Вперёд", [1, 16, 0]),
    ("Клики", "Двойной клик", [4, 2, 50]),
    ("Клики", "Клики, пока нажата", [4, 0, 50]),
    ("Прокрутка", "Прокрутка вверх", [11, 1, 0]),
    ("Прокрутка", "Прокрутка вниз", [11, 2, 0]),
    ("Прокрутка", "Прокрутка влево", [3, 1, 0]),
    ("Прокрутка", "Прокрутка вправо", [3, 2, 0]),
    ("DPI", "DPI по кругу", [2, 1, 0]),
    ("DPI", "DPI выше", [2, 2, 0]),
    ("DPI", "DPI ниже", [2, 3, 0]),
    ("Другое", "Сменить частоту опроса", [7, 0, 0]),
    ("Другое", "Отключена", [0, 0, 0]),
];
pub const DEBOUNCE_MAX: u8 = 20;
pub const DPI_MIN: u32 = 50;
const STAGE_CELLS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub millivolts: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub model: &'static Model,
    pub polling_hz: u16,
    /// Включённые ступени DPI по порядку.
    pub stages: Vec<u32>,
    pub active_stage: u8,
    pub lod: u8,
    pub debounce_ms: u8,
    /// В десятках секунд.
    pub sleep: u8,
    pub sensor_mode: u8,
    pub motion_sync: bool,
    pub ripple: bool,
    pub angle_snap: bool,
    /// Держать сенсор на максимуме после движения, время в десятках секунд.
    pub boost: bool,
    pub boost_time: u8,
    pub buttons: [Action; BUTTON_COUNT],
    /// Шаги кнопок с действием «макрос». `None`, если макроса нет или он непонятен.
    pub macros: [Option<Vec<Event>>; BUTTON_COUNT],
}

#[derive(Debug)]
pub struct Mouse {
    pub battery: Battery,
    /// Больше не даст кабель или приёмник.
    pub max_polling: u16,
    pub settings: Settings,
}

pub fn polling_rates() -> impl Iterator<Item = u16> {
    POLLING.iter().map(|&(_, hz)| hz)
}

pub fn read(api: &HidApi) -> Result<Mouse, String> {
    let (model, max_polling, device) = connect(api)?;
    let battery = parse_battery(&command(&device, CMD_BATTERY, 0, 0, &[])?);
    let settings = Settings::parse(model, &read_memory(&device)?)?;
    Ok(Mouse {
        battery,
        max_polling,
        settings,
    })
}

/// Записывает отличия от текущих настроек и сверяет результат с памятью мыши.
/// До первой записи сохраняет исходную память в `backup`.
pub fn apply(api: &HidApi, wanted: &Settings, backup: &Path) -> Result<(), String> {
    wanted.validate()?;
    let (model, max_polling, device) = connect(api)?;
    if model != wanted.model {
        return Err("Подключена другая мышь, перечитай настройки".into());
    }
    let memory = read_memory(&device)?;
    let current = Settings::parse(model, &memory)?;
    if wanted.polling_hz > max_polling && wanted.polling_hz != current.polling_hz {
        return Err(format!("С этим подключением опрос до {max_polling} Гц"));
    }
    keep_backup(model, backup, &memory)?;
    for (address, data) in changes(&current, wanted) {
        for (i, part) in data.chunks(CHUNK).enumerate() {
            let at = address + (i * CHUNK) as u16;
            command(&device, CMD_WRITE, at, part.len() as u8, part)?;
        }
    }
    let actual = Settings::parse(model, &read_memory(&device)?)?;
    if actual != *wanted {
        return Err("Мышь сохранила не те значения, что были отправлены".into());
    }
    Ok(())
}

pub fn load_backup(model: &'static Model, path: &Path) -> Result<Settings, String> {
    let bytes = fs::read(path).map_err(|e| format!("Не удалось прочитать копию настроек: {e}"))?;
    Settings::parse(model, &bytes)
}

/// Существующую копию не трогает: в ней настройки до первого вмешательства.
fn keep_backup(model: &'static Model, path: &Path, memory: &[u8]) -> Result<(), String> {
    if path.exists() {
        return load_backup(model, path).map(drop);
    }
    save_backup(path, memory)
}

impl Settings {
    /// Обратно к `parse`. Настройки уже проверены.
    pub fn to_bytes(&self) -> Vec<u8> {
        // Отличается от проверенных настроек во всём, поэтому запишется каждое поле
        let unlike = Settings {
            model: self.model,
            polling_hz: if self.polling_hz == 125 { 250 } else { 125 },
            stages: vec![],
            active_stage: 99,
            lod: 99,
            debounce_ms: 99,
            sleep: 99,
            sensor_mode: 99,
            motion_sync: !self.motion_sync,
            ripple: !self.ripple,
            angle_snap: !self.angle_snap,
            boost: !self.boost,
            boost_time: 99,
            buttons: [[99; 3]; BUTTON_COUNT],
            macros: Default::default(),
        };
        let mut bytes = vec![0xFF; IMAGE_LEN];
        for (address, data) in changes(&unlike, self) {
            // Макросы лежат дальше, они дописываются ниже
            if let Some(cell) = bytes[..].get_mut(address as usize..address as usize + data.len()) {
                cell.copy_from_slice(&data);
            }
        }
        for (button, events) in self.buttons.iter().zip(&self.macros) {
            if button[0] == ACTION_MACRO {
                let body = events.as_ref().map(|e| encode_macro(button[1], e));
                let mut slot = body.unwrap_or_default();
                slot.resize(MACRO_LEN, 0);
                bytes.extend(slot);
            }
        }
        bytes
    }

    /// За областью настроек идут макросы кнопок, которым они назначены, по порядку кнопок.
    pub fn parse(model: &'static Model, memory: &[u8]) -> Result<Self, String> {
        let (image, slots) = memory
            .split_first_chunk::<IMAGE_LEN>()
            .ok_or("Копия настроек повреждена")?;
        let value = |address: u16, what: &str| {
            let i = address as usize;
            (image[i].wrapping_add(image[i + 1]) == 0x55)
                .then_some(image[i])
                .ok_or(format!("Не удалось разобрать настройку мыши: {what}"))
        };
        let code = value(ADDR_POLLING, "частота опроса")?;
        let &(_, polling_hz) = POLLING
            .iter()
            .find(|p| p.0 == code)
            .ok_or("Неизвестная частота опроса")?;
        let count = value(ADDR_STAGE_COUNT, "число ступеней DPI")? as usize;
        if !(1..=STAGE_CELLS).contains(&count) {
            return Err(format!("Неожиданное число ступеней DPI: {count}"));
        }
        let stages = (0..count)
            .map(|i| {
                let at = stage_address(i) as usize;
                model
                    .decode_dpi(image[at..at + 4].try_into().unwrap())
                    .ok_or(format!("Не удалось разобрать ступень DPI {}", i + 1))
            })
            .collect::<Result<_, _>>()?;
        let mut buttons = [[0; 3]; BUTTON_COUNT];
        for (i, button) in buttons.iter_mut().enumerate() {
            let cell = &image[button_address(i) as usize..][..4];
            if cell.iter().fold(0u8, |s, b| s.wrapping_add(*b)) != 0x55 {
                let name = model.buttons[i].0;
                return Err(format!("Не удалось разобрать кнопку: {name}"));
            }
            button.copy_from_slice(&cell[..3]);
        }
        let mut slots = slots.as_chunks::<MACRO_LEN>().0.iter();
        let macros = buttons.map(|b| {
            let slot = (b[0] == ACTION_MACRO).then(|| slots.next());
            slot.flatten().and_then(|s| decode_macro(s))
        });
        Ok(Self {
            model,
            polling_hz,
            stages,
            active_stage: value(ADDR_ACTIVE_STAGE, "активная ступень")?,
            // У сенсора без этих настроек в ячейках может быть что угодно
            lod: if model.lod().is_empty() {
                0
            } else {
                value(ADDR_LOD, "LOD")?
            },
            debounce_ms: value(ADDR_DEBOUNCE, "debounce")?,
            sleep: value(ADDR_SLEEP, "сон")?,
            sensor_mode: value(ADDR_SENSOR_MODE, "режим сенсора")?,
            motion_sync: model.has_motion_sync() && value(ADDR_MOTION_SYNC, "Motion Sync")? == 1,
            ripple: value(ADDR_RIPPLE, "сглаживание")? == 1,
            angle_snap: value(ADDR_ANGLE_SNAP, "выравнивание линий")? == 1,
            boost: value(ADDR_BOOST, "высокая производительность")? == 1,
            boost_time: value(ADDR_BOOST_TIME, "время высокой производительности")?,
            buttons,
            macros,
        })
    }

    pub fn set_action(&mut self, button: usize, action: Action) {
        self.buttons[button] = action;
        self.macros[button] = None;
    }

    /// Пустой список убирает макрос и возвращает кнопке заводское действие.
    pub fn set_macro(&mut self, button: usize, events: Vec<Event>) {
        if events.is_empty() {
            return self.set_action(button, self.model.buttons[button].1);
        }
        if self.macros[button].is_none() {
            self.buttons[button] = [ACTION_MACRO, button as u8, REPEATS[0].0];
        }
        self.macros[button] = Some(events);
    }

    /// Правки остаются, кроме того, что меняют кнопками самой мыши: там верить надо ей.
    pub fn keep_edits(&mut self, base: &Self, fresh: &Self) {
        if self.active_stage == base.active_stage {
            let last = self.stages.len().saturating_sub(1) as u8;
            self.active_stage = fresh.active_stage.min(last);
        }
        if self.polling_hz == base.polling_hz {
            self.polling_hz = fresh.polling_hz;
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !polling_rates().any(|hz| hz == self.polling_hz) {
            return Err("Такой частоты опроса нет".into());
        }
        if !(1..=STAGE_CELLS).contains(&self.stages.len()) {
            return Err("Недопустимое число ступеней DPI".into());
        }
        if let Some(i) = self
            .stages
            .iter()
            .position(|&dpi| !self.model.valid_dpi(dpi))
        {
            let Model {
                fine_dpi, max_dpi, ..
            } = self.model;
            let coarse = if max_dpi > fine_dpi {
                format!(" или до {max_dpi} с шагом 100")
            } else {
                String::new()
            };
            let stage = i + 1;
            return Err(format!(
                "Ступень {stage}: DPI от {DPI_MIN} до {fine_dpi} с шагом 50{coarse}"
            ));
        }
        if self.active_stage as usize >= self.stages.len() {
            return Err("Активная ступень DPI выключена".into());
        }
        let lod = self.model.lod();
        if !lod.is_empty() && !lod.iter().any(|l| l.0 == self.lod) {
            return Err("Недопустимый LOD".into());
        }
        if self.debounce_ms > DEBOUNCE_MAX {
            return Err(format!("Debounce должен быть от 0 до {DEBOUNCE_MAX} мс"));
        }
        if !SLEEP.iter().any(|s| s.0 == self.sleep) {
            return Err("Недопустимое время сна".into());
        }
        if !SENSOR_MODES.iter().any(|m| m.0 == self.sensor_mode) {
            return Err("Недопустимый режим сенсора".into());
        }
        if !SLEEP.iter().any(|s| s.0 == self.boost_time) {
            return Err("Недопустимое время высокой производительности".into());
        }
        if !self.buttons.contains(&LEFT_CLICK) {
            return Err("Оставь левый клик хотя бы на одной кнопке".into());
        }
        for (i, events) in self.macros.iter().enumerate() {
            let Some(events) = events else { continue };
            if !(1..=MACRO_EVENTS).contains(&events.len()) {
                return Err(format!("В макросе может быть до {MACRO_EVENTS} шагов"));
            }
            let slot = &self.buttons[i][..2];
            if self.buttons.iter().filter(|b| b[..2] == *slot).count() > 1 {
                let name = self.model.buttons[i].0;
                return Err(format!("Макрос «{name}» занят и другой кнопкой"));
            }
        }
        Ok(())
    }
}

/// Адреса и байты, которые надо записать. `wanted` уже проверены.
fn changes(current: &Settings, wanted: &Settings) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    for (i, &dpi) in wanted.stages.iter().enumerate() {
        if current.stages.get(i) != Some(&dpi) {
            out.push((stage_address(i), wanted.model.encode_dpi(dpi).to_vec()));
        }
    }
    // Раньше кнопок: кнопка не должна ссылаться на пустое место
    for (i, events) in wanted.macros.iter().enumerate() {
        if let Some(steps) = events.as_ref().filter(|_| current.macros[i] != *events) {
            let slot = wanted.buttons[i][1];
            out.push((macro_address(slot), encode_macro(slot, steps)));
        }
    }
    let mut buttons: Vec<usize> = (0..BUTTON_COUNT)
        .filter(|&i| current.buttons[i] != wanted.buttons[i])
        .collect();
    // Новый левый клик пишется первым: обрыв связи не оставит мышь без него
    buttons.sort_by_key(|&i| wanted.buttons[i] != LEFT_CLICK);
    for i in buttons {
        let [kind, a, b] = wanted.buttons[i];
        let sum = kind.wrapping_add(a).wrapping_add(b);
        out.push((
            button_address(i),
            vec![kind, a, b, 0x55u8.wrapping_sub(sum)],
        ));
    }
    let polling = |s: &Settings| POLLING.iter().find(|p| p.1 == s.polling_hz).unwrap().0;
    for (address, old, new) in [
        (
            ADDR_STAGE_COUNT,
            current.stages.len() as u8,
            wanted.stages.len() as u8,
        ),
        (ADDR_ACTIVE_STAGE, current.active_stage, wanted.active_stage),
        (ADDR_LOD, current.lod, wanted.lod),
        (ADDR_DEBOUNCE, current.debounce_ms, wanted.debounce_ms),
        (ADDR_SLEEP, current.sleep, wanted.sleep),
        (ADDR_SENSOR_MODE, current.sensor_mode, wanted.sensor_mode),
        (
            ADDR_MOTION_SYNC,
            current.motion_sync.into(),
            wanted.motion_sync.into(),
        ),
        (ADDR_RIPPLE, current.ripple.into(), wanted.ripple.into()),
        (
            ADDR_ANGLE_SNAP,
            current.angle_snap.into(),
            wanted.angle_snap.into(),
        ),
        (ADDR_BOOST_TIME, current.boost_time, wanted.boost_time),
        (ADDR_BOOST, current.boost.into(), wanted.boost.into()),
        (ADDR_POLLING, polling(current), polling(wanted)),
    ] {
        let absent = match address {
            ADDR_LOD => wanted.model.lod().is_empty(),
            ADDR_MOTION_SYNC => !wanted.model.has_motion_sync(),
            _ => false,
        };
        if old != new && !absent {
            out.push((address, vec![new, 0x55u8.wrapping_sub(new)]));
        }
    }
    out
}

pub fn action_name(action: Action) -> &'static str {
    match (ACTIONS.iter().find(|a| a.2 == action), action[0]) {
        (Some(a), _) => a.1,
        (None, 4) => "Серия кликов",
        (None, 5) => "Сочетание клавиш",
        (None, 6) => "Макрос",
        _ => "Особое действие",
    }
}

fn macro_address(slot: u8) -> u16 {
    ADDR_MACROS + u16::from(slot) * MACRO_LEN as u16
}

/// Модификаторы мышь хранит битами, меню отдельным видом.
fn encode_macro(slot: u8, events: &[Event]) -> Vec<u8> {
    let name = format!("Macro {}", slot + 1);
    let mut out = vec![0xFF; MACRO_COUNT_AT];
    out[0] = name.len() as u8;
    out[1..=name.len()].copy_from_slice(name.as_bytes());
    out.push(events.len() as u8);
    for (i, event) in events.iter().enumerate() {
        let (kind, value) = match event.input {
            Input::Key(usage @ 0xE0..=0xE7) => (0, 1 << (usage - 0xE0)),
            Input::Key(0x65) => (7, 1),
            Input::Key(usage) => (1, usage),
            Input::Click(button) => (4, button),
        };
        // Мышь ждёт после события, а не перед ним. Пауза первого шага уходит в конец круга
        let [high, low] = events[(i + 1) % events.len()].pause.to_be_bytes();
        let press = if event.press { 0x80 } else { 0x40 };
        out.extend([press | kind, value, 0, high, low]);
    }
    let sum = out[MACRO_COUNT_AT..]
        .iter()
        .fold(0u8, |s, b| s.wrapping_add(*b));
    out.push(0x55u8.wrapping_sub(sum));
    out
}

/// Длина записи вместе с суммой.
fn macro_len(slot: &[u8]) -> Option<usize> {
    let count = usize::from(*slot.get(MACRO_COUNT_AT)?);
    (1..=MACRO_EVENTS)
        .contains(&count)
        .then_some(MACRO_COUNT_AT + 1 + count * 5 + 1)
}

fn decode_macro(slot: &[u8]) -> Option<Vec<Event>> {
    let body = slot.get(MACRO_COUNT_AT..macro_len(slot)?)?;
    if body.iter().fold(0u8, |s, b| s.wrapping_add(*b)) != 0x55 {
        return None;
    }
    let mut events = body[1..body.len() - 1]
        .as_chunks::<5>()
        .0
        .iter()
        .map(|e| {
            let input = match (e[0] & 15, e[1], e[2]) {
                (0, bits, 0) if bits.is_power_of_two() => {
                    Input::Key(0xE0 + bits.trailing_zeros() as u8)
                }
                (1, usage, 0) => Input::Key(usage),
                (4, button, 0) => Input::Click(button),
                (7, 1, 0) => Input::Key(0x65),
                _ => return None,
            };
            Some(Event {
                input,
                press: e[0] >> 6 == 2,
                pause: u16::from_be_bytes([e[3], e[4]]),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut pauses: Vec<u16> = events.iter().map(|e| e.pause).collect();
    pauses.rotate_right(1);
    for (event, pause) in events.iter_mut().zip(pauses) {
        event.pause = pause;
    }
    Some(events)
}

fn button_address(button: usize) -> u16 {
    ADDR_BUTTONS + button as u16 * 4
}

fn stage_address(stage: usize) -> u16 {
    ADDR_DPI + stage as u16 * 4
}

/// Модель, наибольшая частота опроса и само устройство.
fn connect(api: &HidApi) -> Result<(&'static Model, u16, HidDevice), String> {
    let find = |pids: &[u16]| {
        // С теми же номерами USB выходят мыши Red Square
        let ours = |d: &DeviceInfo| !usb_name(d).starts_with("Red Square");
        pids.iter().find_map(|&pid| {
            open(api, |d| {
                (d.vendor_id(), d.product_id(), d.usage_page()) == (VID, pid, USAGE_PAGE) && ours(d)
            })
        })
    };
    let wired = find(&WIRED_PIDS);
    let by_cable = wired.is_some();
    let (name, device) = wired.or_else(|| find(&RECEIVER_PIDS)).ok_or_else(|| {
        // Этих мышей не поддерживает и сайт производителя
        let airox = api.device_list().any(|d| {
            let id = (d.vendor_id(), d.product_id());
            AIROX.contains(&id)
        });
        if airox {
            "IO Airox пока не настраивается: её протокола нет и на сайте IO"
        } else {
            ABSENT
        }
    })??;
    if !by_cable && command(&device, CMD_ONLINE, 0, 0, &[])?[5] != 1 {
        return Err("Приёмник есть, но мышь спит или выключена".into());
    }
    let (model, max_polling) = identify(&device, &name)?;
    Ok((model, max_polling, device))
}

fn identify(device: &HidDevice, name: &str) -> Result<(&'static Model, u16), String> {
    // Часть прошивок отвечает, только если прислать им какие-нибудь четыре числа
    let identity = [&[0x3A, 0x91, 0x5C, 0x27, 0, 0, 0, 0][..], &[]]
        .into_iter()
        .filter_map(|data| command(device, CMD_IDENTITY, 0, data.len() as u8, data).ok())
        .find(|r| r[9..11] != [0, 0]);
    model_of(identity.as_ref(), name)
        .ok_or_else(|| format!("«{name}» приложению незнакома, поэтому настройки не трогаю"))
}

fn model_of(identity: Option<&[u8; 16]>, name: &str) -> Option<(&'static Model, u16)> {
    let (vendor, number, max_polling) = match identity {
        Some(r) => {
            let link = LINKS.iter().find(|l| l.0 == r[11]);
            (r[9], r[10], link.map_or(SLOW_LINK, |l| l.1))
        }
        None => {
            let silent = SILENT.iter().find(|s| s.0 == name)?;
            (VENDOR, silent.1, silent.2)
        }
    };
    let model = MODELS.iter().find(|m| m.numbers.contains(&number))?;
    (vendor == VENDOR).then_some((model, max_polling))
}

/// Область настроек и макросы кнопок, которым они назначены.
fn read_memory(device: &HidDevice) -> Result<Vec<u8>, String> {
    let mut memory = read_bytes(device, 0, IMAGE_LEN)?;
    for i in 0..BUTTON_COUNT {
        let cell = button_address(i) as usize;
        let (kind, slot) = (memory[cell], memory[cell + 1]);
        if kind != ACTION_MACRO {
            continue;
        }
        let mut bytes = Vec::new();
        if slot < MACRO_SLOTS {
            let at = macro_address(slot);
            bytes = read_bytes(device, at, MACRO_COUNT_AT + 1)?;
            if let Some(len) = macro_len(&bytes) {
                let rest = read_bytes(device, at + bytes.len() as u16, len - bytes.len())?;
                bytes.extend(rest);
            }
        }
        bytes.resize(MACRO_LEN, 0);
        memory.extend(bytes);
    }
    Ok(memory)
}

fn read_bytes(device: &HidDevice, address: u16, len: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; len];
    for (i, part) in bytes.chunks_mut(CHUNK).enumerate() {
        let at = address + (i * CHUNK) as u16;
        let reply = command(device, CMD_READ, at, part.len() as u8, &[])?;
        part.copy_from_slice(&reply[5..5 + part.len()]);
    }
    Ok(bytes)
}

fn command(
    device: &HidDevice,
    command: u8,
    address: u16,
    len: u8,
    data: &[u8],
) -> Result<[u8; 16], String> {
    ask(
        device,
        &request(command, address, len, data),
        TIMEOUT,
        |r| reply(r, command, address),
    )
}

/// Байт, с которым сумма пакета вместе с номером отчёта равна 0x55.
fn checksum(body: &[u8]) -> u8 {
    body.iter()
        .fold(0x55 - REPORT_ID, |sum, b| sum.wrapping_sub(*b))
}

/// Номер отчёта, команда, статус, адрес (2), длина, данные (10), сумма.
fn request(command: u8, address: u16, len: u8, data: &[u8]) -> [u8; 17] {
    let mut report = [0; 17];
    let [high, low] = address.to_be_bytes();
    report[..6].copy_from_slice(&[REPORT_ID, command, 0, high, low, len]);
    report[6..6 + data.len()].copy_from_slice(data);
    report[16] = checksum(&report[1..16]);
    report
}

/// Тело ответа без номера отчёта, если это ответ на нашу команду.
fn reply(report: &[u8], command: u8, address: u16) -> Option<[u8; 16]> {
    let (&id, body) = report.split_first()?;
    let body: [u8; 16] = body.try_into().ok()?;
    let valid = id == REPORT_ID
        && body[..2] == [command, 0]
        && body[2..4] == address.to_be_bytes()
        && body[15] == checksum(&body[..15]);
    valid.then_some(body)
}

fn parse_battery(body: &[u8; 16]) -> Battery {
    Battery {
        percent: body[5].min(100),
        charging: body[6] == 1,
        millivolts: u16::from_be_bytes([body[7], body[8]]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ответ живой Aurora Pro 8K.
    const BATTERY: [u8; 17] = [
        8, 4, 0, 0, 0, 2, 0x64, 0, 0x10, 0x10, 0, 0, 0, 0, 0, 0, 0xC3,
    ];

    const AURORA: &Model = &MODELS[0];

    fn sample() -> Settings {
        Settings {
            model: AURORA,
            sensor_mode: 0,
            motion_sync: true,
            ripple: false,
            angle_snap: false,
            boost: false,
            boost_time: 6,
            buttons: BUTTONS.map(|b| b.1),
            macros: Default::default(),
            polling_hz: 1000,
            stages: vec![400, 800, 1600],
            active_stage: 1,
            lod: 1,
            debounce_ms: 8,
            sleep: 6,
        }
    }

    fn write(image: &mut [u8], changes: Vec<(u16, Vec<u8>)>) {
        for (address, data) in changes {
            image[address as usize..][..data.len()].copy_from_slice(&data);
        }
    }

    fn image(settings: &Settings) -> [u8; IMAGE_LEN] {
        *settings.to_bytes().first_chunk().unwrap()
    }

    #[test]
    fn battery() {
        let body = reply(&BATTERY, CMD_BATTERY, 0).unwrap();
        assert_eq!(
            parse_battery(&body),
            Battery {
                percent: 100,
                charging: false,
                millivolts: 4112
            }
        );
    }

    #[test]
    fn rejects_bad_replies() {
        let mut corrupt = BATTERY;
        corrupt[6] = 50;
        assert_eq!(reply(&corrupt, CMD_BATTERY, 0), None);
        assert_eq!(reply(&BATTERY, CMD_ONLINE, 0), None);
        assert_eq!(reply(&BATTERY, CMD_BATTERY, 10), None);
        assert_eq!(reply(&BATTERY[..9], CMD_BATTERY, 0), None);
        assert_eq!(reply(&[], CMD_BATTERY, 0), None);
    }

    #[test]
    fn every_valid_dpi_survives_encoding() {
        let counts = MODELS.each_ref().map(|model| {
            let valid: Vec<u32> = (0..=40000).filter(|&dpi| model.valid_dpi(dpi)).collect();
            for &dpi in &valid {
                assert_eq!(model.decode_dpi(model.encode_dpi(dpi)), Some(dpi));
                assert_eq!(model.snap_dpi(dpi as f32), dpi);
            }
            (valid[0], valid[valid.len() - 1], valid.len())
        });
        let expected = [
            (50, 30000, 560),
            (50, 26000, 520),
            (50, 30000, 600),
            (50, 12000, 220),
            (50, 32000, 580),
        ];
        assert_eq!(counts, expected);
        assert_eq!(AURORA.encode_dpi(800), [15, 15, 0, 0x37]);
        assert_eq!(AURORA.decode_dpi([15, 15, 0, 0]), None);
        // Как считает веб-версия: у 3395 свой множитель, у 3311 ещё и своя таблица.
        let [.., se, nova] = &MODELS;
        assert_eq!(nova.encode_dpi(32000)[..3], [63, 63, 0x55]);
        assert_eq!(se.encode_dpi(350)[0], 8);
        assert_eq!(se.encode_dpi(10000)[..3], [235, 235, 0]);
        assert_eq!(se.encode_dpi(12000)[..3], [141, 141, 0x22]);
        assert_eq!(se.decode_dpi([7, 7, 0, 0x47]), None, "такого шага нет");
    }

    #[test]
    fn slider_gives_only_valid_dpi() {
        for model in &MODELS {
            for value in 0..33000 {
                assert!(model.valid_dpi(model.snap_dpi(value as f32)), "{value}");
            }
        }
        assert_eq!(AURORA.snap_dpi(1612.), 1600);
        // Так хранится непонятный ввод
        assert!(!AURORA.valid_dpi(0));
    }

    #[test]
    fn model_comes_from_the_reply_or_the_name() {
        let reply = |vendor, number, link| {
            let mut body = [0; 16];
            body[9..12].copy_from_slice(&[vendor, number, link]);
            body
        };
        let id = |r: Option<[u8; 16]>, name| model_of(r.as_ref(), name).map(|m| (m.0.id, m.1));
        assert_eq!(id(Some(reply(26, 5, 5)), ""), Some(("aurora", 8000)));
        assert_eq!(id(Some(reply(26, 8, 1)), ""), Some(("ergo-pro", 4000)));
        assert_eq!(id(Some(reply(26, 1, 0)), ""), Some(("nova", 1000)));
        assert_eq!(id(Some(reply(26, 6, 3)), "IO Aurora"), None, "чужой номер");
        assert_eq!(id(Some(reply(25, 5, 3)), "IO Aurora"), None, "чужая марка");
        assert_eq!(id(None, "IO Aurora"), Some(("aurora-3395", 1000)));
        assert_eq!(id(None, "Unknown"), None);
        let mut numbers: Vec<u8> = MODELS.iter().flat_map(|m| m.numbers).copied().collect();
        numbers.sort();
        assert_eq!(numbers, [1, 2, 4, 5, 7, 8, 9, 10]);
    }

    #[test]
    fn other_models_round_trip_without_settings_they_lack() {
        for model in &MODELS {
            let settings = Settings {
                model,
                stages: vec![model.max_dpi; model.stages],
                lod: model.lod().last().map_or(0, |l| l.0),
                motion_sync: model.has_motion_sync(),
                buttons: model.buttons.map(|b| b.1),
                ..sample()
            };
            assert_eq!(settings.validate(), Ok(()), "{}", model.id);
            let bytes = settings.to_bytes();
            assert_eq!(Settings::parse(model, &bytes).unwrap(), settings);
            let untouched = bytes[ADDR_LOD as usize..][..2] == [0xFF; 2];
            assert_eq!(untouched, model.id == "ergo-se");
        }
    }

    #[test]
    fn writes_only_differences_and_reads_them_back() {
        let old = sample();
        let mut memory = image(&old);
        assert_eq!(Settings::parse(AURORA, &memory).unwrap(), old);
        assert!(changes(&old, &old).is_empty());

        let new = Settings {
            stages: vec![400, 26100],
            debounce_ms: 4,
            ..old.clone()
        };
        let diff = changes(&old, &new);
        let addresses: Vec<u16> = diff.iter().map(|c| c.0).collect();
        assert_eq!(
            addresses,
            [stage_address(1), ADDR_STAGE_COUNT, ADDR_DEBOUNCE]
        );
        write(&mut memory, diff);
        assert_eq!(Settings::parse(AURORA, &memory).unwrap(), new);

        memory[ADDR_LOD as usize] ^= 1;
        assert!(Settings::parse(AURORA, &memory).is_err());
    }

    #[test]
    fn buttons_and_sensor_round_trip() {
        let old = sample();
        let mut memory = image(&old);
        // Так ячейки левой кнопки и кнопки DPI хранит живая мышь.
        assert_eq!(memory[96..100], [1, 1, 0, 0x53]);
        assert_eq!(memory[116..120], [2, 1, 0, 0x52]);

        let mut new = Settings {
            sensor_mode: 1,
            motion_sync: false,
            ripple: true,
            angle_snap: true,
            boost: true,
            boost_time: 12,
            ..old.clone()
        };
        new.buttons.swap(0, 1);
        new.buttons[5] = [4, 0, 50];
        assert_eq!(new.validate(), Ok(()));
        let diff = changes(&old, &new);
        assert_eq!(diff[0].0, button_address(1), "сначала новый левый клик");
        assert_eq!(diff.len(), 9);
        write(&mut memory, diff);
        assert_eq!(Settings::parse(AURORA, &memory).unwrap(), new);
        assert_eq!(action_name(new.buttons[5]), "Клики, пока нажата");
        assert_eq!(action_name([6, 0, 1]), "Макрос");

        new.buttons[1] = [0; 3];
        assert!(new.validate().is_err(), "без левого клика нельзя");
    }

    #[test]
    fn macros_round_trip() {
        let mut new = sample();
        let mut events = Vec::new();
        for input in [
            Input::Key(0xE4),
            Input::Key(0x65),
            Input::Key(4),
            Input::Click(2),
        ] {
            crate::macros::tap(&mut events, input);
        }
        events[0].pause = 7;
        events[1].pause = 300;
        new.set_macro(5, events);
        new.buttons[5][2] = 254;
        assert_eq!(new.validate(), Ok(()));

        let diff = changes(&sample(), &new);
        let addresses: Vec<u16> = diff.iter().map(|c| c.0).collect();
        assert_eq!(addresses, [768 + 5 * 384, button_address(5)]);
        let mut slot = diff[0].1.clone();
        // Восемь событий, первое: правый Ctrl нажат, потом пауза 300 мс.
        assert_eq!(slot[31..37], [8, 0x80, 0x10, 0, 1, 0x2C]);
        slot.resize(MACRO_LEN, 0);
        let mut memory = image(&sample()).to_vec();
        write(&mut memory, diff[1..].to_vec());
        assert_eq!(Settings::parse(AURORA, &memory).unwrap().macros[5], None);
        memory.extend(&slot);
        assert_eq!(Settings::parse(AURORA, &memory).unwrap(), new);

        new.polling_hz = 125;
        // Непонятный макрос соседней кнопки не сдвигает остальные.
        new.buttons[4] = [ACTION_MACRO, 4, 1];
        assert_eq!(Settings::parse(AURORA, &new.to_bytes()).unwrap(), new);
        new.buttons[4] = sample().buttons[4];
        new.polling_hz = sample().polling_hz;

        slot[40] ^= 1;
        assert_eq!(decode_macro(&slot), None, "сумма не сошлась");
        let mut other = new.clone();
        other.buttons[4] = new.buttons[5];
        assert!(other.validate().is_err(), "одно место на две кнопки");
        let step = new.macros[5].as_ref().unwrap()[0];
        other = new.clone();
        other.set_macro(5, vec![step; MACRO_EVENTS + 1]);
        assert!(other.validate().is_err(), "слишком длинный");
        new.set_macro(5, Vec::new());
        assert_eq!(new, sample());
    }

    #[test]
    fn validation() {
        assert!(sample().validate().is_ok());
        for bad in [
            Settings {
                polling_hz: 3000,
                ..sample()
            },
            Settings {
                stages: vec![],
                ..sample()
            },
            Settings {
                stages: vec![400, 810],
                ..sample()
            },
            Settings {
                stages: vec![400, 26050],
                ..sample()
            },
            Settings {
                active_stage: 3,
                ..sample()
            },
            Settings { lod: 0, ..sample() },
            Settings {
                debounce_ms: 21,
                ..sample()
            },
            Settings {
                sleep: 2,
                ..sample()
            },
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn backup_keeps_the_first_image() {
        let dir = std::env::temp_dir().join(format!("galileo-test-{}", std::process::id()));
        let path = dir.join("mouse.bin");
        let first = sample();
        keep_backup(AURORA, &path, &image(&first)).unwrap();
        keep_backup(
            AURORA,
            &path,
            &image(&Settings {
                debounce_ms: 2,
                ..first.clone()
            }),
        )
        .unwrap();
        assert_eq!(load_backup(AURORA, &path).unwrap(), first);
        fs::write(&path, [1, 2, 3]).unwrap();
        assert!(keep_backup(AURORA, &path, &image(&first)).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edits_survive_the_dpi_button() {
        let base = sample();
        let mut draft = base.clone();
        draft.stages[0] = 450;
        let mut fresh = base.clone();
        fresh.active_stage = u8::from(base.active_stage == 0);
        let expected = Settings {
            stages: draft.stages.clone(),
            ..fresh.clone()
        };
        draft.keep_edits(&base, &fresh);
        assert_eq!(draft, expected);
    }

    #[test]
    #[ignore = "нужна подключённая мышь, только чтение"]
    fn real_mouse_read() {
        let api = HidApi::new().unwrap();
        let (model, max_polling, device) = connect(&api).unwrap();
        println!("{} до {max_polling} Гц", model.name);
        let image = read_memory(&device).unwrap();
        for (i, row) in image.chunks(16).enumerate() {
            println!("{:3}: {row:02x?}", i * 16);
        }
        println!("{:?}", read(&api).unwrap());
    }

    #[test]
    #[ignore = "пишет в подключённую мышь и возвращает всё обратно"]
    fn real_mouse_write_and_restore() {
        let api = HidApi::new().unwrap();
        let dump = || read_memory(&connect(&api).unwrap().2).unwrap();
        let before = dump();
        let model = connect(&api).unwrap().0;
        let original = Settings::parse(model, &before).unwrap();
        let backup = std::env::temp_dir().join(format!("galileo-live-{}.bin", std::process::id()));
        let last = original.stages.len() - 1;
        let mut changed = original.clone();
        changed.stages[last] = if changed.stages[last] == 26100 {
            3200
        } else {
            26100
        };
        changed.lod = if changed.lod == 1 { 2 } else { 1 };
        changed.debounce_ms = if changed.debounce_ms == 4 { 5 } else { 4 };
        changed.sleep = if changed.sleep == 12 { 6 } else { 12 };
        changed.sensor_mode ^= 1;
        changed.motion_sync ^= true;
        changed.ripple ^= true;
        changed.angle_snap ^= true;
        changed.boost ^= true;
        changed.boost_time = if changed.boost_time == 12 { 6 } else { 12 };
        // Кнопка DPI снизу: её случайно не нажмут
        let mut events = Vec::new();
        while events.len() < MACRO_EVENTS {
            let input = [Input::Key(0xE1), Input::Key(4), Input::Click(2)][events.len() / 2 % 3];
            crate::macros::tap(&mut events, input);
        }
        changed.set_macro(5, events);
        changed.polling_hz = if changed.polling_hz == 500 { 1000 } else { 500 };

        let written = apply(&api, &changed, &backup);
        let during = Settings::parse(model, &dump());
        let restored = apply(&api, &load_backup(model, &backup).unwrap(), &backup);
        let after = dump();
        println!("было: {original:?}\nстало: {during:?}");
        written.unwrap();
        restored.unwrap();
        assert_eq!(during.unwrap(), changed);
        assert_eq!(after, before, "память мыши отличается от исходной");
        fs::remove_file(backup).unwrap();
    }
}
