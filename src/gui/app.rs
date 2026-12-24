//! Состояние приложения: проект, выделение, модальные окна, ввод.
//!
//! Не зависит от X11: события приходят абстрактными [`UiEvent`], вывод —
//! через [`App`] поля (status/progress/drag…), который рисует `render`.
//! Весь ввод и редактирование покрыты headless-тестами.

use crate::edit::{delete_clip, duplicate_clip, move_clip, split_clip, EditError, Editor};
use crate::engine::{Meters, Snapshot, Transport, TransportState};
use crate::export::{ExportEvent, ExportJob, ExportOptions, ExportRequest, PcmFormat};
use crate::gui::draw::Rect;
use crate::gui::layout::{modal_button_rects, modal_panel, Layout, ToolbarAction};
use crate::gui::x11::{Key, UiEvent};
use crate::media::{AudioBuffer, MediaEvent, MediaJob, MediaState, MediaStore, SourceInfo};
use crate::project::{Clip, MediaEntry, Project};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Форматы экспорта (индексы модального окна).
pub const EXPORT_FORMATS: [PcmFormat; 4] = [
    PcmFormat::Pcm16,
    PcmFormat::Pcm24,
    PcmFormat::Pcm32,
    PcmFormat::Float32,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub track: Option<u64>,
    pub clip: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Import,
    Open,
    Save,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Перезаписать файл экспорта.
    ExportOverwrite { path: String, format_idx: usize },
    /// Выйти без сохранения.
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Modal {
    None,
    Input {
        kind: InputKind,
        title: String,
        value: String,
    },
    Export {
        path: String,
        format_idx: usize,
    },
    Confirm {
        title: String,
        message: String,
        action: ConfirmAction,
        back: Box<Modal>,
    },
    Help,
}

impl Modal {
    /// Подписи кнопок слева направо (индексы = modal_button_rects).
    pub fn button_labels(&self) -> Vec<&'static str> {
        match self {
            Modal::None => vec![],
            Modal::Input { .. } => vec!["Отмена", "ОК"],
            Modal::Export { .. } => vec!["Отмена", "Экспорт"],
            Modal::Confirm { .. } => vec!["Нет", "Да"],
            Modal::Help => vec!["ОК"],
        }
    }
}

/// Перетаскивание клипа мышью (без истории — один undo на отпускание).
#[derive(Debug, Clone, Copy)]
pub struct Drag {
    pub clip_id: u64,
    pub track_id: u64,
    /// Кадр клипа под курсором в момент захвата.
    pub grab: i64,
    /// Текущее смещение (кадры), превью.
    pub delta: i64,
}

#[derive(Debug, Clone)]
struct PendingImport {
    path: PathBuf,
    track: Option<u64>,
    at: u64,
    add_clip: bool,
}

pub struct App {
    pub editor: Editor,
    pub media: MediaStore,
    pub transport: Arc<Transport>,
    pub meters: Arc<Meters>,
    pub selection: Selection,
    pub modal: Modal,
    pub status: String,
    /// (подпись, доля 0..1) — импорт/экспорт.
    pub progress: Option<(String, f32)>,
    pub project_path: Option<PathBuf>,
    pub view_start: u64,
    pub px_per_sec: f64,
    pub drag: Option<Drag>,
    pub scrub: bool,
    pub mouse: (i32, i32),
    pub quit: bool,
    pub window: (i32, i32),
    pub device_info: String,
    /// Счётчик вспышки индикатора CLIP (кадры).
    pub clip_flash: u32,
    /// Снимок проекта для аудиодвижка — шлётся при каждой правке.
    snap_tx: Sender<Snapshot>,
    media_jobs: Sender<MediaJob>,
    media_events: Receiver<MediaEvent>,
    export_jobs: Sender<ExportJob>,
    export_events: Receiver<ExportEvent>,
    pending: HashMap<u64, PendingImport>,
    export_cancel: Option<Arc<AtomicBool>>,
}

impl App {
    pub fn new(
        transport: Arc<Transport>,
        meters: Arc<Meters>,
        snap_tx: Sender<Snapshot>,
        media_jobs: Sender<MediaJob>,
        media_events: Receiver<MediaEvent>,
        export_jobs: Sender<ExportJob>,
        export_events: Receiver<ExportEvent>,
    ) -> App {
        App {
            editor: Editor::new(Project::new("Новый проект", 48_000)),
            media: MediaStore::new(),
            transport,
            meters,
            selection: Selection::default(),
            modal: Modal::None,
            status: "Готово. F1 — справка по горячим клавишам".into(),
            progress: None,
            project_path: None,
            view_start: 0,
            px_per_sec: 80.0,
            drag: None,
            scrub: false,
            mouse: (0, 0),
            quit: false,
            window: (1280, 800),
            device_info: String::new(),
            clip_flash: 0,
            snap_tx,
            media_jobs,
            media_events,
            export_jobs,
            export_events,
            pending: HashMap::new(),
            export_cancel: None,
        }
    }

    fn status<S: Into<String>>(&mut self, s: S) {
        self.status = s.into();
    }

    // -----------------------------------------------------------------------
    // Синхронизация с движком
    // -----------------------------------------------------------------------

    /// Шлёт актуальный проект и буферы медиа в аудиодвижок.
    pub fn sync_snapshots(&self) {
        let _ = self
            .snap_tx
            .send(Snapshot::Project(Arc::new(self.editor.project.clone())));
        let _ = self
            .snap_tx
            .send(Snapshot::Media(Arc::new(self.media.snapshot_buffers())));
    }

    /// Применяет операцию редактирования + синхронизация + статус.
    fn edit<F>(&mut self, op: F)
    where
        F: FnOnce(&mut Project) -> Result<(), EditError>,
    {
        match self.editor.apply(op) {
            Ok(()) => {
                self.sync_snapshots();
                self.status("Изменение применено");
            }
            Err(e) => self.status(e.to_string()),
        }
    }

    fn undo(&mut self) {
        if self.editor.undo() {
            self.sync_snapshots();
            self.status("Отмена действия");
        } else {
            self.status("Нечего отменять");
        }
    }

    fn redo(&mut self) {
        if self.editor.redo() {
            self.sync_snapshots();
            self.status("Повтор действия");
        } else {
            self.status("Нечего повторять");
        }
    }

    // -----------------------------------------------------------------------
    // Транспорт
    // -----------------------------------------------------------------------

    fn toggle_play(&mut self) {
        if self.transport.state() == TransportState::Playing {
            self.transport.pause();
            self.status("Пауза");
            return;
        }
        let end = self.editor.project.end_frame();
        if end == 0 {
            self.status("Проект пуст — нечего воспроизводить");
            return;
        }
        if self.transport.position() >= end {
            self.transport.seek(0);
        }
        self.transport.play();
        self.status("Воспроизведение");
    }

    fn stop(&mut self) {
        self.transport.stop();
        self.status("Стоп");
    }

    fn seek(&mut self, frame: u64) {
        let end = self.editor.project.end_frame();
        self.transport.seek(frame.min(end));
    }

    // -----------------------------------------------------------------------
    // Работа с файлами
    // -----------------------------------------------------------------------

    fn default_export_path(&self) -> String {
        let name = &self.editor.project.name;
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == ' ' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{safe}.wav")
    }

    fn default_save_path(&self) -> String {
        let name = &self.editor.project.name;
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == ' ' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{safe}.nexora.json")
    }

    pub fn save_now(&mut self) {
        let Some(path) = self.project_path.clone() else {
            self.modal = Modal::Input {
                kind: InputKind::Save,
                title: "Сохранить проект".into(),
                value: self.default_save_path(),
            };
            return;
        };
        match self
            .editor
            .project
            .save_to(&path, self.transport.position())
        {
            Ok(()) => {
                self.editor.dirty = false;
                self.status(format!("Проект сохранён: {}", path.display()));
            }
            Err(e) => self.status(e.to_string()),
        }
    }

    pub fn open_path(&mut self, path: &str) -> bool {
        match Project::load_from(std::path::Path::new(path)) {
            Ok(loaded) => {
                self.modal = Modal::None;
                let playhead = loaded.playhead;
                self.editor = Editor::new(loaded.project);
                self.project_path = Some(PathBuf::from(path));
                self.selection = Selection::default();
                self.media = MediaStore::new();
                self.pending.clear();
                self.transport.seek(playhead);
                self.view_start = 0;
                // Перепроверка файлов и перекодирование для воспроизведения.
                let entries: Vec<(u64, PathBuf)> = self
                    .editor
                    .project
                    .media
                    .iter()
                    .map(|e| (e.id, e.path.clone()))
                    .collect();
                let rate = self.editor.project.sample_rate;
                for (id, p) in entries {
                    if !p.exists() {
                        self.media.set(id, MediaState::Missing { path: p.clone() });
                        continue;
                    }
                    self.media.set(id, MediaState::Loading { peaks: None });
                    self.pending.insert(
                        id,
                        PendingImport {
                            path: p.clone(),
                            track: None,
                            at: 0,
                            add_clip: false,
                        },
                    );
                    let _ = self.media_jobs.send(MediaJob {
                        id,
                        path: p,
                        project_rate: rate,
                    });
                }
                let name = self.editor.project.name.clone();
                let missing = self.media.problems().len();
                self.sync_snapshots();
                if missing > 0 {
                    self.status(format!(
                        "Проект открыт: {name}. Файлов не найдено: {missing} — замените их на диске и откройте снова"
                    ));
                } else {
                    self.status(format!("Проект открыт: {name}"));
                }
                true
            }
            Err(e) => {
                self.status(e.to_string());
                false
            }
        }
    }

    fn start_import(&mut self, path: String) {
        if path.trim().is_empty() {
            self.status("Укажите путь к аудиофайлу");
            return;
        }
        let id = {
            let p = &mut self.editor.project;
            let id = p.ids.media;
            p.ids.media += 1;
            id
        };
        self.media.set(id, MediaState::Loading { peaks: None });
        self.pending.insert(
            id,
            PendingImport {
                path: PathBuf::from(&path),
                track: self.selection.track,
                at: self.transport.position(),
                add_clip: true,
            },
        );
        let rate = self.editor.project.sample_rate;
        if self
            .media_jobs
            .send(MediaJob {
                id,
                path: PathBuf::from(&path),
                project_rate: rate,
            })
            .is_err()
        {
            self.status("Воркер импорта недоступен");
            return;
        }
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        self.progress = Some((format!("Импорт: {name}"), 0.0));
        self.status(format!("Импорт запущен: {name}"));
        self.modal = Modal::None;
    }

    fn export_submit(&mut self, path: String, format_idx: usize, overwrite: bool) {
        if path.trim().is_empty() {
            self.status("Укажите путь для экспорта");
            return;
        }
        let end = self.editor.project.end_frame();
        if end == 0 {
            self.status("Проект пуст — экспортировать нечего");
            return;
        }
        let target = PathBuf::from(&path);
        if target.exists() && !overwrite {
            self.modal = Modal::Confirm {
                title: "Файл существует".into(),
                message: format!("Файл уже существует: {path}\nПерезаписать его?"),
                action: ConfirmAction::ExportOverwrite {
                    path: path.clone(),
                    format_idx,
                },
                back: Box::new(Modal::Export { path, format_idx }),
            };
            return;
        }
        let opts = ExportOptions {
            format: EXPORT_FORMATS
                .get(format_idx)
                .copied()
                .unwrap_or(PcmFormat::Pcm16),
            sample_rate: self.editor.project.sample_rate,
            start_frame: 0,
            end_frame: end,
            overwrite: true,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let job = ExportJob {
            request: ExportRequest {
                project: self.editor.project.clone(),
                media: self.media.snapshot_buffers(),
                path: target,
                opts,
            },
            cancel: Arc::clone(&cancel),
        };
        if self.export_jobs.send(job).is_err() {
            self.status("Воркер экспорта недоступен");
            return;
        }
        self.export_cancel = Some(cancel);
        self.progress = Some(("Экспорт…".into(), 0.0));
        self.status(format!("Экспорт запущен: {path}"));
        self.modal = Modal::None;
    }

    // -----------------------------------------------------------------------
    // События воркеров (вызывается каждый кадр)
    // -----------------------------------------------------------------------

    pub fn poll_workers(&mut self) {
        while let Ok(ev) = self.media_events.try_recv() {
            self.on_media_event(ev);
        }
        while let Ok(ev) = self.export_events.try_recv() {
            self.on_export_event(ev);
        }
    }

    fn on_media_event(&mut self, ev: MediaEvent) {
        match ev {
            MediaEvent::Progress { id, phase } => {
                if self.progress.is_some() {
                    if let Some(pend) = self.pending.get(&id) {
                        let name = pend
                            .path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let frac = match phase {
                            crate::media::ImportPhase::Decoding(f) if !f.is_nan() => f,
                            crate::media::ImportPhase::Decoding(_) => 0.3,
                            crate::media::ImportPhase::Processing => 0.8,
                            crate::media::ImportPhase::SavingCache => 0.95,
                        };
                        self.progress = Some((format!("Импорт: {name}"), frac));
                    }
                }
            }
            MediaEvent::Peaks { id, peaks } => {
                self.media
                    .set(id, MediaState::Loading { peaks: Some(peaks) });
            }
            MediaEvent::Ready {
                id,
                info,
                buffer,
                peaks,
                warning,
                ..
            } => {
                let pending = self.pending.remove(&id);
                self.media.set(
                    id,
                    MediaState::Ready {
                        info: Arc::clone(&info),
                        buffer: Arc::clone(&buffer),
                        peaks: Arc::clone(&peaks),
                    },
                );
                match pending {
                    Some(pend) if pend.add_clip => {
                        self.add_imported_clip(id, &info, &buffer, &pend);
                    }
                    Some(pend) => {
                        // Переоткрытие проекта: обновляем запись без истории.
                        let _ = pend;
                        if let Some(e) = self.editor.project.media.iter_mut().find(|m| m.id == id) {
                            e.path = info.path.clone();
                            e.format = info.format.label().to_string();
                            e.sample_rate = info.sample_rate;
                            e.channels = info.channels;
                            e.source_frames = info.frames;
                            e.project_frames = buffer.frames;
                            e.file_size = info.file_size;
                            e.mtime = info.mtime;
                        }
                        self.sync_snapshots();
                    }
                    None => {}
                }
                let msg = warning.unwrap_or_else(|| {
                    format!(
                        "Импорт завершён: {} ({} кадров)",
                        info.path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        buffer.frames
                    )
                });
                self.progress = None;
                self.status(msg);
            }
            MediaEvent::Failed { id, message } => {
                self.pending.remove(&id);
                self.media.remove(id);
                self.progress = None;
                self.status(format!("Импорт не удался: {message}"));
            }
            MediaEvent::Missing { id, path } => {
                self.pending.remove(&id);
                self.media.set(id, MediaState::Missing { path });
                self.progress = None;
                self.status("Файл не найден — укажите существующий путь");
            }
        }
    }

    /// Новый клип из свежего импорта: запись медиа + клип одной операцией.
    fn add_imported_clip(
        &mut self,
        id: u64,
        info: &SourceInfo,
        buffer: &Arc<AudioBuffer>,
        pend: &PendingImport,
    ) {
        let entry = MediaEntry {
            id,
            path: info.path.clone(),
            format: info.format.label().to_string(),
            sample_rate: info.sample_rate,
            channels: info.channels,
            source_frames: info.frames,
            project_frames: buffer.frames,
            file_size: info.file_size,
            mtime: info.mtime,
        };
        // Целевая дорожка: выбранная либо первая (проект всегда содержит ≥1).
        let track_id = match pend.track {
            Some(t) if self.editor.project.track(t).is_some() => t,
            _ => self
                .editor
                .project
                .tracks
                .first()
                .map(|t| t.id)
                .unwrap_or(0),
        };
        if track_id == 0 {
            self.status("Нет дорожки для клипа");
            return;
        }
        let clip_id = self.editor.project.ids.clip;
        let at = pend.at;
        let len = buffer.frames;
        let ok = std::cell::Cell::new(false);
        self.edit(|p| {
            p.media.retain(|m| m.id != id);
            p.media.push(entry);
            p.ids.clip += 1;
            let track = p
                .track_mut(track_id)
                .ok_or(EditError::TrackNotFound(track_id))?;
            track.clips.push(Clip {
                id: clip_id,
                media_id: id,
                start: at,
                len,
                source_offset: 0,
                gain_db: 0.0,
                fade_in: 0,
                fade_out: 0,
            });
            track.clips.sort_by_key(|c| c.start);
            ok.set(true);
            Ok(())
        });
        if ok.get() {
            self.selection = Selection {
                track: Some(track_id),
                clip: Some(clip_id),
            };
        }
    }

    fn on_export_event(&mut self, ev: ExportEvent) {
        match ev {
            ExportEvent::Progress(p) => {
                if let Some(cur) = &mut self.progress {
                    cur.1 = p;
                }
            }
            ExportEvent::Done(stats) => {
                self.progress = None;
                self.export_cancel = None;
                self.status(format!(
                    "Экспорт завершён: {} кадров, {} Гц, {}",
                    stats.frames,
                    stats.sample_rate,
                    stats.format.label()
                ));
            }
            ExportEvent::Failed(msg) => {
                self.progress = None;
                self.export_cancel = None;
                self.status(format!("Экспорт не удался: {msg}"));
            }
            ExportEvent::Cancelled => {
                self.progress = None;
                self.export_cancel = None;
                self.status("Экспорт отменён");
            }
        }
    }

    // -----------------------------------------------------------------------
    // Раз в кадр
    // -----------------------------------------------------------------------

    /// Частота проекта (≥1) — для рендера и таймлинии.
    pub fn sample_rate(&self) -> u32 {
        self.editor.project.sample_rate.max(1)
    }

    pub fn tick(&mut self) {
        self.poll_workers();
        // Вспышка CLIP: ловим флаг лимитера и гасим за ~0.75 с.
        if self.meters.take_clipped() {
            self.clip_flash = 45;
        } else {
            self.clip_flash = self.clip_flash.saturating_sub(1);
        }
        // Прокрутка за курсором во время воспроизведения.
        if self.transport.state() == TransportState::Playing {
            let pos = self.transport.position();
            let rate = self.editor.project.sample_rate.max(1) as f64;
            let view_w_frames =
                ((self.window.0 - crate::gui::theme::HEADER_W) as f64 / self.px_per_sec) * rate;
            if pos as f64 >= self.view_start as f64 + view_w_frames * 0.8 {
                self.view_start = (pos as f64 - view_w_frames * 0.2).max(0.0) as u64;
            }
            if (pos as f64) < self.view_start as f64 {
                self.view_start = pos;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Ввод
    // -----------------------------------------------------------------------

    pub fn handle(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Key { key, ctrl, shift } => self.on_key(key, ctrl, shift),
            UiEvent::MouseDown { x, y, button } => self.on_mouse_down(x, y, button),
            UiEvent::MouseUp { x, y, button } => self.on_mouse_up(x, y, button),
            UiEvent::MouseMove { x, y } => self.on_mouse_move(x, y),
            UiEvent::Resize { w, h } => {
                self.window = (w.max(640), h.max(480));
            }
            UiEvent::Expose | UiEvent::CloseRequested => {
                if matches!(ev, UiEvent::CloseRequested) {
                    self.request_quit();
                }
            }
        }
    }

    fn request_quit(&mut self) {
        if self.editor.dirty {
            self.modal = Modal::Confirm {
                title: "Выход".into(),
                message: "Проект не сохранён.\nВыйти без сохранения?".into(),
                action: ConfirmAction::Quit,
                back: Box::new(Modal::None),
            };
        } else {
            self.quit = true;
        }
    }

    // ------------------------- клавиатура ----------------------------------

    fn on_key(&mut self, key: Key, ctrl: bool, shift: bool) {
        // Отмена экспорта по Escape.
        if key == Key::Escape {
            if let Some(cancel) = self.export_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
                self.status("Отмена экспорта…");
                return;
            }
        }

        if !matches!(self.modal, Modal::None) {
            self.modal_key(key, ctrl, shift);
            return;
        }

        let rate = self.editor.project.sample_rate.max(1) as u64;
        match key {
            Key::Space => self.toggle_play(),
            Key::Home => self.seek(0),
            Key::End => {
                let end = self.editor.project.end_frame();
                self.seek(end);
            }
            Key::Left => {
                let step = if shift { 1 } else { rate / 10 };
                let pos = self.transport.position();
                self.seek(pos.saturating_sub(step));
            }
            Key::Right => {
                let step = if shift { 1 } else { rate / 10 };
                let pos = self.transport.position();
                self.seek(pos.saturating_add(step));
            }
            Key::Up => self.select_track_delta(-1),
            Key::Down => self.select_track_delta(1),
            Key::PageUp => {
                self.px_per_sec = (self.px_per_sec * 2.0).min(2_000.0);
                self.status(format!("Масштаб: {} px/с", self.px_per_sec as u64));
            }
            Key::PageDown => {
                self.px_per_sec = (self.px_per_sec / 2.0).max(5.0);
                self.status(format!("Масштаб: {} px/с", self.px_per_sec as u64));
            }
            Key::Escape => {
                self.selection.clip = None;
                self.status("Выделение снято");
            }
            Key::Delete | Key::Backspace => self.delete_selected(),
            Key::Char(c) => self.on_char(c, ctrl, shift),
            _ => {}
        }
    }

    fn on_char(&mut self, c: char, ctrl: bool, shift: bool) {
        // Одна физическая клавиша: латиница И русская раскладка.
        let l = c.to_ascii_lowercase();
        if ctrl {
            match l {
                'i' | 'ш' => {
                    self.modal = Modal::Input {
                        kind: InputKind::Import,
                        title: "Импорт аудиофайла".into(),
                        value: String::new(),
                    };
                }
                'o' | 'щ' => {
                    self.modal = Modal::Input {
                        kind: InputKind::Open,
                        title: "Открыть проект".into(),
                        value: self
                            .project_path
                            .clone()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                    };
                }
                's' | 'ы' => self.save_now(),
                'e' | 'у' => {
                    self.modal = Modal::Export {
                        path: self.default_export_path(),
                        format_idx: 0,
                    };
                }
                'z' | 'я' => {
                    if shift {
                        self.redo();
                    } else {
                        self.undo();
                    }
                }
                'y' | 'н' => self.redo(),
                't' | 'е' => self.add_track(),
                _ => {}
            }
            return;
        }
        match l {
            '?' => self.modal = Modal::Help,
            's' | 'ы' => self.split_selected(),
            'd' | 'в' => self.duplicate_selected(),
            'm' | 'ь' => self.toggle_track_flag(|t| &mut t.mute),
            'l' | 'д' => self.toggle_track_flag(|t| &mut t.locked),
            '+' | '=' => self.bump_track_gain(1.0),
            '-' | '_' => self.bump_track_gain(-1.0),
            _ => {}
        }
    }

    fn modal_key(&mut self, key: Key, _ctrl: bool, _shift: bool) {
        let modal = self.modal.clone();
        match modal {
            Modal::None => unreachable!(),
            Modal::Help => {
                if matches!(key, Key::Return | Key::Escape | Key::Space) {
                    self.modal = Modal::None;
                } else {
                    self.modal = Modal::Help;
                }
            }
            Modal::Confirm {
                title,
                message,
                action,
                back,
            } => match key {
                Key::Return | Key::Char('y') | Key::Char('Y') | Key::Char('д') | Key::Char('Д') => {
                    match action {
                        ConfirmAction::ExportOverwrite { path, format_idx } => {
                            self.export_submit(path, format_idx, true)
                        }
                        ConfirmAction::Quit => self.quit = true,
                    }
                }
                Key::Escape | Key::Char('n') | Key::Char('N') | Key::Char('н') | Key::Char('Н') =>
                {
                    self.modal = *back;
                }
                _ => {
                    self.modal = Modal::Confirm {
                        title,
                        message,
                        action,
                        back,
                    };
                }
            },
            Modal::Input {
                kind,
                title,
                mut value,
            } => match key {
                Key::Escape => self.modal = Modal::None,
                Key::Backspace => {
                    value.pop();
                    self.modal = Modal::Input { kind, title, value };
                }
                Key::Return => match kind {
                    InputKind::Import => self.start_import(value),
                    InputKind::Open => {
                        self.open_path(&value);
                    }
                    InputKind::Save => {
                        if value.trim().is_empty() {
                            self.status("Укажите имя файла");
                            self.modal = Modal::Input { kind, title, value };
                        } else {
                            self.project_path = Some(PathBuf::from(&value));
                            self.modal = Modal::None;
                            self.save_now();
                        }
                    }
                },
                Key::Char(c) => {
                    value.push(c);
                    self.modal = Modal::Input { kind, title, value };
                }
                _ => self.modal = Modal::Input { kind, title, value },
            },
            Modal::Export {
                path: mut value,
                format_idx,
            } => match key {
                Key::Escape => self.modal = Modal::None,
                Key::Backspace => {
                    value.pop();
                    self.modal = Modal::Export {
                        path: value,
                        format_idx,
                    };
                }
                Key::Tab => {
                    let n = EXPORT_FORMATS.len();
                    self.modal = Modal::Export {
                        path: value,
                        format_idx: (format_idx + 1) % n,
                    };
                }
                Key::Return => {
                    let path = value;
                    self.export_submit(path, format_idx, false);
                }
                Key::Char(c) => {
                    value.push(c);
                    self.modal = Modal::Export {
                        path: value,
                        format_idx,
                    };
                }
                _ => {
                    self.modal = Modal::Export {
                        path: value,
                        format_idx,
                    }
                }
            },
        }
    }

    // ------------------------- мышь ----------------------------------------

    fn on_mouse_down(&mut self, x: i32, y: i32, button: u8) {
        if button != 1 {
            return;
        }
        self.mouse = (x, y);
        if !matches!(self.modal, Modal::None) {
            self.modal_click(x, y);
            return;
        }
        let layout = Layout::new(self.window.0, self.window.1);

        // Панель инструментов.
        for (rect, action) in layout.toolbar_buttons() {
            if rect.contains(x, y) {
                self.toolbar_action(action);
                return;
            }
        }
        // Линейка → перемотка.
        if layout.ruler().contains(x, y) {
            self.scrub = true;
            let f = layout.ruler_frame(
                x,
                self.view_start,
                self.px_per_sec,
                self.editor.project.sample_rate,
            );
            self.seek(f);
            return;
        }
        // Дорожки.
        if let Some(idx) = layout.track_index_at(y) {
            let idx = idx as usize;
            if idx >= self.editor.project.tracks.len() {
                return;
            }
            let header = layout.header(idx as i32);
            if header.contains(x, y) {
                // Кнопки M/S/L.
                for (rect, action) in layout.header_buttons(idx as i32) {
                    if rect.contains(x, y) {
                        let track_id = self.editor.project.tracks[idx].id;
                        self.selection.track = Some(track_id);
                        self.header_action(action, track_id);
                        return;
                    }
                }
                let track_id = self.editor.project.tracks[idx].id;
                self.selection.track = Some(track_id);
                self.status(format!(
                    "Выбрана дорожка: {}",
                    self.editor.project.tracks[idx].name
                ));
                return;
            }
            let lane = layout.lane(idx as i32);
            if lane.contains(x, y) {
                let track = &self.editor.project.tracks[idx];
                let frame = layout.ruler_frame(
                    x,
                    self.view_start,
                    self.px_per_sec,
                    self.editor.project.sample_rate,
                );
                let hit = track
                    .clips
                    .iter()
                    .find(|c| frame >= c.start && frame < c.start + c.len)
                    .map(|c| c.id);
                if let Some(clip_id) = hit {
                    let clip_start = track
                        .clips
                        .iter()
                        .find(|c| c.id == clip_id)
                        .map(|c| c.start)
                        .unwrap_or(0);
                    self.selection = Selection {
                        track: Some(track.id),
                        clip: Some(clip_id),
                    };
                    self.drag = Some(Drag {
                        clip_id,
                        track_id: track.id,
                        grab: frame as i64 - clip_start as i64,
                        delta: 0,
                    });
                    self.status("Клип выбран — перетащите для перемещения");
                } else {
                    self.selection.clip = None;
                }
            }
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        self.mouse = (x, y);
        let layout = Layout::new(self.window.0, self.window.1);
        let cur = layout.ruler_frame(
            x,
            self.view_start,
            self.px_per_sec,
            self.editor.project.sample_rate,
        ) as i64;
        if self.scrub {
            self.seek(cur as u64);
            return;
        }
        if let Some(drag) = &mut self.drag {
            let mut delta = cur - drag.grab;
            // Клип не может уйти левее нуля.
            if let Some(track) = self
                .editor
                .project
                .tracks
                .iter()
                .find(|t| t.id == drag.track_id)
            {
                if let Some(c) = track.clips.iter().find(|c| c.id == drag.clip_id) {
                    let min_delta = -(c.start as i64);
                    delta = delta.max(min_delta);
                }
            }
            drag.delta = delta;
        }
    }

    fn on_mouse_up(&mut self, x: i32, y: i32, button: u8) {
        if button != 1 {
            return;
        }
        self.scrub = false;
        if let Some(drag) = self.drag.take() {
            if drag.delta != 0 {
                let track_id = drag.track_id;
                let clip_id = drag.clip_id;
                // Новое начало = текущее + дельта (проверка внутри move_clip).
                let new_start = self
                    .editor
                    .project
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id)
                    .and_then(|t| t.clips.iter().find(|c| c.id == clip_id))
                    .map(|c| (c.start as i64 + drag.delta).max(0) as u64)
                    .unwrap_or(0);
                let start_before = self
                    .editor
                    .project
                    .tracks
                    .iter()
                    .find(|t| t.id == track_id)
                    .and_then(|t| t.clips.iter().find(|c| c.id == clip_id))
                    .map(|c| c.start);
                if start_before != Some(new_start) {
                    self.edit(move |p| move_clip(p, clip_id, track_id, new_start));
                    self.status("Клип перемещён");
                }
            }
        }
        let _ = (x, y);
    }

    // ------------------------- действия ------------------------------------

    fn toolbar_action(&mut self, action: ToolbarAction) {
        match action {
            ToolbarAction::Import => {
                self.modal = Modal::Input {
                    kind: InputKind::Import,
                    title: "Импорт аудиофайла".into(),
                    value: String::new(),
                }
            }
            ToolbarAction::Open => {
                self.modal = Modal::Input {
                    kind: InputKind::Open,
                    title: "Открыть проект".into(),
                    value: self
                        .project_path
                        .clone()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                }
            }
            ToolbarAction::Save => self.save_now(),
            ToolbarAction::Export => {
                self.modal = Modal::Export {
                    path: self.default_export_path(),
                    format_idx: 0,
                }
            }
            ToolbarAction::Play => self.toggle_play(),
            ToolbarAction::Stop => self.stop(),
            ToolbarAction::Undo => self.undo(),
            ToolbarAction::Redo => self.redo(),
            ToolbarAction::Help => self.modal = Modal::Help,
        }
    }

    fn modal_click(&mut self, x: i32, y: i32) {
        let modal = self.modal.clone();
        let panel = modal_panel(self.window);
        let labels = modal.button_labels();
        let rects = modal_button_rects(panel, labels.len());
        for (i, rect) in rects.iter().enumerate() {
            if rect.contains(x, y) {
                self.modal_button_click(i);
                return;
            }
        }
        // Клик по полю ввода — ничего (фокус всегда на нём), но клик по
        // «кнопке формата» в окне экспорта циклически меняет формат.
        if let Modal::Export { format_idx, .. } = &modal {
            let fmt_rect = export_format_rect(panel);
            if fmt_rect.contains(x, y) {
                let n = EXPORT_FORMATS.len();
                let next = (*format_idx + 1) % n;
                if let Modal::Export { path, .. } = &mut self.modal {
                    self.modal = Modal::Export {
                        path: path.clone(),
                        format_idx: next,
                    };
                }
            }
        }
    }

    fn modal_button_click(&mut self, index: usize) {
        // ОК/Да/Экспорт — последняя кнопка (Return), Отмена/Нет — Escape.
        let labels_len = self.modal.button_labels().len();
        let k = if labels_len > 0 && index + 1 == labels_len {
            Key::Return
        } else {
            Key::Escape
        };
        self.modal_key(k, false, false);
    }

    fn header_action(&mut self, action: crate::gui::layout::HeaderAction, track_id: u64) {
        use crate::gui::layout::HeaderAction;
        match action {
            HeaderAction::Mute => self.toggle_track_flag_with(track_id, |t| &mut t.mute),
            HeaderAction::Solo => self.toggle_track_flag_with(track_id, |t| &mut t.solo),
            HeaderAction::Lock => self.toggle_track_flag_with(track_id, |t| &mut t.locked),
        }
    }

    fn toggle_track_flag<F>(&mut self, field: F)
    where
        F: FnOnce(&mut crate::project::Track) -> &mut bool,
    {
        let Some(track_id) = self.selection.track else {
            self.status("Сначала выберите дорожку (клик по шапке или ↑/↓)");
            return;
        };
        self.toggle_track_flag_with(track_id, field);
    }

    fn toggle_track_flag_with<F>(&mut self, track_id: u64, field: F)
    where
        F: FnOnce(&mut crate::project::Track) -> &mut bool,
    {
        self.edit(move |p| {
            let t = p
                .track_mut(track_id)
                .ok_or(EditError::TrackNotFound(track_id))?;
            let f = field(t);
            *f = !*f;
            Ok(())
        });
    }

    fn bump_track_gain(&mut self, db: f32) {
        let Some(track_id) = self.selection.track else {
            self.status("Сначала выберите дорожку");
            return;
        };
        self.edit(move |p| {
            let t = p
                .track_mut(track_id)
                .ok_or(EditError::TrackNotFound(track_id))?;
            t.gain_db = (t.gain_db + db).clamp(-60.0, 24.0);
            Ok(())
        });
        if let Some(t) = self.editor.project.track(track_id) {
            let g = t.gain_db;
            self.status(format!("Громкость дорожки: {g:+.1} дБ"));
        }
    }

    fn select_track_delta(&mut self, delta: i64) {
        let n = self.editor.project.tracks.len() as i64;
        if n == 0 {
            return;
        }
        let cur = self
            .selection
            .track
            .and_then(|id| self.editor.project.tracks.iter().position(|t| t.id == id))
            .map(|i| i as i64)
            .unwrap_or(-1);
        let next = (cur + delta).clamp(0, n - 1);
        let track = &self.editor.project.tracks[next as usize];
        self.selection.track = Some(track.id);
        self.selection.clip = None;
        self.status(format!("Дорожка: {}", track.name));
    }

    fn delete_selected(&mut self) {
        let Some(clip_id) = self.selection.clip else {
            self.status("Нет выбранного клипа (клик по клипу, Del — удалить)");
            return;
        };
        let id = clip_id;
        self.edit(move |p| delete_clip(p, id));
        self.selection.clip = None;
    }

    fn split_selected(&mut self) {
        let Some(clip_id) = self.selection.clip else {
            self.status("Нет выбранного клипа (S — разрезать на курсоре)");
            return;
        };
        let at = self.transport.position();
        let id = clip_id;
        let right = std::cell::Cell::new(None::<u64>);
        let res = self.editor.apply(|p| {
            let r = split_clip(p, id, at)?;
            right.set(Some(r));
            Ok(())
        });
        match res {
            Ok(()) => {
                let r = right.get().unwrap_or(0);
                self.sync_snapshots();
                self.selection.clip = Some(id);
                self.status(format!("Разрезано, правая часть: клип #{r}"));
            }
            Err(e) => self.status(e.to_string()),
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(clip_id) = self.selection.clip else {
            self.status("Нет выбранного клипа (D — дублировать)");
            return;
        };
        let id = clip_id;
        let new_id = std::cell::Cell::new(None::<u64>);
        let res = self.editor.apply(|p| {
            let r = duplicate_clip(p, id)?;
            new_id.set(Some(r));
            Ok(())
        });
        match res {
            Ok(()) => {
                let r = new_id.get().unwrap_or(0);
                self.sync_snapshots();
                self.selection.clip = Some(r);
                self.status(format!("Дублировано: клип #{r}"));
            }
            Err(e) => self.status(e.to_string()),
        }
    }

    fn add_track(&mut self) {
        let name = format!("Дорожка {}", self.editor.project.tracks.len() + 1);
        self.edit(move |p| {
            p.add_track();
            if let Some(t) = p.tracks.last_mut() {
                t.name = name;
            }
            Ok(())
        });
        if let Some(t) = self.editor.project.tracks.last() {
            let id = t.id;
            self.selection.track = Some(id);
            self.selection.clip = None;
        }
    }

    /// Сколько дорожек помещается на экране.
    pub fn visible_tracks(&self) -> usize {
        let layout = Layout::new(self.window.0, self.window.1);
        layout.visible_tracks(self.editor.project.tracks.len())
    }
}

/// Прямоугольник «кнопки формата» в окне экспорта (общий с рендером).
pub fn export_format_rect(panel: Rect) -> Rect {
    Rect::new(panel.x + 16, panel.y + 142, 240, 26)
}
