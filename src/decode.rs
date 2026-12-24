//! Декодирование аудиофайлов через miniaudio (вендоренный C, FFI).
//!
//! Поддерживаемые форматы: WAV, FLAC, MP3, OGG Vorbis — их обеспечивает
//! miniaudio (stb_vorbis / dr_flac / dr_mp3 / встроенный WAV). Формат файла
//! определяется и по сигнатуре (для отображения), и по самому декодеру.

use std::ffi::{c_char, c_void, CStr, CString};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

extern "C" {
    fn na_dec_open(
        path: *const c_char,
        out: *mut *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> i32;
    fn na_dec_channels(d: *mut c_void) -> u32;
    fn na_dec_samplerate(d: *mut c_void) -> u32;
    fn na_dec_length(d: *mut c_void, out: *mut u64) -> i32;
    fn na_dec_read(d: *mut c_void, out: *mut f32, frames: u64, read: *mut u64) -> i32;
    fn na_dec_seek(d: *mut c_void, frame: u64) -> i32;
    fn na_dec_close(d: *mut c_void);
}

/// Ошибки импорта/декодирования. Все сообщения — на русском (язык интерфейса).
#[derive(Debug)]
pub enum MediaError {
    /// Файл не существует (или путь ведёт в никуда).
    NotFound(PathBuf),
    /// Нет прав на чтение.
    AccessDenied(PathBuf),
    /// Файл существует, но не читается как аудио (повреждён, обрезан, не тот формат).
    Corrupt { path: PathBuf, detail: String },
    /// Формат не поддерживается декодером.
    Unsupported { path: PathBuf, detail: String },
    /// Ошибка ввода-вывода при чтении.
    Io { path: PathBuf, detail: String },
    /// Операция отменена пользователем.
    Cancelled,
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::NotFound(p) => write!(f, "Файл не найден: {}", p.display()),
            MediaError::AccessDenied(p) => write!(f, "Нет доступа к файлу: {}", p.display()),
            MediaError::Corrupt { path, detail } => write!(
                f,
                "Файл не удаётся прочитать как аудио (повреждён или это не аудиофайл): {} [{detail}]",
                path.display()
            ),
            MediaError::Unsupported { path, detail } => write!(
                f,
                "Формат файла не поддерживается: {} [{detail}]",
                path.display()
            ),
            MediaError::Io { path, detail } => {
                write!(f, "Ошибка чтения файла {}: {detail}", path.display())
            }
            MediaError::Cancelled => write!(f, "Операция отменена"),
        }
    }
}

impl std::error::Error for MediaError {}

impl MediaError {
    /// Полное пользовательское сообщение (та же строка, что Display).
    pub fn user_message(&self) -> String {
        self.to_string()
    }
}

/// Коды ma_result, которые мы классифицируем явно.
const MA_ACCESS_DENIED: i32 = -6;
const MA_DOES_NOT_EXIST: i32 = -7;
const MA_INVALID_FILE: i32 = -10;
const MA_NO_DATA_AVAILABLE: i32 = -32;
const MA_INVALID_DATA: i32 = -33;

fn classify_open_error(path: &Path, code: i32, detail: &str) -> MediaError {
    match code {
        MA_DOES_NOT_EXIST => MediaError::NotFound(path.to_path_buf()),
        MA_ACCESS_DENIED => MediaError::AccessDenied(path.to_path_buf()),
        MA_INVALID_FILE | MA_INVALID_DATA | MA_NO_DATA_AVAILABLE => MediaError::Corrupt {
            path: path.to_path_buf(),
            detail: detail.to_string(),
        },
        // Остальные коды при инициализации декодера (MA_ERROR, неизвестный
        // формат и т.п.) — обычно «формат не распознан».
        _ => MediaError::Unsupported {
            path: path.to_path_buf(),
            detail: detail.to_string(),
        },
    }
}

/// Формат аудио (по сигнатуре файла; для отображения в свойствах источника).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Wav,
    Flac,
    Mp3,
    OggVorbis,
    Unknown,
}

impl AudioFormat {
    pub fn label(self) -> &'static str {
        match self {
            AudioFormat::Wav => "WAV",
            AudioFormat::Flac => "FLAC",
            AudioFormat::Mp3 => "MP3",
            AudioFormat::OggVorbis => "OGG Vorbis",
            AudioFormat::Unknown => "неизвестный",
        }
    }
}

/// Определяет формат по сигнатуре (magic) первых байтов файла.
pub fn sniff_format(path: &Path) -> AudioFormat {
    use std::io::Read;
    let mut head = [0u8; 64];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    sniff_bytes(&head[..n])
}

/// Определяет формат по байтовому префиксу (без файлового ввода-вывода).
pub fn sniff_bytes(b: &[u8]) -> AudioFormat {
    if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        return AudioFormat::Wav;
    }
    if b.len() >= 4 && &b[0..4] == b"fLaC" {
        return AudioFormat::Flac;
    }
    if b.len() >= 4 && &b[0..4] == b"OggS" {
        return AudioFormat::OggVorbis;
    }
    if b.len() >= 3 && b[0] == b'I' && b[1] == b'D' && b[2] == b'3' {
        return AudioFormat::Mp3;
    }
    // MP3: синхрослово фрейма (11 бит: все единицы).
    if b.len() >= 2 && b[0] == 0xFF && (b[1] & 0xE0) == 0xE0 {
        return AudioFormat::Mp3;
    }
    AudioFormat::Unknown
}

/// Открытый декодер miniaudio (RAII).
pub struct Decoder {
    handle: *mut c_void,
    pub channels: u32,
    pub sample_rate: u32,
    /// Длина в кадрах, если формат её сообщает; иначе None.
    pub total_frames: Option<u64>,
}

// Декодер создаётся и уничтожается внутри одного вызова импорта в одном
// потоке (воркер), поэтому Send/Recv не требуется.

impl Decoder {
    /// Открывает файл для декодирования (f32, исходные каналы и частота).
    pub fn open(path: &Path) -> Result<Decoder, MediaError> {
        let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| MediaError::Io {
            path: path.to_path_buf(),
            detail: "путь содержит NUL-байт".into(),
        })?;
        let mut err_buf = [0i8; 512];
        let mut handle: *mut c_void = std::ptr::null_mut();
        let code = unsafe {
            na_dec_open(
                c_path.as_ptr(),
                &mut handle,
                err_buf.as_mut_ptr() as *mut c_char,
                err_buf.len(),
            )
        };
        if code != 0 || handle.is_null() {
            let detail = unsafe { CStr::from_ptr(err_buf.as_ptr() as *const c_char) }
                .to_string_lossy()
                .into_owned();
            return Err(classify_open_error(path, code, &detail));
        }
        let channels = unsafe { na_dec_channels(handle) };
        let sample_rate = unsafe { na_dec_samplerate(handle) };
        let mut len: u64 = 0;
        unsafe { na_dec_length(handle, &mut len) };
        Ok(Decoder {
            handle,
            channels: channels.max(1),
            sample_rate: if sample_rate == 0 { 44100 } else { sample_rate },
            total_frames: if len > 0 { Some(len) } else { None },
        })
    }

    /// Читает до `buf.len() / channels` кадров в interleaved-f32.
    /// Возвращает число прочитанных кадров (0 — конец потока).
    pub fn read(&mut self, buf: &mut [f32]) -> Result<usize, MediaError> {
        debug_assert_eq!(buf.len() % self.channels as usize, 0);
        let want = (buf.len() / self.channels as usize) as u64;
        let mut got: u64 = 0;
        let code = unsafe { na_dec_read(self.handle, buf.as_mut_ptr(), want, &mut got) };
        if code != 0 {
            return Err(MediaError::Corrupt {
                path: PathBuf::from("<декодер>"),
                detail: format!("ошибка чтения кадров (код {code})"),
            });
        }
        Ok(got as usize)
    }

    /// Перемещает позицию чтения (кадры от начала).
    pub fn seek(&mut self, frame: u64) -> Result<(), MediaError> {
        let code = unsafe { na_dec_seek(self.handle, frame) };
        if code != 0 {
            return Err(MediaError::Corrupt {
                path: PathBuf::from("<декодер>"),
                detail: format!("ошибка перемотки (код {code})"),
            });
        }
        Ok(())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { na_dec_close(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_recognizes_formats() {
        assert_eq!(sniff_bytes(b"RIFF\0\0\0\0WAVEfmt "), AudioFormat::Wav);
        assert_eq!(sniff_bytes(b"fLaC\0\0\0\0"), AudioFormat::Flac);
        assert_eq!(sniff_bytes(b"OggS\0\0\0\0"), AudioFormat::OggVorbis);
        assert_eq!(sniff_bytes(b"ID3\x04\0\0\0"), AudioFormat::Mp3);
        assert_eq!(sniff_bytes(&[0xFF, 0xFB, 0x90, 0x00]), AudioFormat::Mp3);
        assert_eq!(sniff_bytes(b"not audio at all"), AudioFormat::Unknown);
    }

    #[test]
    fn open_missing_file_reports_not_found() {
        let err = Decoder::open(Path::new("/nonexistent/definitely-missing.wav"))
            .err()
            .expect("ошибка ожидается");
        assert!(matches!(err, MediaError::NotFound(_)), "получено: {err:?}");
        assert!(err.to_string().contains("не найден"));
    }
}
