//! Тесты аудиоустройства: без устройства в песочнице — русская ошибка;
//! с устройством (машина пользователя) — открытый/закрытый RAII-цикл.
//! Тесты не предполагают наличия backend'а.

use nexoraaudio::device::{
    device_trampoline, label_for_backend_id, AudioCallback, AudioDevice, DeviceConfig, DeviceError,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Безвредный колбэк: зануляет буфер (устройство в тестах не должно писать мусор).
struct Silence;
impl AudioCallback for Silence {
    fn on_block(&mut self, out: &mut [f32], frames: usize) {
        out[..frames * 2].fill(0.0);
    }
}

#[test]
fn backend_label_mapping_is_correct() {
    // FFI-маппинг ma_backend → строка (7/8/9 — Pulse/ALSA/JACK в miniaudio).
    assert_eq!(label_for_backend_id(7), "PulseAudio");
    assert_eq!(label_for_backend_id(8), "ALSA");
    assert_eq!(label_for_backend_id(9), "JACK");
    assert_eq!(label_for_backend_id(999), "", "неизвестный id — пусто");
}

#[test]
fn open_device_env_agnostic() {
    let cfg = DeviceConfig {
        sample_rate: 48_000,
        channels: 2,
    };
    match AudioDevice::open(cfg, Box::new(Silence)) {
        Ok(mut dev) => {
            // На машине с аудио: успешный цикл open/start/stop/drop.
            assert!(dev.sample_rate() > 0, "частота устройства");
            let known = ["PulseAudio", "ALSA", "JACK", "Null"];
            assert!(known.contains(&dev.backend().as_str()), "{}", dev.backend());
            dev.start().expect("запуск устройства");
            std::thread::sleep(std::time::Duration::from_millis(50));
            dev.stop().expect("остановка устройства");
        }
        Err(e) => {
            // В песочнице backend'ов нет: честная русская ошибка.
            let msg = e.to_string();
            assert!(
                msg.contains("Не удалось открыть аудиоустройство"),
                "сообщение: {msg}"
            );
        }
    }
}

#[test]
fn device_error_display_is_russian() {
    let e = DeviceError("Не удалось открыть аудиоустройство: тест".into());
    assert!(e.to_string().contains("Не удалось открыть"));
    let boxed: Box<dyn std::error::Error> = Box::new(e);
    assert!(!boxed.to_string().is_empty());
}

#[test]
fn trampoline_dispatches_into_callback() {
    // Прямой вызов C-трамплина с Box<dyn AudioCallback> в userdata —
    // тот же путь, которым miniaudio вызывает колбэк устройства.
    let called = Arc::new(AtomicBool::new(false));
    let marker = Arc::new(AtomicU32::new(0));

    struct Probe {
        called: Arc<AtomicBool>,
        marker: Arc<AtomicU32>,
    }
    impl AudioCallback for Probe {
        fn on_block(&mut self, out: &mut [f32], frames: usize) {
            self.called.store(true, Ordering::Relaxed);
            self.marker.store(frames as u32, Ordering::Relaxed);
            for (i, s) in out[..frames * 2].iter_mut().enumerate() {
                *s = (i % 7) as f32 * 0.1;
            }
        }
    }

    let boxed: Box<dyn AudioCallback> = Box::new(Probe {
        called: called.clone(),
        marker: marker.clone(),
    });
    let raw = Box::into_raw(Box::new(boxed));

    let mut buf = vec![9.0f32; 64 * 2];
    unsafe { device_trampoline(raw as *mut _, buf.as_mut_ptr(), 64) };

    assert!(called.load(Ordering::Relaxed), "колбэк вызван");
    assert_eq!(marker.load(Ordering::Relaxed), 64, "frames переданы");
    assert!((buf[0] - 0.0).abs() < 1e-6, "буфер перезаписан");
    assert!((buf[8] - 0.1).abs() < 1e-6, "данные из колбэка");

    // Возвращаем Box и освобождаем.
    drop(unsafe { Box::from_raw(raw) });
}

#[test]
fn trampoline_ignores_null_userdata() {
    // Безопасность: null userdata/out не должен паниковать.
    let mut buf = vec![1.0f32; 8];
    unsafe {
        device_trampoline(std::ptr::null_mut(), buf.as_mut_ptr(), 4);
        device_trampoline(std::ptr::null_mut(), std::ptr::null_mut(), 4);
    }
    assert_eq!(buf, vec![1.0f32; 8], "буфер не тронут");
}

#[test]
fn engine_implements_audio_callback_trait() {
    // PlaybackEngine можно отдать устройству как Box<dyn AudioCallback>.
    use nexoraaudio::engine::{Meters, PlaybackEngine, Transport};
    use nexoraaudio::media::AudioBuffer;
    use nexoraaudio::project::{Clip, MediaEntry, Project};
    use std::collections::HashMap;
    use std::sync::mpsc;

    let mut p = Project::new("trait", 48_000);
    p.media.push(MediaEntry {
        id: 1,
        path: "x.wav".into(),
        format: "WAV".into(),
        sample_rate: 48_000,
        channels: 2,
        source_frames: 480,
        project_frames: 480,
        file_size: 1,
        mtime: 0,
    });
    p.ids.clip = 7;
    p.tracks[0].clips.push(Clip {
        id: 7,
        media_id: 1,
        start: 0,
        len: 480,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    let mut data = Vec::with_capacity(480 * 2);
    for _ in 0..480 {
        data.push(0.5);
        data.push(0.5);
    }
    let mut m: HashMap<u64, Arc<AudioBuffer>> = HashMap::new();
    m.insert(
        1,
        Arc::new(AudioBuffer {
            sample_rate: 48_000,
            channels: 2,
            frames: 480,
            data,
        }),
    );

    let transport = Arc::new(Transport::new());
    let meters = Arc::new(Meters::new());
    let (_tx, rx) = mpsc::channel();
    let engine = PlaybackEngine::new(
        Arc::new(p),
        Arc::new(m),
        Arc::clone(&transport),
        meters,
        rx,
        48_000,
    );

    let mut out = vec![0f32; 256 * 2];
    let mut cb: Box<dyn AudioCallback> = Box::new(engine);

    // Не играем → через trait-колбэк тишина.
    cb.on_block(&mut out, 256);
    assert!(out.iter().all(|&s| s == 0.0), "на паузе тихо");

    // Включаем через общий Transport (Arc снаружи бокса) → микш уходит в trait.
    transport.play();
    cb.on_block(&mut out, 256);
    assert!(
        (out[0] - 0.5).abs() < 1e-6,
        "через trait приходит микш: {}",
        out[0]
    );
    assert_eq!(
        transport.state(),
        nexoraaudio::engine::TransportState::Playing
    );
}
