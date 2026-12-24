//! Headless-тесты GUI: шрифты, рендер, состояние приложения (без X11).

mod common;

use common::TempDir;
use nexoraaudio::decode::AudioFormat;
use nexoraaudio::engine::{Meters, Snapshot, Transport};
use nexoraaudio::gui::app::{App, ConfirmAction, InputKind, Modal};
use nexoraaudio::gui::draw::Framebuffer;
use nexoraaudio::gui::layout::Layout;
use nexoraaudio::gui::render::{render, Fonts};
use nexoraaudio::gui::theme::{BG, HEADER_W};
use nexoraaudio::gui::x11::{Key, UiEvent};
use nexoraaudio::media::{AudioBuffer, MediaEvent, MediaJob, MediaState, Peaks, SourceInfo};
use nexoraaudio::project::Project;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Каркас
// ---------------------------------------------------------------------------

struct Harness {
    app: App,
    media_jobs: Receiver<MediaJob>,
    export_jobs: Receiver<nexoraaudio::export::ExportJob>,
    media_ev: Sender<MediaEvent>,
    export_ev: Sender<nexoraaudio::export::ExportEvent>,
    snapshots: Receiver<Snapshot>,
}

fn harness() -> Harness {
    let (snap_tx, snap_rx) = mpsc::channel();
    let (mj_tx, mj_rx) = mpsc::channel();
    let (me_tx, me_rx) = mpsc::channel();
    let (ej_tx, ej_rx) = mpsc::channel();
    let (ee_tx, ee_rx) = mpsc::channel();
    let app = App::new(
        Arc::new(Transport::new()),
        Arc::new(Meters::new()),
        snap_tx,
        mj_tx,
        me_rx,
        ej_tx,
        ee_rx,
    );
    Harness {
        app,
        media_jobs: mj_rx,
        export_jobs: ej_rx,
        media_ev: me_tx,
        export_ev: ee_tx,
        snapshots: snap_rx,
    }
}

fn key(k: Key) -> UiEvent {
    UiEvent::Key {
        key: k,
        ctrl: false,
        shift: false,
    }
}

fn ctrl_key(k: Key) -> UiEvent {
    UiEvent::Key {
        key: k,
        ctrl: true,
        shift: false,
    }
}

fn char_key(c: char) -> UiEvent {
    key(Key::Char(c))
}

fn type_text(h: &mut Harness, s: &str) {
    for c in s.chars() {
        h.app.handle(char_key(c));
    }
}

/// Проект с одним клипом [0, 48000) на первой дорожке.
fn seed_clip(h: &mut Harness) {
    let mut p = Project::new("Тест", 48_000);
    p.media.push(nexoraaudio::project::MediaEntry {
        id: 1,
        path: PathBuf::from("a.wav"),
        format: "WAV".into(),
        sample_rate: 48_000,
        channels: 2,
        source_frames: 48_000,
        project_frames: 48_000,
        file_size: 1,
        mtime: 0,
    });
    p.ids.clip = 10;
    p.ids.media = 2;
    p.tracks[0].clips.push(nexoraaudio::project::Clip {
        id: 10,
        media_id: 1,
        start: 0,
        len: 48_000,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    h.app.editor.project = p;
    h.app.editor.dirty = false;
}

fn make_info(path: &str) -> SourceInfo {
    SourceInfo {
        path: PathBuf::from(path),
        format: AudioFormat::Wav,
        sample_rate: 44_100,
        channels: 2,
        frames: 44_100,
        file_size: 1234,
        mtime: 100,
    }
}

fn make_buffer(frames: u64) -> Arc<AudioBuffer> {
    let mut data = vec![0f32; frames as usize * 2];
    for (i, s) in data.iter_mut().enumerate() {
        *s = ((i % 100) as f32 / 100.0) - 0.5;
    }
    Arc::new(AudioBuffer {
        sample_rate: 48_000,
        channels: 2,
        frames,
        data,
    })
}

fn make_peaks(frames: u64) -> Arc<Peaks> {
    let buckets = (frames / 256).max(1) as usize;
    let mut levels = Vec::with_capacity(buckets * 2 * 2);
    for b in 0..buckets {
        let v = ((b * 37 % 20000) as i16) - 10_000;
        levels.push(v);
        levels.push(-v);
        levels.push(v / 2);
        levels.push(-v / 2);
    }
    Arc::new(Peaks {
        bucket: 256,
        frames,
        channels: 2,
        levels,
    })
}

// ---------------------------------------------------------------------------
// Шрифты и рендер
// ---------------------------------------------------------------------------

#[test]
fn fonts_load_and_measure_cyrillic() {
    let mut fonts = Fonts::open().expect("шрифты DejaVu должны быть в системе");
    assert!(fonts.regular.px > 0);
    let w1 = fonts.regular.measure("Привет, мир!");
    let w2 = fonts.regular.measure("");
    let w3 = fonts.small.measure("Привет, мир!");
    assert!(w1 > 50, "кириллица растеризуется: {w1}");
    assert_eq!(w2, 0);
    assert!(w3 < w1, "мелкий шрифт уже: {w3} < {w1}");
}

#[test]
fn fonts_draw_glyphs_onto_framebuffer() {
    let mut fonts = Fonts::open().unwrap();
    let mut fb = Framebuffer::new(200, 40);
    fb.fill(BG);
    fb.text(4, 8, "АБВ", 0xFFFFFFFF, &mut fonts.regular);
    let lit = fb.px.iter().filter(|&&p| p != BG).count();
    assert!(lit > 100, "пиксели глифов должны появиться: {lit}");
    // Второй цвет поверх — буфер не пустеет.
    fb.text(4, 8, "АБВ", 0xFFFF0000, &mut fonts.regular);
    let red = fb.px.iter().filter(|&&p| p == 0xFFFF0000).count();
    assert!(red > 20, "цвет применён: {red}");
}

#[test]
fn render_full_frame_and_modals() {
    let mut fonts = Fonts::open().unwrap();
    let mut h = harness();
    seed_clip(&mut h);

    let mut fb = Framebuffer::new(1280, 800);
    render(&h.app, &mut fb, &mut fonts);
    let lit = fb.px.iter().filter(|&&p| p != BG).count();
    assert!(lit > 50_000, "нарисован интерфейс: {lit}");

    // Каждый тип модального окна рисуется без паники.
    let modals = vec![
        Modal::Help,
        Modal::Input {
            kind: InputKind::Import,
            title: "Импорт".into(),
            value: "/tmp/x.wav".into(),
        },
        Modal::Export {
            path: "выход.wav".into(),
            format_idx: 1,
        },
        Modal::Confirm {
            title: "Файл существует".into(),
            message: "Перезаписать?".into(),
            action: ConfirmAction::Quit,
            back: Box::new(Modal::None),
        },
    ];
    for m in modals {
        h.app.modal = m;
        render(&h.app, &mut fb, &mut fonts);
    }
    h.app.modal = Modal::None;
}

#[test]
fn render_empty_project_does_not_panic() {
    let mut fonts = Fonts::open().unwrap();
    let h = harness();
    let mut fb = Framebuffer::new(800, 600);
    render(&h.app, &mut fb, &mut fonts);
    let lit = fb.px.iter().filter(|&&p| p != BG).count();
    assert!(lit > 10_000, "даже пустой проект рисует UI: {lit}");
}

// ---------------------------------------------------------------------------
// Импорт через воркер
// ---------------------------------------------------------------------------

#[test]
fn ctrl_i_opens_import_dialog_and_sends_job() {
    let mut h = harness();
    h.app.handle(ctrl_key(Key::Char('и'))); // русская раскладка: I → «ш»… берём латиницу
                                            // Латиница:
    h.app.handle(ctrl_key(Key::Char('i')));
    assert!(
        matches!(
            h.app.modal,
            Modal::Input {
                kind: InputKind::Import,
                ..
            }
        ),
        "диалог импорта: {:?}",
        h.app.modal
    );
    type_text(&mut h, "/tmp/голос.wav");
    if let Modal::Input { value, .. } = &h.app.modal {
        assert_eq!(value, "/tmp/голос.wav");
    }
    h.app.handle(key(Key::Return));
    assert!(matches!(h.app.modal, Modal::None), "диалог закрыт");
    let job = h
        .media_jobs
        .try_recv()
        .expect("задание импорта должно уйти в воркер");
    assert_eq!(job.path, PathBuf::from("/tmp/голос.wav"));
    assert_eq!(job.project_rate, 48_000);
    assert!(h.app.progress.is_some(), "прогресс показан");
}

#[test]
fn import_ready_adds_media_entry_and_clip() {
    let mut h = harness();
    // Стартуем импорт как из диалога.
    h.app.handle(ctrl_key(Key::Char('i')));
    type_text(&mut h, "/tmp/a.wav");
    h.app.handle(key(Key::Return));
    let job = h.media_jobs.try_recv().unwrap();
    let id = job.id;

    // Воркер прислал пики, затем готовность.
    h.media_ev
        .send(MediaEvent::Peaks {
            id,
            peaks: make_peaks(48_000),
        })
        .unwrap();
    h.app.poll_workers();
    assert!(matches!(
        h.app.media.get(id),
        Some(MediaState::Loading { peaks: Some(_) })
    ));

    h.media_ev
        .send(MediaEvent::Ready {
            id,
            info: Arc::new(make_info("/tmp/a.wav")),
            buffer: make_buffer(48_000),
            peaks: make_peaks(48_000),
            from_cache: false,
            warning: None,
        })
        .unwrap();
    h.app.poll_workers();

    let p = &h.app.editor.project;
    assert_eq!(p.media.len(), 1, "запись медиа добавлена");
    assert_eq!(p.media[0].id, id);
    assert_eq!(p.media[0].project_frames, 48_000);
    let clips: Vec<_> = p.tracks.iter().flat_map(|t| &t.clips).collect();
    assert_eq!(clips.len(), 1, "клип создан");
    assert_eq!(clips[0].media_id, id);
    assert_eq!(clips[0].start, 0, "клип на позиции курсора");
    assert_eq!(clips[0].len, 48_000);
    assert!(h.app.progress.is_none());
    assert!(h.app.status.contains("Импорт завершён"), "{}", h.app.status);
    assert!(h.app.selection.clip.is_some(), "клип выделен");
    // Проект ушёл в движок.
    assert!(h.snapshots.try_recv().is_ok(), "снапшот проекта отправлен");
}

#[test]
fn import_failure_reports_russian_status() {
    let mut h = harness();
    h.app.handle(ctrl_key(Key::Char('i')));
    type_text(&mut h, "/nope.wav");
    h.app.handle(key(Key::Return));
    let job = h.media_jobs.try_recv().unwrap();
    h.media_ev
        .send(MediaEvent::Failed {
            id: job.id,
            message: "Файл не найден".into(),
        })
        .unwrap();
    h.app.poll_workers();
    assert!(h.app.status.contains("не удался"), "{}", h.app.status);
    assert!(h.app.progress.is_none());
    assert!(h.app.editor.project.media.is_empty(), "записи нет");
}

// ---------------------------------------------------------------------------
// Редактирование мышью и клавиатурой
// ---------------------------------------------------------------------------

#[test]
fn clip_click_selects_and_drag_moves_with_single_undo() {
    let mut h = harness();
    seed_clip(&mut h);
    // Курсор за пределами линейки — не мешает.
    let pps = h.app.px_per_sec;
    let frame_x = move |frame: u64| -> i32 { HEADER_W + (frame as f64 / 48_000.0 * pps) as i32 };

    // Клик по клипу (lane: x ≥ HEADER_W, y в первом ряду).
    let y = Layout::new(1280, 800).tracks_top() + 40;
    let x = frame_x(24_000);
    h.app.handle(UiEvent::MouseDown { x, y, button: 1 });
    h.app.handle(UiEvent::MouseUp { x, y, button: 1 });
    assert_eq!(h.app.selection.clip, Some(10), "клик выбрал клип");

    // Перетаскивание вправо на 1 секунду.
    let x0 = frame_x(16_800);
    let x1 = frame_x(16_800 + 48_000);
    h.app.handle(UiEvent::MouseDown {
        x: x0,
        y,
        button: 1,
    });
    h.app.handle(UiEvent::MouseMove { x: x1, y });
    assert!(h.app.drag.is_some(), "перетаскивание активно");
    h.app.handle(UiEvent::MouseUp {
        x: x1,
        y,
        button: 1,
    });
    assert!(h.app.drag.is_none());
    let clip = &h.app.editor.project.tracks[0].clips[0];
    assert_eq!(clip.start, 48_000, "сдвинут ровно на 1 с");
    assert!(h.app.editor.can_undo());

    // Один Ctrl+Z возвращает как было.
    h.app.handle(ctrl_key(Key::Char('z')));
    let clip = &h.app.editor.project.tracks[0].clips[0];
    assert_eq!(clip.start, 0, "undo вернул позицию");
    assert!(!h.app.editor.can_undo(), "история пуста");
    // Снапшоты ушли в движок на каждое изменение.
    let mut n = 0;
    while h.snapshots.try_recv().is_ok() {
        n += 1;
    }
    assert!(n >= 4, "минимум 4 снапшота (выбор+движение+undo+…): {n}");
}

#[test]
fn drag_cannot_move_clip_before_zero() {
    let mut h = harness();
    seed_clip(&mut h);
    let y = Layout::new(1280, 800).tracks_top() + 40;
    // Захват в начале клипа, уводим влево за ноль.
    h.app.handle(UiEvent::MouseDown {
        x: HEADER_W + 2,
        y,
        button: 1,
    });
    h.app.handle(UiEvent::MouseMove {
        x: HEADER_W - 400,
        y,
    });
    h.app.handle(UiEvent::MouseUp {
        x: HEADER_W - 400,
        y,
        button: 1,
    });
    let clip = &h.app.editor.project.tracks[0].clips[0];
    assert_eq!(clip.start, 0, "клип не уходит левее нуля");
}

#[test]
fn split_duplicate_delete_keys() {
    let mut h = harness();
    seed_clip(&mut h);

    // Курсор на середину клипа → S = разрез.
    h.app.transport.seek(24_000);
    h.app.selection.clip = Some(10);
    h.app.handle(char_key('s'));
    let clips = &h.app.editor.project.tracks[0].clips;
    assert_eq!(clips.len(), 2, "разрезано на два");
    assert_eq!(clips[0].len, 24_000);
    assert_eq!(clips[1].start, 24_000);
    assert_eq!(clips[1].len, 24_000);
    assert!(h.app.status.contains("Разрезано"), "{}", h.app.status);

    // D = дублировать выделенный (левый).
    h.app.selection.clip = Some(clips[0].id);
    let before = h.app.editor.project.tracks[0].clips.len();
    h.app.handle(char_key('d'));
    assert_eq!(
        h.app.editor.project.tracks[0].clips.len(),
        before + 1,
        "дубликат добавлен"
    );
    let new_id = h.app.selection.clip.expect("выделен дубликат");
    assert_ne!(new_id, 10);

    // Del = удалить дубликат → снова before клипов.
    h.app.handle(key(Key::Delete));
    assert_eq!(h.app.editor.project.tracks[0].clips.len(), before, "удалён");
    assert!(h.app.selection.clip.is_none());

    // Ctrl+Z отменяет удаление (before+1), Ctrl+Y повторяет (before).
    h.app.handle(ctrl_key(Key::Char('z')));
    assert_eq!(
        h.app.editor.project.tracks[0].clips.len(),
        before + 1,
        "undo вернул"
    );
    h.app.handle(ctrl_key(Key::Char('y')));
    assert_eq!(
        h.app.editor.project.tracks[0].clips.len(),
        before,
        "redo снова удалил"
    );
}

#[test]
fn split_outside_clip_reports_error_without_history() {
    let mut h = harness();
    seed_clip(&mut h);
    h.app.selection.clip = Some(10);
    h.app.transport.seek(100); // внутри? клип [0,48000) → внутри ок;
                               // …а на границе — ошибка.
    h.app.transport.seek(0);
    h.app.handle(char_key('s'));
    assert!(
        h.app.status.contains("вне") || h.app.status.contains("клипа"),
        "ошибка на границе: {}",
        h.app.status
    );
    assert!(!h.app.editor.can_undo(), "история не выросла");
    assert_eq!(h.app.editor.project.tracks[0].clips.len(), 1);
}

#[test]
fn track_keys_select_mute_lock_gain() {
    let mut h = harness();
    seed_clip(&mut h);
    // Вторая дорожка.
    h.app.handle(ctrl_key(Key::Char('t')));
    assert_eq!(h.app.editor.project.tracks.len(), 2);

    h.app.handle(key(Key::Up));
    let t0 = h.app.editor.project.tracks[0].id;
    assert_eq!(h.app.selection.track, Some(t0));

    h.app.handle(char_key('m'));
    assert!(h.app.editor.project.tracks[0].mute, "mute включён");
    h.app.handle(char_key('m'));
    assert!(!h.app.editor.project.tracks[0].mute, "mute выключен");

    h.app.handle(char_key('l'));
    assert!(h.app.editor.project.tracks[0].locked, "lock включён");
    // Заблокированная дорожка не даёт удалить клип.
    h.app.selection.clip = Some(10);
    h.app.handle(key(Key::Delete));
    assert_eq!(
        h.app.editor.project.tracks[0].clips.len(),
        1,
        "удаление запрещено"
    );
    assert!(h.app.status.contains("заблокирована"), "{}", h.app.status);
    h.app.handle(char_key('l')); // разблокировать

    let g0 = h.app.editor.project.tracks[0].gain_db;
    h.app.handle(char_key('+'));
    assert!((h.app.editor.project.tracks[0].gain_db - (g0 + 1.0)).abs() < 1e-6);
    h.app.handle(char_key('-'));
    assert!((h.app.editor.project.tracks[0].gain_db - g0).abs() < 1e-6);
}

#[test]
fn mute_allows_undo_and_engine_sync() {
    let mut h = harness();
    seed_clip(&mut h);
    h.app.selection.track = Some(h.app.editor.project.tracks[0].id);
    h.app.handle(char_key('m'));
    assert!(h.app.editor.project.tracks[0].mute);
    h.app.handle(ctrl_key(Key::Char('z')));
    assert!(!h.app.editor.project.tracks[0].mute, "undo снял mute");
}

// ---------------------------------------------------------------------------
// Транспорт и масштаб
// ---------------------------------------------------------------------------

#[test]
fn space_toggles_playback_and_empty_project_warns() {
    let mut h = harness();
    h.app.handle(key(Key::Space));
    assert!(h.app.status.contains("пуст"), "{}", h.app.status);
    assert_eq!(
        h.app.transport.state(),
        nexoraaudio::engine::TransportState::Stopped
    );

    seed_clip(&mut h);
    h.app.handle(key(Key::Space));
    assert_eq!(
        h.app.transport.state(),
        nexoraaudio::engine::TransportState::Playing
    );
    h.app.handle(key(Key::Space));
    assert_eq!(
        h.app.transport.state(),
        nexoraaudio::engine::TransportState::Paused
    );
    // Дойдя до конца — стоп с перемоткой.
    h.app.transport.seek(48_000);
    h.app.handle(key(Key::Space));
    // pos == end → перемотка в 0 и старт
    assert_eq!(
        h.app.transport.state(),
        nexoraaudio::engine::TransportState::Playing
    );
    assert_eq!(h.app.transport.position(), 0);
}

#[test]
fn seek_keys_and_home_end() {
    let mut h = harness();
    seed_clip(&mut h);
    h.app.handle(key(Key::Right)); // +0.1 с
    assert_eq!(h.app.transport.position(), 4_800);
    h.app.handle(key(Key::Left));
    assert_eq!(h.app.transport.position(), 0);
    h.app.handle(key(Key::End));
    assert_eq!(h.app.transport.position(), 48_000);
    h.app.handle(key(Key::Home));
    assert_eq!(h.app.transport.position(), 0);
    // Shift+Right — один кадр.
    h.app.handle(UiEvent::Key {
        key: Key::Right,
        ctrl: false,
        shift: true,
    });
    assert_eq!(h.app.transport.position(), 1);
}

#[test]
fn zoom_keys_change_scale() {
    let mut h = harness();
    let p0 = h.app.px_per_sec;
    h.app.handle(key(Key::PageUp));
    assert_eq!(h.app.px_per_sec, p0 * 2.0);
    h.app.handle(key(Key::PageDown));
    assert_eq!(h.app.px_per_sec, p0);
    for _ in 0..20 {
        h.app.handle(key(Key::PageUp));
    }
    assert!(h.app.px_per_sec <= 2_000.0, "верхняя граница масштаба");
    for _ in 0..40 {
        h.app.handle(key(Key::PageDown));
    }
    assert!(h.app.px_per_sec >= 5.0, "нижняя граница масштаба");
}

#[test]
fn ruler_click_seeks() {
    let mut h = harness();
    seed_clip(&mut h);
    let layout = Layout::new(1280, 800);
    let y = layout.ruler().y + 5;
    let x = HEADER_W + 80; // 1 с при 80 px/с
    h.app.handle(UiEvent::MouseDown { x, y, button: 1 });
    h.app.handle(UiEvent::MouseUp { x, y, button: 1 });
    assert!(
        (h.app.transport.position() as i64 - 48_000).abs() <= 300,
        "позиция {} ≈ 48000",
        h.app.transport.position()
    );
}

// ---------------------------------------------------------------------------
// Сохранение/открытие/экспорт/выход
// ---------------------------------------------------------------------------

#[test]
fn save_open_roundtrip_via_dialogs() {
    let dir = TempDir::new("gui-save");
    let path = dir.path().join("тест.nexora.json");
    let mut h = harness();
    seed_clip(&mut h);

    // Ctrl+S без пути → диалог сохранения.
    h.app.handle(ctrl_key(Key::Char('s')));
    assert!(matches!(
        h.app.modal,
        Modal::Input {
            kind: InputKind::Save,
            ..
        }
    ));
    // Очищаем значение и вводим путь.
    if let Modal::Input { value, .. } = &mut h.app.modal {
        value.clear();
    }
    type_text(&mut h, &path.to_string_lossy());
    h.app.handle(key(Key::Return));
    assert!(path.is_file(), "файл проекта создан");
    assert!(h.app.status.contains("сохранён"), "{}", h.app.status);
    assert!(!h.app.editor.dirty);

    // Портим состояние (новая дорожка) и открываем заново.
    h.app.handle(ctrl_key(Key::Char('t')));
    assert_eq!(h.app.editor.project.tracks.len(), 2);
    assert!(h.app.editor.dirty);

    h.app.handle(ctrl_key(Key::Char('o')));
    assert!(matches!(
        h.app.modal,
        Modal::Input {
            kind: InputKind::Open,
            ..
        }
    ));
    if let Modal::Input { value, .. } = &mut h.app.modal {
        value.clear();
    }
    type_text(&mut h, &path.to_string_lossy());
    h.app.handle(key(Key::Return));
    assert_eq!(
        h.app.editor.project.tracks.len(),
        1,
        "открыт сохранённый вариант (1 дорожка)"
    );
    assert!(!h.app.editor.dirty, "загрузка не грязная");
    assert!(h.app.status.contains("открыт"), "{}", h.app.status);
    assert_eq!(h.app.project_path.as_deref(), Some(path.as_path()));
}

#[test]
fn export_asks_overwrite_then_sends_job() {
    let dir = TempDir::new("gui-export");
    let target = dir.path().join("mix.wav");
    std::fs::write(&target, b"OLD").unwrap();

    let mut h = harness();
    seed_clip(&mut h);
    h.app.modal = Modal::Export {
        path: target.to_string_lossy().into_owned(),
        format_idx: 0,
    };
    h.app.handle(key(Key::Return));
    match &h.app.modal {
        Modal::Confirm { title, action, .. } => {
            assert!(title.contains("существует"), "{title}");
            assert!(matches!(action, ConfirmAction::ExportOverwrite { .. }));
        }
        other => panic!("ожидалось подтверждение, получено {other:?}"),
    }
    // Нет → назад к диалогу экспорта.
    h.app.handle(key(Key::Escape));
    assert!(matches!(h.app.modal, Modal::Export { .. }));

    // Да → задание уходит в воркер.
    h.app.handle(key(Key::Return));
    h.app.handle(key(Key::Return));
    let job = h
        .export_jobs
        .try_recv()
        .expect("задание экспорта отправлено");
    assert_eq!(job.request.path, target, "путь совпадает");
    assert_eq!(job.request.opts.end_frame, 48_000);
    assert!(h.app.progress.is_some());
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"OLD",
        "до воркера файл не тронут"
    );

    // Событие Done.
    h.export_ev
        .send(nexoraaudio::export::ExportEvent::Done(
            nexoraaudio::export::ExportStats {
                frames: 48_000,
                bytes: 100,
                sample_rate: 48_000,
                format: nexoraaudio::export::PcmFormat::Pcm16,
            },
        ))
        .unwrap();
    h.app.poll_workers();
    assert!(
        h.app.status.contains("Экспорт завершён"),
        "{}",
        h.app.status
    );
    assert!(h.app.progress.is_none());
}

#[test]
fn export_cancel_via_escape() {
    let mut h = harness();
    seed_clip(&mut h);
    h.app.modal = Modal::Export {
        path: "/tmp/definitely-not-existing-xyz.wav".into(),
        format_idx: 0,
    };
    h.app.handle(key(Key::Return)); // файла нет → сразу задание
    let job = h.export_jobs.try_recv().unwrap();
    assert!(h.app.progress.is_some());
    h.app.handle(key(Key::Escape));
    assert!(
        job.cancel.load(std::sync::atomic::Ordering::Relaxed),
        "флаг отмены"
    );
    h.export_ev
        .send(nexoraaudio::export::ExportEvent::Cancelled)
        .unwrap();
    h.app.poll_workers();
    assert!(h.app.status.contains("отменён"), "{}", h.app.status);
}

#[test]
fn close_dirty_shows_confirm_and_clean_quits() {
    let mut h = harness();
    seed_clip(&mut h);
    h.app.handle(ctrl_key(Key::Char('t'))); // сделать грязным
    assert!(h.app.editor.dirty);

    h.app.handle(UiEvent::CloseRequested);
    match &h.app.modal {
        Modal::Confirm { title, action, .. } => {
            assert!(title.contains("Выход"), "{title}");
            assert!(matches!(action, ConfirmAction::Quit));
        }
        other => panic!("ожидался диалог выхода: {other:?}"),
    }
    assert!(!h.app.quit, "ещё не выходим");
    // Нет → отмена.
    h.app.handle(key(Key::Escape));
    assert!(!h.app.quit);
    assert!(matches!(h.app.modal, Modal::None));

    // Закрыть снова и согласиться.
    h.app.handle(UiEvent::CloseRequested);
    h.app.handle(key(Key::Return));
    assert!(h.app.quit, "выход подтверждён");

    // Чистый проект закрывается сразу.
    let mut h2 = harness();
    h2.app.handle(UiEvent::CloseRequested);
    assert!(h2.app.quit, "чистый проект закрывается без вопросов");
}

#[test]
fn help_dialog_closes_with_escape() {
    let mut h = harness();
    h.app.handle(key(Key::Char('?')));
    assert!(matches!(h.app.modal, Modal::Help));
    h.app.handle(key(Key::Escape));
    assert!(matches!(h.app.modal, Modal::None));
}

// ---------------------------------------------------------------------------
// Воркер импорта: прогресс и подсказки
// ---------------------------------------------------------------------------

#[test]
fn progress_event_updates_status_bar() {
    let mut h = harness();
    h.app.handle(ctrl_key(Key::Char('i')));
    type_text(&mut h, "/tmp/x.wav");
    h.app.handle(key(Key::Return));
    let job = h.media_jobs.try_recv().unwrap();
    h.media_ev
        .send(MediaEvent::Progress {
            id: job.id,
            phase: nexoraaudio::media::ImportPhase::Decoding(0.42),
        })
        .unwrap();
    h.app.poll_workers();
    let (label, frac) = h.app.progress.clone().expect("прогресс есть");
    assert!(label.contains("Импорт"), "{label}");
    assert!((frac - 0.42).abs() < 1e-6, "{frac}");

    // Готовность → прогресс снят, статус обновлён.
    h.media_ev
        .send(MediaEvent::Ready {
            id: job.id,
            info: Arc::new(make_info("/tmp/x.wav")),
            buffer: make_buffer(48_000),
            peaks: make_peaks(48_000),
            from_cache: true,
            warning: Some("каналов больше двух — используются первые два".into()),
        })
        .unwrap();
    h.app.poll_workers();
    assert!(h.app.progress.is_none());
    assert!(
        h.app.status.contains("предупреждение") || h.app.status.contains("каналов"),
        "{}",
        h.app.status
    );
}
