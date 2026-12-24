//! GUI: окно X11, программный рендер, состояние приложения.
//!
//! Ядро (`app`, `draw`, `font`, `layout`, `render`) не зависит от дисплея
//! и покрыто тестами; `x11` в песочнице честно сообщает, что DISPLAY
//! недоступен.

pub mod app;
pub mod draw;
pub mod font;
pub mod layout;
pub mod render;
pub mod theme;
pub mod x11;

use crate::device::{AudioCallback, AudioDevice, DeviceConfig};
use crate::engine::{Meters, PlaybackEngine, Transport};
use crate::export::spawn_export_worker;
use crate::media::spawn_media_worker;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::Arc;

use app::App;
use draw::Framebuffer;
use render::Fonts;
use x11::{UiEvent, Window};

/// Тихий колбэк для пробного открытия устройства (узнать частоту).
struct Silence;
impl AudioCallback for Silence {
    fn on_block(&mut self, out: &mut [f32], frames: usize) {
        out[..frames * 2].fill(0.0);
    }
}

/// Запускает приложение. `project` — путь к проекту из аргумента командной строки.
pub fn run(project: Option<PathBuf>) -> Result<(), String> {
    // Окно и шрифты.
    let mut window = Window::open("NexoraAudio — аудиоредактор", 1280, 800)?;
    let fonts = &mut Fonts::open()?;

    // Каналы и фоновые воркеры.
    let (snap_tx, snap_rx) = mpsc::channel();
    let (mjob_tx, mjob_rx) = mpsc::channel();
    let (mev_tx, mev_rx) = mpsc::channel();
    let (ejob_tx, ejob_rx) = mpsc::channel();
    let (eev_tx, eev_rx) = mpsc::channel();
    let shutdown = Arc::new(AtomicBool::new(false));
    let media_worker = spawn_media_worker(mjob_rx, mev_tx, Arc::clone(&shutdown));
    let export_worker = spawn_export_worker(ejob_rx, eev_tx);

    let transport = Arc::new(Transport::new());
    let meters = Arc::new(Meters::new());
    let mut app = App::new(
        Arc::clone(&transport),
        Arc::clone(&meters),
        snap_tx,
        mjob_tx,
        mev_rx,
        ejob_tx,
        eev_rx,
    );

    // Аудиоустройство: пробное открытие → фактическая частота → движок.
    let cfg = DeviceConfig::default();
    let (rate, device_info, device) = match AudioDevice::open(cfg, Box::new(Silence)) {
        Ok(probe) => {
            let r = probe.sample_rate();
            drop(probe);
            let engine = PlaybackEngine::new(
                Arc::new(app.editor.project.clone()),
                Arc::new(HashMap::new()),
                Arc::clone(&transport),
                Arc::clone(&meters),
                snap_rx,
                r,
            );
            match AudioDevice::open(
                DeviceConfig {
                    sample_rate: r,
                    ..cfg
                },
                Box::new(engine),
            ) {
                Ok(mut dev) => {
                    let info = format!("Звук: {} · {} Гц", dev.backend(), dev.sample_rate());
                    match dev.start() {
                        Ok(()) => (r, info, Some(dev)),
                        Err(e) => (r, format!("{} ({})", dev.backend(), e), Some(dev)),
                    }
                }
                Err(e) => (r, e.to_string(), None),
            }
        }
        Err(e) => {
            // Нет звука — работаем без устройства, причина видна в интерфейсе.
            drop(snap_rx);
            (cfg.sample_rate, e.to_string(), None)
        }
    };
    let _ = rate;
    app.device_info = device_info;
    app.sync_snapshots();

    if let Some(path) = project {
        app.open_path(&path.to_string_lossy());
    }

    // Кадровый буфер под текущий размер окна.
    let mut fb = Framebuffer::new(window.width, window.height);

    loop {
        app.tick();

        // События: ждём до 16 мс во время звука/прогресса, иначе 100 мс.
        let timeout = if app.transport.state() == crate::engine::TransportState::Playing
            || app.progress.is_some()
        {
            16
        } else {
            100
        };
        let _ = window.wait_event(timeout);
        let events: Vec<UiEvent> = window.pump_events();
        for ev in events {
            app.handle(ev);
        }
        if app.quit {
            break;
        }

        if fb.w != window.width || fb.h != window.height {
            fb.resize(window.width, window.height);
        }
        render::render(&app, &mut fb, fonts);
        if let Err(e) = window.present(&fb) {
            app.status = e;
            // Однократная ошибка вывода не должна ронять приложение.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    // Корректное завершение: воркеры видят shutdown и падение senders.
    shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
    drop(app);
    drop(device);
    let _ = media_worker.join();
    let _ = export_worker.join();
    Ok(())
}
