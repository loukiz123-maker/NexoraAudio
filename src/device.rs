//! Аудиовыход через встроенный C-слой (`third_party/nexora_audio.c` → miniaudio).
//!
//! В песочнице ни одного backend нет (нет PulseAudio/ALSA/JACK) — открытие
//! честно возвращает ошибку на русском; на машине с аудиоустройством
//! открывается и играет. Тесты не предполагают наличие устройства.

use std::ffi::{c_char, c_void, CStr};

/// Колбэк аудиовыхода: interleaved stereo f32, ≥ frames*2.
pub trait AudioCallback: Send {
    fn on_block(&mut self, out: &mut [f32], frames: usize);
}

extern "C" {
    fn na_dev_open(
        rate: u32,
        channels: u32,
        callback: unsafe extern "C" fn(userdata: *mut c_void, out: *mut f32, frames: u32),
        userdata: *mut c_void,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    fn na_dev_start(handle: *mut c_void) -> i32;
    fn na_dev_stop(handle: *mut c_void) -> i32;
    fn na_dev_close(handle: *mut c_void);
    fn na_dev_rate(handle: *mut c_void) -> u32;
    fn na_dev_backend(handle: *mut c_void) -> i32;
    fn na_backend_label(backend: i32) -> *const c_char;
}

/// Ошибка открытия/запуска устройства.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceError(pub String);

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for DeviceError {}

/// Конфигурация выхода.
#[derive(Debug, Clone, Copy)]
pub struct DeviceConfig {
    pub sample_rate: u32,
    pub channels: u16,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        DeviceConfig {
            sample_rate: 48_000,
            channels: 2,
        }
    }
}

/// Метка backend'а по его идентификатору ma_backend (для строки состояния).
/// Известные id: 7 = PulseAudio, 8 = ALSA, 9 = JACK; иначе — пустая строка.
pub fn label_for_backend_id(id: i32) -> String {
    unsafe {
        let p = na_backend_label(id);
        if p.is_null() {
            return String::new();
        }
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// C-трамплин: вызывается miniaudio из потока устройства.
///
/// # Safety
/// `userdata` должен быть сырой указателем на `Box<dyn AudioCallback>`,
/// `out` — на буфер не меньше `frames*2` элементов f32; оба — валидные
/// указатели на всё время вызова (гарантируется [`AudioDevice`]).
pub unsafe extern "C" fn device_trampoline(userdata: *mut c_void, out: *mut f32, frames: u32) {
    if userdata.is_null() || out.is_null() {
        return;
    }
    let cb = unsafe { &mut *(userdata as *mut Box<dyn AudioCallback>) };
    let len = frames as usize * 2;
    let slice = unsafe { std::slice::from_raw_parts_mut(out, len) };
    cb.on_block(slice, frames as usize);
}

/// Открытое устройство вывода. Drop останавливает и закрывает его.
pub struct AudioDevice {
    handle: *mut c_void,
    callback: Option<Box<Box<dyn AudioCallback>>>,
}

// Устройство принадлежит одному потоку GUI/аудио; handle защищён порядком drop.
unsafe impl Send for AudioDevice {}

impl AudioDevice {
    /// Открывает выход. При ошибке — русское сообщение с деталью miniaudio.
    pub fn open(
        cfg: DeviceConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<AudioDevice, DeviceError> {
        let boxed = Box::new(callback);
        let userdata = &*boxed as *const Box<dyn AudioCallback> as *mut c_void;
        let mut err_buf = vec![0 as c_char; 512];
        let handle = unsafe {
            na_dev_open(
                cfg.sample_rate,
                cfg.channels as u32,
                device_trampoline,
                userdata,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if handle.is_null() {
            let detail = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let detail = if detail.is_empty() {
                "ни один backend (PulseAudio, ALSA, JACK) недоступен".to_string()
            } else {
                detail
            };
            return Err(DeviceError(format!(
                "Не удалось открыть аудиоустройство: {detail}"
            )));
        }
        Ok(AudioDevice {
            handle,
            callback: Some(boxed),
        })
    }

    /// Запускает поток вывода.
    pub fn start(&mut self) -> Result<(), DeviceError> {
        let rc = unsafe { na_dev_start(self.handle) };
        if rc != 0 {
            return Err(DeviceError(format!(
                "Не удалось запустить аудиовыход (код {rc})"
            )));
        }
        Ok(())
    }

    /// Останавливает поток вывода (без закрытия).
    pub fn stop(&mut self) -> Result<(), DeviceError> {
        let rc = unsafe { na_dev_stop(self.handle) };
        if rc != 0 {
            return Err(DeviceError(format!(
                "Не удалось остановить аудиовыход (код {rc})"
            )));
        }
        Ok(())
    }

    /// Фактическая частота устройства (после открытия).
    pub fn sample_rate(&self) -> u32 {
        unsafe { na_dev_rate(self.handle) }
    }

    /// Метка backend'а, например "PulseAudio".
    pub fn backend(&self) -> String {
        let id = unsafe { na_dev_backend(self.handle) };
        label_for_backend_id(id)
    }
}

impl Drop for AudioDevice {
    fn drop(&mut self) {
        unsafe {
            na_dev_stop(self.handle);
            na_dev_close(self.handle);
        }
        // handle закрыт — колбэки больше не вызываются: можно отдать Box.
        drop(self.callback.take());
    }
}
