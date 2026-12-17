//! Общее для мыши и клавиатуры: поиск, обмен по HID и копии настроек.

use crate::keyboard::{self, Keyboard};
use crate::mouse::{self, Mouse};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::time::{Duration, Instant};
use std::{
    ffi::CString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub struct Status {
    pub mouse: Result<Mouse, String>,
    pub keyboard: Result<Keyboard, String>,
}

/// Ошибка, после которой перечитывать нет смысла: ждём нового подключения.
pub const ABSENT: &str = "Не подключена";

/// Обмены идут по одному: ответы двух разговоров с одним устройством перепутались бы.
pub static EXCHANGE: Mutex<()> = Mutex::new(());

/// Под этими номерами USB выходят устройства IO, включая те, что не настраиваются.
const VENDORS: [u16; 6] = [
    mouse::VID,
    mouse::AIROX[0].0,
    mouse::AIROX[1].0,
    keyboard::SONIX,
    keyboard::APPLE,
    keyboard::CUSTOM_68.0,
];

/// Что из возможных устройств IO сейчас воткнуто в USB. Сами устройства не тревожит.
pub fn plugged() -> Vec<CString> {
    let Ok(api) = HidApi::new() else {
        return Vec::new();
    };
    let mut paths: Vec<_> = api
        .device_list()
        .filter(|d| VENDORS.contains(&d.vendor_id()))
        .map(|d| d.path().to_owned())
        .collect();
    paths.sort();
    paths
}

fn with_api<T>(read: impl Fn(&HidApi) -> Result<T, String>) -> Result<T, String> {
    read(&HidApi::new().map_err(|e| format!("HID недоступен: {e}"))?)
}

/// Блокирует поток до нескольких секунд, если устройство молчит.
pub fn read_mouse() -> Result<Mouse, String> {
    with_api(mouse::read)
}

/// Блокирует поток до нескольких секунд, если устройство молчит.
pub fn read_keyboard() -> Result<Keyboard, String> {
    with_api(|api| keyboard::read(api, backup_path))
}

pub fn apply_mouse(settings: &mouse::Settings, backup: &Path) -> Result<(), String> {
    let api = HidApi::new().map_err(|e| format!("HID недоступен: {e}"))?;
    mouse::apply(&api, settings, backup)
}

pub type Opened = Result<(String, HidDevice), String>;

pub fn usb_name(info: &DeviceInfo) -> &str {
    info.product_string().unwrap_or("Устройство без имени")
}

/// Первое подходящее устройство. `None`, если такого нет.
/// shortcut: из двух мышей или двух клавиатур видна одна, пока не попросят выбор
pub fn open(api: &HidApi, wanted: impl Fn(&DeviceInfo) -> bool) -> Option<Opened> {
    let info = api.device_list().find(|d| wanted(d))?;
    let name = usb_name(info).to_owned();
    Some(
        info.open_device(api)
            .map(|device| (name, device))
            .map_err(|e| format!("Не удалось открыть: {e}")),
    )
}

/// Шлёт запрос до трёх раз и ждёт подходящий ответ, пропуская чужие отчёты.
pub fn ask<const N: usize>(
    device: &HidDevice,
    request: &[u8],
    timeout: Duration,
    parse: impl Fn(&[u8]) -> Option<[u8; N]>,
) -> Result<[u8; N], String> {
    for _ in 0..3 {
        device
            .write(request)
            .map_err(|e| format!("Ошибка записи: {e}"))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let mut buf = [0; 65];
            let n = device
                .read_timeout(&mut buf, left.as_millis() as i32)
                .map_err(|e| format!("Ошибка чтения: {e}"))?;
            if let Some(reply) = parse(&buf[..n]) {
                return Ok(reply);
            }
        }
    }
    Err("Устройство не отвечает".into())
}

/// Папка приложения для копий настроек и картинки фона.
pub fn data_dir() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
        }
    };
    Some(dir.join("galileo"))
}

/// Настройки устройства до первой записи из этого приложения, отдельно для каждой модели.
pub fn backup_path(model: &str) -> Option<PathBuf> {
    let file = match model {
        // Под этими именами копии лежат с первых версий
        "aurora" => "mouse-original.bin".into(),
        "type68" => "keyboard-original.bin".into(),
        _ => format!("{model}-original.bin"),
    };
    Some(data_dir()?.join(file))
}

fn profile_header(device: &str, bytes: &[u8]) -> Vec<u8> {
    // FNV-1a: у памяти клавиатуры своей контрольной суммы нет
    let sum = bytes.iter().fold(0x811c9dc5, |h: u32, b| {
        (h ^ u32::from(*b)).wrapping_mul(0x01000193)
    });
    // Прежнее имя программы: с ним открываются уже сохранённые профили
    format!("IO Desk 1 {device} {sum:08x}\n").into_bytes()
}

pub fn save_profile(path: &Path, device: &str, bytes: &[u8]) -> Result<(), String> {
    save_backup(path, &[&profile_header(device, bytes), bytes].concat())
}

pub fn load_profile(path: &Path, device: &str) -> Result<Vec<u8>, String> {
    let file = fs::read(path).map_err(|e| format!("Не удалось прочитать профиль: {e}"))?;
    let end = file.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    let (header, bytes) = file.split_at(end);
    if header != profile_header(device, bytes) {
        return Err("Это профиль другого устройства или файл повреждён".into());
    }
    Ok(bytes.to_vec())
}

/// Пишет через временный файл, чтобы сбой не оставил обрезанную копию.
pub fn save_backup(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let save = || {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = path.with_added_extension("tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)
    };
    save().map_err(|e: std::io::Error| format!("Не удалось сохранить копию настроек: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_fits_only_its_own_device() {
        let path = std::env::temp_dir().join(format!("galileo-{}.galileo", std::process::id()));
        // Перевод строки и нули внутри данных не мешают заголовку.
        let bytes = [10, 0, 255, 10];
        save_profile(&path, "aurora", &bytes).unwrap();
        assert_eq!(load_profile(&path, "aurora").unwrap(), bytes);
        assert!(load_profile(&path, "type68").is_err());
        let mut file = fs::read(&path).unwrap();
        *file.last_mut().unwrap() ^= 1;
        for broken in [&file[..], b"", b"\n", b"text"] {
            fs::write(&path, broken).unwrap();
            assert!(load_profile(&path, "aurora").is_err());
        }
        fs::remove_file(path).unwrap();
    }
}
