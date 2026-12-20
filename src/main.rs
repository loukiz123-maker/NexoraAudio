use eframe::egui::{self, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WAVE_WIDTH: usize = 2048;
const WAVE_HEIGHT: usize = 256;
const WAVE_BYTES: usize = WAVE_WIDTH * WAVE_HEIGHT;
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEGMENTS: usize = 5_000;
const MAX_UNDO: usize = 50;
const TEAL: Color32 = Color32::from_rgb(62, 222, 203);
const BG: Color32 = Color32::from_rgb(14, 18, 27);
const PANEL: Color32 = Color32::from_rgb(23, 29, 41);
const MUTED: Color32 = Color32::from_rgb(145, 157, 176);

#[derive(Clone, Debug, PartialEq)]
struct Segment {
    start: f64,
    end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WaveColumn {
    amplitude: f32,
}

struct MediaInfo {
    path: PathBuf,
    duration: f64,
    sample_rate: u32,
    channels: u32,
    waveform: Vec<WaveColumn>,
}

#[derive(Clone, Copy, Debug)]
enum ExportFormat {
    Wav,
    Flac,
    Mp3,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    fn codec(self) -> &'static str {
        match self {
            Self::Wav => "pcm_s16le",
            Self::Flac => "flac",
            Self::Mp3 => "libmp3lame",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Mp3 => "MP3",
        }
    }
}

enum TaskMessage {
    Loaded {
        id: u64,
        result: Result<MediaInfo, String>,
    },
    ExportProgress {
        id: u64,
        fraction: f32,
    },
    ExportFinished {
        id: u64,
        result: Result<PathBuf, String>,
    },
}

struct Task {
    cancel: Arc<AtomicBool>,
    join: JoinHandle<()>,
}

struct AudioEditor {
    file: Option<PathBuf>,
    duration: f64,
    source_rate: u32,
    channels: u32,
    waveform: Vec<WaveColumn>,
    segments: Vec<Segment>,
    selection: Option<(f64, f64)>,
    drag_anchor: Option<f64>,
    playhead: f64,
    volume: f32,
    fade_in: f32,
    fade_out: f32,
    undo: Vec<Vec<Segment>>,
    playback: Option<Child>,
    playback_origin: f64,
    playback_segment_end: f64,
    playback_started: Option<Instant>,
    paused: bool,
    pending_seek: bool,
    seek_deadline: Option<Instant>,
    task_tx: Sender<TaskMessage>,
    task_rx: Receiver<TaskMessage>,
    tasks: Vec<Task>,
    next_task_id: u64,
    active_task_id: Option<u64>,
    busy: bool,
    progress: f32,
    status: String,
    error: String,
}

impl AudioEditor {
    fn new() -> Self {
        let (task_tx, task_rx) = mpsc::channel();
        let mut app = Self {
            file: None,
            duration: 0.0,
            source_rate: 0,
            channels: 0,
            waveform: Vec::new(),
            segments: Vec::new(),
            selection: None,
            drag_anchor: None,
            playhead: 0.0,
            volume: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
            undo: Vec::new(),
            playback: None,
            playback_origin: 0.0,
            playback_segment_end: 0.0,
            playback_started: None,
            paused: false,
            pending_seek: false,
            seek_deadline: None,
            task_tx,
            task_rx,
            tasks: Vec::new(),
            next_task_id: 1,
            active_task_id: None,
            busy: false,
            progress: 0.0,
            status: "Откройте аудиофайл или перетащите его в окно".into(),
            error: String::new(),
        };
        if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) {
            app.open_file(path);
        }
        app
    }

    fn total_duration(&self) -> f64 {
        timeline_duration(&self.segments)
    }

    fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Аудиофайлы",
                &["wav", "flac", "mp3", "ogg", "opus", "m4a", "aac", "aiff", "wma"],
            )
            .pick_file()
        {
            self.open_file(path);
        }
    }

    fn open_file(&mut self, path: PathBuf) {
        if !path.is_file() {
            self.error = "Выбранный путь не является файлом".into();
            return;
        }
        self.stop_playback();
        self.cancel_tasks();
        self.file = Some(path.clone());
        self.duration = 0.0;
        self.source_rate = 0;
        self.channels = 0;
        self.waveform.clear();
        self.segments.clear();
        self.selection = None;
        self.undo.clear();
        self.playhead = 0.0;
        self.fade_in = 0.0;
        self.fade_out = 0.0;
        self.busy = true;
        self.progress = 0.0;
        self.error.clear();
        self.status = "Читаю файл и строю обзорную волну… Исходник не изменяется".into();

        let id = self.next_task_id;
        self.next_task_id += 1;
        self.active_task_id = Some(id);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let tx = self.task_tx.clone();
        let join = thread::Builder::new()
            .name("nexora-audio-load".into())
            .spawn(move || {
                let result = load_media(path, &worker_cancel);
                let _ = tx.send(TaskMessage::Loaded { id, result });
            });
        match join {
            Ok(join) => self.tasks.push(Task { cancel, join }),
            Err(e) => {
                self.busy = false;
                self.active_task_id = None;
                self.error = format!("Не удалось запустить загрузку: {e}");
            }
        }
    }

    fn cancel_tasks(&mut self) {
        for task in &self.tasks {
            task.cancel.store(true, Ordering::Release);
        }
        self.active_task_id = None;
        self.busy = false;
    }

    fn clean_tasks(&mut self) {
        let mut index = 0;
        while index < self.tasks.len() {
            if self.tasks[index].join.is_finished() {
                let task = self.tasks.swap_remove(index);
                let _ = task.join.join();
            } else {
                index += 1;
            }
        }
    }

    fn poll_tasks(&mut self) {
        loop {
            match self.task_rx.try_recv() {
                Ok(TaskMessage::Loaded { id, result }) if self.active_task_id == Some(id) => {
                    self.busy = false;
                    self.active_task_id = None;
                    match result {
                        Ok(media) => {
                            self.file = Some(media.path.clone());
                            self.duration = media.duration;
                            self.source_rate = media.sample_rate;
                            self.channels = media.channels;
                            self.waveform = media.waveform;
                            self.segments = vec![Segment {
                                start: 0.0,
                                end: media.duration,
                            }];
                            self.playhead = 0.0;
                            self.status = "Файл готов. Изменения применяются только при экспорте".into();
                            self.error.clear();
                        }
                        Err(message) => {
                            self.file = None;
                            self.error = message;
                            self.status = "Не удалось открыть файл".into();
                        }
                    }
                }
                Ok(TaskMessage::ExportProgress { id, fraction })
                    if self.active_task_id == Some(id) =>
                {
                    self.progress = fraction.clamp(0.0, 1.0);
                }
                Ok(TaskMessage::ExportFinished { id, result })
                    if self.active_task_id == Some(id) =>
                {
                    self.busy = false;
                    self.active_task_id = None;
                    self.progress = 0.0;
                    match result {
                        Ok(path) => {
                            self.status = format!("Экспорт завершён: {}", path.display());
                            self.error.clear();
                        }
                        Err(message) => {
                            self.error = message;
                            self.status = "Экспорт не выполнен".into();
                        }
                    }
                }
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        self.clean_tasks();
    }

    fn push_undo(&mut self) {
        if self.undo.len() == MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(self.segments.clone());
    }

    fn undo_edit(&mut self) {
        if let Some(previous) = self.undo.pop() {
            self.segments = previous;
            self.selection = None;
            self.playhead = self.playhead.min(self.total_duration());
            self.restart_if_playing();
            self.status = "Последнее изменение отменено".into();
        }
    }

    fn trim_to_selection(&mut self) {
        let Some((start, end)) = self.valid_selection() else {
            self.error = "Сначала выделите участок волны".into();
            return;
        };
        let result = slice_segments(&self.segments, start, end);
        if result.is_empty() || result.len() > MAX_SEGMENTS {
            self.error = "Не удалось применить выделение: превышен лимит участков".into();
            return;
        }
        self.push_undo();
        self.segments = result;
        self.playhead = 0.0;
        self.selection = None;
        self.restart_if_playing();
        self.status = "Оставлен только выделенный участок. Исходный файл не изменён".into();
        self.error.clear();
    }

    fn delete_selection(&mut self) {
        let Some((start, end)) = self.valid_selection() else {
            self.error = "Сначала выделите участок волны".into();
            return;
        };
        let mut result = slice_segments(&self.segments, 0.0, start);
        result.extend(slice_segments(&self.segments, end, self.total_duration()));
        if result.len() > MAX_SEGMENTS {
            self.error = "Слишком много фрагментов для одной сессии редактирования".into();
            return;
        }
        self.push_undo();
        self.segments = result;
        self.playhead = start.min(self.total_duration());
        self.selection = None;
        self.restart_if_playing();
        self.status = "Выделенный участок удалён из проекта, исходник не изменён".into();
        self.error.clear();
    }

    fn valid_selection(&self) -> Option<(f64, f64)> {
        let (a, b) = self.selection?;
        let start = a.min(b).clamp(0.0, self.total_duration());
        let end = a.max(b).clamp(0.0, self.total_duration());
        (end - start >= 0.01).then_some((start, end))
    }

    fn play_or_pause(&mut self) {
        if let Some(child) = self.playback.as_mut() {
            let signal = if self.paused { libc::SIGCONT } else { libc::SIGSTOP };
            let sent = unsafe { libc::kill(child.id() as i32, signal) } == 0;
            if sent {
                if self.paused {
                    self.paused = false;
                    self.playback_started = Some(Instant::now());
                    self.status = "Воспроизведение".into();
                } else {
                    self.update_playhead_from_clock();
                    self.paused = true;
                    self.playback_started = None;
                    self.status = "Пауза".into();
                }
            } else {
                self.error = "Не удалось приостановить или продолжить ffplay".into();
            }
        } else {
            let at = if self.playhead >= self.total_duration() { 0.0 } else { self.playhead };
            self.start_playback_at(at);
        }
    }

    fn update_playhead_from_clock(&mut self) {
        if let Some(started) = self.playback_started {
            self.playhead = (self.playback_origin + started.elapsed().as_secs_f64())
                .min(self.playback_segment_end);
        }
    }

    fn start_playback_at(&mut self, position: f64) {
        self.stop_playback();
        let Some(path) = self.file.clone() else { return };
        let total = self.total_duration();
        if total <= 0.0 || self.segments.is_empty() {
            self.error = "В проекте нет аудио для воспроизведения".into();
            return;
        }
        let position = position.clamp(0.0, total);
        let mut timeline_start = 0.0;
        let mut selected = None;
        for (index, segment) in self.segments.iter().enumerate() {
            let end = timeline_start + (segment.end - segment.start);
            if position < end || index + 1 == self.segments.len() {
                selected = Some((index, timeline_start, end, segment.clone()));
                break;
            }
            timeline_start = end;
        }
        let Some((index, segment_start, segment_end, segment)) = selected else { return };
        let offset = (position - segment_start).max(0.0);
        let source_start = segment.start + offset;
        let remaining = (segment.end - source_start).max(0.01);
        let filter = playback_filter(
            self.volume,
            index == 0,
            index + 1 == self.segments.len(),
            position,
            segment_end,
            total,
            self.fade_in as f64,
            self.fade_out as f64,
        );
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("ffplay");
        command
            .args(["-nodisp", "-autoexit", "-loglevel", "error", "-ss"])
            .arg(format!("{source_start:.6}"))
            .arg("-i")
            .arg(&path)
            .args(["-t"])
            .arg(format!("{remaining:.6}"))
            .args(["-af", filter.as_str()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        match command.spawn() {
            Ok(child) => {
                self.playback = Some(child);
                self.playback_origin = position;
                self.playback_segment_end = segment_end;
                self.playback_started = Some(Instant::now());
                self.playhead = position;
                self.paused = false;
                self.pending_seek = false;
                self.status = "Воспроизведение".into();
                self.error.clear();
            }
            Err(e) => {
                self.playback = None;
                self.status = "Не удалось запустить воспроизведение".into();
                self.error = format!("Не найден ffplay или запуск завершился ошибкой: {e}");
            }
        }
    }

    fn stop_playback(&mut self) {
        if let Some(mut child) = self.playback.take() {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM); }
            let _ = child.kill();
            let _ = child.wait();
        }
        self.playback_started = None;
        self.paused = false;
        self.pending_seek = false;
        self.seek_deadline = None;
    }

    fn restart_if_playing(&mut self) {
        if self.playback.is_some() {
            let was_paused = self.paused;
            let at = self.playhead.min(self.total_duration());
            self.start_playback_at(at);
            if was_paused {
                if let Some(child) = self.playback.as_mut() {
                    unsafe { libc::kill(child.id() as i32, libc::SIGSTOP); }
                    self.paused = true;
                    self.playback_started = None;
                }
            }
        }
    }

    fn seek_to(&mut self, position: f64, immediate: bool) {
        self.playhead = position.clamp(0.0, self.total_duration());
        if self.playback.is_some() && self.paused {
            self.restart_if_playing();
        } else {
            self.pending_seek = self.playback.is_some();
            if self.pending_seek {
                self.seek_deadline = Some(if immediate {
                    Instant::now()
                } else {
                    Instant::now() + Duration::from_millis(140)
                });
            }
        }
    }

    fn poll_playback(&mut self) {
        if self.playback.is_none() { return; }
        if !self.paused && !self.pending_seek {
            self.update_playhead_from_clock();
        }
        let state = self.playback.as_mut().and_then(|child| child.try_wait().ok().flatten());
        if let Some(status) = state {
            self.playback = None;
            self.playback_started = None;
            if status.success() && !self.paused {
                self.playhead = self.playback_segment_end;
                if self.playhead + 0.01 < self.total_duration() {
                    self.start_playback_at(self.playhead);
                } else {
                    self.playhead = self.total_duration();
                    self.paused = false;
                    self.status = "Воспроизведение завершено".into();
                }
            } else if !status.success() {
                self.paused = false;
                self.status = "Воспроизведение остановлено".into();
                self.error = "ffplay завершился с ошибкой. Проверьте поддержку формата в FFmpeg".into();
            }
        }
        if self.pending_seek && self.seek_deadline.is_some_and(|at| Instant::now() >= at) {
            let was_playing = self.playback.is_some() && !self.paused;
            self.pending_seek = false;
            self.seek_deadline = None;
            if was_playing {
                self.start_playback_at(self.playhead);
            }
        }
    }

    fn export(&mut self, format: ExportFormat) {
        let Some(source) = self.file.clone() else { return };
        if self.segments.is_empty() {
            self.error = "Нельзя экспортировать пустой проект".into();
            return;
        }
        let mut dialog = rfd::FileDialog::new()
            .add_filter(format.label(), &[format.extension()])
            .set_file_name(format!("{}-edited.{}", file_stem(&source), format.extension()));
        if let Some(parent) = source.parent() { dialog = dialog.set_directory(parent); }
        let Some(mut target) = dialog.save_file() else { return };
        target.set_extension(format.extension());
        if same_path(&source, &target) {
            self.error = "Экспорт в исходный файл запрещён. Выберите другое имя".into();
            return;
        }
        self.cancel_tasks();
        self.busy = true;
        self.progress = 0.0;
        self.error.clear();
        self.status = format!("Экспортирую {} в фоне…", format.label());
        let id = self.next_task_id;
        self.next_task_id += 1;
        self.active_task_id = Some(id);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let tx = self.task_tx.clone();
        let segments = self.segments.clone();
        let volume = self.volume;
        let fade_in = self.fade_in as f64;
        let fade_out = self.fade_out as f64;
        let duration = self.total_duration();
        let join = thread::Builder::new()
            .name("nexora-audio-export".into())
            .spawn(move || {
                let result = export_audio(
                    &source, &target, format, &segments, volume, fade_in, fade_out, duration,
                    &worker_cancel, |fraction| { let _ = tx.send(TaskMessage::ExportProgress { id, fraction }); },
                );
                let _ = tx.send(TaskMessage::ExportFinished { id, result });
            });
        match join {
            Ok(join) => self.tasks.push(Task { cancel, join }),
            Err(e) => {
                self.busy = false;
                self.active_task_id = None;
                self.error = format!("Не удалось запустить экспорт: {e}");
            }
        }
    }

    fn open_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("📂  Открыть файл").clicked() { self.open_dialog(); }
            if self.busy && ui.button("Отменить операцию").clicked() {
                self.cancel_tasks();
                self.status = "Операция отменена; исходный файл не менялся".into();
            }
            ui.add_enabled_ui(!self.busy && self.file.is_some(), |ui| {
                if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("↶  Отменить")).clicked() { self.undo_edit(); }
                let has_selection = self.valid_selection().is_some();
                if ui.add_enabled(has_selection, egui::Button::new("Обрезать до выделения")).clicked() { self.trim_to_selection(); }
                if ui.add_enabled(has_selection, egui::Button::new("Удалить выделенное")).clicked() { self.delete_selection(); }
            });
            ui.separator();
            ui.label(RichText::new(&self.status).color(MUTED).size(12.0));
        });
        if self.busy {
            ui.add(egui::ProgressBar::new(self.progress).desired_width(ui.available_width()).show_percentage());
        }
        if !self.error.is_empty() {
            ui.label(RichText::new(&self.error).color(Color32::from_rgb(255, 126, 120)));
        }
    }

    fn file_info(&self, ui: &mut egui::Ui) {
        let Some(path) = &self.file else { return };
        ui.horizontal(|ui| {
            ui.label(RichText::new(path.file_name().unwrap_or_default().to_string_lossy()).strong().size(17.0));
            ui.label(RichText::new(format!("{}  ·  {} Гц  ·  {} канал(а)", format_time(self.duration), self.source_rate, self.channels)).color(MUTED));
        });
        ui.label(RichText::new(format!("Источник: {} — он не изменяется до экспорта", path.display())).color(MUTED).size(11.0));
    }

    fn waveform_ui(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().max(240.0);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 242.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 12.0, BG);
        let inner = rect.shrink2(Vec2::new(12.0, 18.0));
        let center_y = inner.center().y;
        painter.line_segment([Pos2::new(inner.left(), center_y), Pos2::new(inner.right(), center_y)], Stroke::new(1.0_f32, Color32::from_rgb(49, 61, 78)));

        let timeline_duration = self.total_duration();
        if timeline_duration > 0.0 && !self.waveform.is_empty() {
            let pixel_count = inner.width().floor().max(1.0) as usize;
            let mut segment_index = 0usize;
            let mut segment_timeline_start = 0.0;
            for pixel in 0..pixel_count {
                let t = ((pixel as f64 + 0.5) / pixel_count as f64) * timeline_duration;
                while segment_index + 1 < self.segments.len()
                    && t >= segment_timeline_start + self.segments[segment_index].end - self.segments[segment_index].start
                {
                    segment_timeline_start += self.segments[segment_index].end - self.segments[segment_index].start;
                    segment_index += 1;
                }
                let Some(segment) = self.segments.get(segment_index) else { break };
                let source_t = segment.start + (t - segment_timeline_start).clamp(0.0, segment.end - segment.start);
                let sample = ((source_t / self.duration.max(0.001)) * self.waveform.len() as f64)
                    .floor().clamp(0.0, self.waveform.len().saturating_sub(1) as f64) as usize;
                let amp = self.waveform[sample].amplitude.clamp(0.0, 1.0);
                let half = inner.height() * 0.45 * amp;
                let x = inner.left() + pixel as f32;
                painter.line_segment(
                    [Pos2::new(x, center_y - half), Pos2::new(x, center_y + half)],
                    Stroke::new(1.0_f32, TEAL),
                );
            }
            if let Some((a, b)) = self.valid_selection() {
                let start_x = inner.left() + (a / timeline_duration) as f32 * inner.width();
                let end_x = inner.left() + (b / timeline_duration) as f32 * inner.width();
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(start_x, inner.top()), Pos2::new(end_x, inner.bottom())),
                    0.0,
                    Color32::from_rgba_unmultiplied(130, 106, 255, 55),
                );
            }
            let cursor_x = inner.left() + (self.playhead / timeline_duration).clamp(0.0, 1.0) as f32 * inner.width();
            painter.line_segment([Pos2::new(cursor_x, inner.top()), Pos2::new(cursor_x, inner.bottom())], Stroke::new(2.0_f32, Color32::WHITE));
            for step in 0..=4 {
                let x = inner.left() + inner.width() * step as f32 / 4.0;
                let time = timeline_duration * step as f64 / 4.0;
                painter.text(
                    Pos2::new(x, rect.bottom() - 8.0),
                    egui::Align2::CENTER_BOTTOM,
                    format_time(time),
                    FontId::proportional(10.0),
                    MUTED,
                );
            }
            if response.drag_started() {
                if let Some(pos) = response.interact_pointer_pos() {
                    let t = pointer_time(pos, inner, timeline_duration);
                    self.drag_anchor = Some(t);
                    self.selection = Some((t, t));
                }
            }
            if response.dragged() {
                if let (Some(anchor), Some(pos)) = (self.drag_anchor, response.interact_pointer_pos()) {
                    let t = pointer_time(pos, inner, timeline_duration);
                    self.selection = Some((anchor.min(t), anchor.max(t)));
                }
            }
            if response.drag_stopped() {
                self.drag_anchor = None;
            }
            if response.clicked() {
                if let Some(pos) = response.interact_pointer_pos() {
                    self.selection = None;
                    self.seek_to(pointer_time(pos, inner, timeline_duration), true);
                }
            }
        } else if self.busy {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Строю обзорную волну…", FontId::proportional(15.0), MUTED);
        } else {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Перетащите аудиофайл сюда или нажмите «Открыть файл»", FontId::proportional(15.0), MUTED);
        }
    }

    fn transport_ui(&mut self, ui: &mut egui::Ui) {
        let total = self.total_duration();
        ui.horizontal(|ui| {
            if ui.add_enabled(self.playback.is_some(), egui::Button::new("⏹")).clicked() {
                self.stop_playback();
                self.playhead = 0.0;
                self.status = "Остановлено".into();
            }
            let play_label = if self.paused { "▶ Продолжить" } else if self.playback.is_some() { "Ⅱ Пауза" } else { "▶ Воспроизвести" };
            if ui.add_enabled(self.file.is_some() && !self.busy && total > 0.0, egui::Button::new(play_label)).clicked() {
                self.play_or_pause();
            }
            ui.label(format!("{} / {}", format_time(self.playhead), format_time(total)));
        });
        if total > 0.0 {
            let before = self.playhead;
            let response = ui.add(egui::Slider::new(&mut self.playhead, 0.0..=total).show_value(false));
            if response.changed() && (self.playhead - before).abs() > 0.0001 {
                self.seek_to(self.playhead, response.drag_stopped());
            }
        }
    }

    fn sound_controls(&mut self, ui: &mut egui::Ui) {
        let mut filter_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Громкость");
            let volume_response = ui.add(egui::Slider::new(&mut self.volume, 0.0..=2.0).show_value(true).suffix("×"));
            filter_changed |= volume_response.drag_stopped() || (volume_response.changed() && !volume_response.dragged());
            ui.separator();
            ui.label("Плавное появление");
            let max_fade = self.total_duration().min(10.0).max(0.01) as f32;
            let fade_in_response = ui.add(egui::Slider::new(&mut self.fade_in, 0.0..=max_fade).show_value(true).suffix(" с"));
            filter_changed |= fade_in_response.drag_stopped() || (fade_in_response.changed() && !fade_in_response.dragged());
            ui.label("Затухание");
            let fade_out_response = ui.add(egui::Slider::new(&mut self.fade_out, 0.0..=max_fade).show_value(true).suffix(" с"));
            filter_changed |= fade_out_response.drag_stopped() || (fade_out_response.changed() && !fade_out_response.dragged());
        });
        if filter_changed { self.restart_if_playing(); }
        ui.label(RichText::new("Громкость и fade применяются к предпрослушиванию и экспортированному файлу; исходник остаётся нетронутым.").color(MUTED).size(11.0));
    }

    fn export_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Экспортировать как").strong());
            for format in [ExportFormat::Wav, ExportFormat::Flac, ExportFormat::Mp3] {
                if ui.add_enabled(self.file.is_some() && !self.busy && !self.segments.is_empty(), egui::Button::new(format.label())).clicked() {
                    self.export(format);
                }
            }
            ui.label(RichText::new("MP3 появится, если FFmpeg собран с подходящим кодером.").color(MUTED).size(11.0));
        });
    }
}

impl eframe::App for AudioEditor {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_tasks();
        self.poll_playback();
        ctx.request_repaint_after(Duration::from_millis(if self.playback.is_some() || self.busy { 30 } else { 150 }));

        if let Some(path) = ctx.input(|input| input.raw.dropped_files.iter().find_map(|file| file.path.clone())) {
            self.open_file(path);
        }
        let undo_shortcut = ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::Z));
        let space_shortcut = ctx.input(|input| input.key_pressed(egui::Key::Space) && !input.modifiers.any());
        if undo_shortcut { self.undo_edit(); }
        if space_shortcut && !ctx.wants_keyboard_input() { self.play_or_pause(); }

        egui::TopBottomPanel::top("header").frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(18, 14))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("NexoraAudio").size(24.0).strong().color(TEAL));
                ui.label(RichText::new("редактор аудиозаписей").size(13.0).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Закрыть").clicked() { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
                });
            });
        });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(18)).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 11.0);
            self.open_controls(ui);
            ui.add_space(8.0);
            if self.file.is_some() { self.file_info(ui); }
            ui.add_space(4.0);
            self.waveform_ui(ui);
            ui.add_space(3.0);
            self.transport_ui(ui);
            ui.separator();
            self.sound_controls(ui);
            ui.separator();
            self.export_ui(ui);
            ui.add_space(4.0);
            ui.label(RichText::new("Перетащите файл в окно · выделите участок мышью · Ctrl+Z отменяет редактирование · пробел — воспроизведение/пауза").color(MUTED).size(11.0));
        });
    }
}

impl Drop for AudioEditor {
    fn drop(&mut self) {
        self.cancel_tasks();
        self.stop_playback();
        for task in self.tasks.drain(..) {
            task.cancel.store(true, Ordering::Release);
            let _ = task.join.join();
        }
    }
}

fn timeline_duration(segments: &[Segment]) -> f64 {
    segments.iter().map(|segment| (segment.end - segment.start).max(0.0)).sum()
}

fn slice_segments(segments: &[Segment], from: f64, to: f64) -> Vec<Segment> {
    let total = timeline_duration(segments);
    let start = from.min(to).clamp(0.0, total);
    let end = from.max(to).clamp(0.0, total);
    if end - start < 0.000_001 { return Vec::new(); }
    let mut cursor = 0.0;
    let mut result = Vec::new();
    for segment in segments {
        let len = (segment.end - segment.start).max(0.0);
        let overlap_start = start.max(cursor);
        let overlap_end = end.min(cursor + len);
        if overlap_end > overlap_start {
            result.push(Segment {
                start: segment.start + overlap_start - cursor,
                end: segment.start + overlap_end - cursor,
            });
        }
        cursor += len;
        if cursor >= end { break; }
    }
    result
}

fn filter_graph(segments: &[Segment], volume: f32, fade_in: f64, fade_out: f64) -> Result<String, String> {
    if segments.is_empty() { return Err("В проекте нет аудиофрагментов".into()); }
    if segments.len() > MAX_SEGMENTS { return Err("Слишком много фрагментов для экспорта".into()); }
    let mut graph = String::new();
    if segments.len() > 1 {
        graph.push_str(&format!("[0:a:0]asplit={}", segments.len()));
        for index in 0..segments.len() { graph.push_str(&format!("[s{index}]")); }
        graph.push(';');
    }
    for (index, segment) in segments.iter().enumerate() {
        if !segment.start.is_finite() || !segment.end.is_finite() || segment.start < 0.0 || segment.end <= segment.start {
            return Err("Внутренняя ошибка: некорректные границы аудиофрагмента".into());
        }
        let input = if segments.len() > 1 { format!("[s{index}]") } else { "[0:a:0]".into() };
        graph.push_str(&format!(
            "{input}atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS[a{index}];",
            segment.start, segment.end
        ));
    }
    for index in 0..segments.len() { graph.push_str(&format!("[a{index}]")); }
    graph.push_str(&format!("concat=n={}:v=0:a=1[joined];[joined]volume={:.5}", segments.len(), volume.clamp(0.0, 2.0)));
    let duration = timeline_duration(segments);
    let fade_in = fade_in.clamp(0.0, duration);
    let fade_out = fade_out.clamp(0.0, duration);
    if fade_in > 0.0 { graph.push_str(&format!(",afade=t=in:st=0:d={fade_in:.6}")); }
    if fade_out > 0.0 { graph.push_str(&format!(",afade=t=out:st={:.6}:d={fade_out:.6}", (duration - fade_out).max(0.0))); }
    graph.push_str("[out]");
    Ok(graph)
}

fn playback_filter(volume: f32, first: bool, last: bool, position: f64, segment_end: f64, duration: f64, fade_in: f64, fade_out: f64) -> String {
    let fade_in = fade_in.min(duration);
    let fade_out = fade_out.min(duration);
    let mut gain = volume.clamp(0.0, 2.0);
    let mut filters = Vec::new();
    if first && fade_in > 0.0 && position < fade_in {
        if position <= 0.01 {
            filters.push(format!("afade=t=in:st=0:d={fade_in:.6}"));
        } else {
            gain *= (position / fade_in).clamp(0.0, 1.0) as f32;
        }
    }
    let fade_start = duration - fade_out;
    if last && fade_out > 0.0 && segment_end > fade_start {
        let local_start = (fade_start - position).max(0.0);
        let fade_duration = if position > fade_start { (duration - position).max(0.01) } else { fade_out.min(segment_end - fade_start) };
        if position > fade_start { gain *= ((duration - position) / fade_out).clamp(0.0, 1.0) as f32; }
        filters.push(format!("afade=t=out:st={local_start:.6}:d={fade_duration:.6}"));
    }
    filters.insert(0, format!("volume={gain:.5}"));
    filters.join(",")
}

fn pointer_time(pos: Pos2, rect: Rect, duration: f64) -> f64 {
    (((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) as f64) * duration
}

fn format_time(seconds: f64) -> String {
    let whole = seconds.max(0.0).floor() as u64;
    format!("{:02}:{:02}.{:01}", whole / 60, whole % 60, ((seconds.max(0.0) * 10.0) as u64) % 10)
}

fn file_stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b { return true; }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn drain_reader<R: Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(limit.min(64 * 1024));
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let take = count.min(limit.saturating_sub(output.len()));
                output.extend_from_slice(&buffer[..take]);
            }
        }
    }
    output
}

fn capture_command(program: &str, args: &[String], cancel: &AtomicBool, limit: usize) -> Result<Vec<u8>, String> {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| format!("Не удалось запустить {program}: {e}"))?;
    let stdout = child.stdout.take().ok_or_else(|| format!("Не удалось прочитать {program}"))?;
    let stderr = child.stderr.take().ok_or_else(|| format!("Не удалось прочитать {program}"))?;
    let out_reader = thread::spawn(move || drain_reader(stdout, limit));
    let err_reader = thread::spawn(move || drain_reader(stderr, 64 * 1024));
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            kill_group(&mut child);
            let _ = out_reader.join();
            let _ = err_reader.join();
            return Err("Операция отменена".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                kill_group(&mut child);
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("Ошибка ожидания {program}: {e}"));
            }
        }
    };
    let output = out_reader.join().unwrap_or_default();
    let error = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).trim().to_owned();
    if status.success() { Ok(output) }
    else if error.is_empty() { Err(format!("{program} завершился с кодом {}", status.code().unwrap_or(-1))) }
    else { Err(error) }
}

fn kill_group(child: &mut Child) {
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
    let _ = child.kill();
    let _ = child.wait();
}

fn load_media(path: PathBuf, cancel: &AtomicBool) -> Result<MediaInfo, String> {
    let path_text = path.as_os_str().to_string_lossy().into_owned();
    let probe_args = vec![
        "-v".into(), "error".into(), "-select_streams".into(), "a:0".into(),
        "-show_entries".into(), "format=duration:stream=sample_rate,channels".into(),
        "-of".into(), "json".into(), path_text.clone(),
    ];
    let probe = capture_command("ffprobe", &probe_args, cancel, 64 * 1024)
        .map_err(|e| format!("Не удалось прочитать аудиофайл. Установите FFmpeg и проверьте формат: {e}"))?;
    let value: serde_json::Value = serde_json::from_slice(&probe).map_err(|e| format!("Некорректный ответ ffprobe: {e}"))?;
    let stream = value.get("streams").and_then(|v| v.as_array()).and_then(|v| v.first())
        .ok_or_else(|| "В файле не найдена аудиодорожка".to_owned())?;
    let duration = value.get("format").and_then(|v| v.get("duration")).and_then(|v| v.as_str())
        .and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0)
        .ok_or_else(|| "Не удалось определить длительность аудиофайла".to_owned())?;
    let sample_rate = stream.get("sample_rate").and_then(|v| v.as_str()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let channels = stream.get("channels").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if cancel.load(Ordering::Acquire) { return Err("Операция отменена".into()); }

    let graph = format!("[0:a:0]aformat=channel_layouts=mono,showwavespic=s={WAVE_WIDTH}x{WAVE_HEIGHT}:colors=white:scale=lin,format=gray[v]");
    let wave_args = vec![
        "-hide_banner".into(), "-v".into(), "error".into(), "-i".into(), path_text,
        "-filter_complex".into(), graph, "-map".into(), "[v]".into(), "-frames:v".into(), "1".into(),
        "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "gray".into(), "pipe:1".into(),
    ];
    let pixels = capture_command("ffmpeg", &wave_args, cancel, WAVE_BYTES + 1)
        .map_err(|e| format!("Не удалось построить волну FFmpeg: {e}"))?;
    if pixels.len() < WAVE_BYTES { return Err("FFmpeg вернул неполные данные волны".into()); }
    let mut waveform = Vec::with_capacity(WAVE_WIDTH);
    for x in 0..WAVE_WIDTH {
        let mut top = WAVE_HEIGHT;
        let mut bottom = 0usize;
        let mut found = false;
        for y in 0..WAVE_HEIGHT {
            if pixels[y * WAVE_WIDTH + x] > 10 {
                top = top.min(y);
                bottom = bottom.max(y);
                found = true;
            }
        }
        let amplitude = if found {
            ((WAVE_HEIGHT as f32 * 0.5 - top as f32).max(bottom as f32 - WAVE_HEIGHT as f32 * 0.5)
                / (WAVE_HEIGHT as f32 * 0.5)).clamp(0.0, 1.0)
        } else { 0.0_f32 };
        waveform.push(WaveColumn { amplitude });
    }
    Ok(MediaInfo { path, duration, sample_rate, channels, waveform })
}

fn export_audio<F>(
    source: &Path,
    target: &Path,
    format: ExportFormat,
    segments: &[Segment],
    volume: f32,
    fade_in: f64,
    fade_out: f64,
    duration: f64,
    cancel: &AtomicBool,
    mut report: F,
) -> Result<PathBuf, String>
where F: FnMut(f32) {
    if target.exists() { return Err("Файл с таким именем уже существует; выберите другое имя".into()); }
    if same_path(source, target) { return Err("Перезапись исходного файла запрещена".into()); }
    let codec = if matches!(format, ExportFormat::Mp3) { mp3_codec(cancel)? } else { format.codec().to_owned() };
    let graph = filter_graph(segments, volume, fade_in, fade_out)?;
    let staging = create_staging_path(target, format.extension())?;
    let args = vec![
        "-hide_banner".into(), "-v".into(), "error".into(), "-y".into(), "-i".into(), source.as_os_str().to_string_lossy().into_owned(),
        "-filter_complex".into(), graph, "-map".into(), "[out]".into(), "-c:a".into(), codec,
        "-progress".into(), "pipe:1".into(), staging.as_os_str().to_string_lossy().into_owned(),
    ];
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("ffmpeg");
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = fs::remove_file(&staging);
            return Err(format!("Не удалось запустить FFmpeg: {e}"));
        }
    };
    let stdout = child.stdout.take().ok_or_else(|| "Не удалось читать ход экспорта".to_owned())?;
    let stderr = child.stderr.take().ok_or_else(|| "Не удалось читать ошибки FFmpeg".to_owned())?;
    let latest_us = Arc::new(AtomicU64::new(0));
    let reader_value = latest_us.clone();
    let progress_reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().flatten() {
            if let Some(value) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<u64>().ok()) {
                reader_value.store(value, Ordering::Release);
            }
        }
    });
    let stderr_reader = thread::spawn(move || drain_reader(stderr, 64 * 1024));
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            kill_group(&mut child);
            let _ = progress_reader.join();
            let _ = stderr_reader.join();
            let _ = fs::remove_file(&staging);
            return Err("Экспорт отменён".into());
        }
        let fraction = latest_us.load(Ordering::Acquire) as f64 / (duration.max(0.001) * 1_000_000.0);
        report(fraction.clamp(0.0, 0.99) as f32);
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(80)),
            Err(e) => {
                kill_group(&mut child);
                let _ = progress_reader.join();
                let _ = stderr_reader.join();
                let _ = fs::remove_file(&staging);
                return Err(format!("Ошибка ожидания FFmpeg: {e}"));
            }
        }
    };
    let _ = progress_reader.join();
    let error = String::from_utf8_lossy(&stderr_reader.join().unwrap_or_default()).trim().to_owned();
    if status.success() {
        match fs::hard_link(&staging, target) {
            Ok(()) => {
                let _ = fs::remove_file(&staging);
                report(1.0);
                Ok(target.to_path_buf())
            }
            Err(e) => {
                let _ = fs::remove_file(&staging);
                if target.exists() { Err("Файл назначения появился во время экспорта; он не перезаписан".into()) }
                else { Err(format!("Не удалось безопасно опубликовать экспортированный файл: {e}")) }
            }
        }
    } else {
        let _ = fs::remove_file(&staging);
        if error.is_empty() { Err(format!("FFmpeg завершился с кодом {}", status.code().unwrap_or(-1))) }
        else { Err(format!("Экспорт FFmpeg: {error}")) }
    }
}

fn create_staging_path(target: &Path, extension: &str) -> Result<PathBuf, String> {
    let parent = target.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("Не удалось получить системное время: {e}"))?.as_nanos();
    for attempt in 0..16u8 {
        let path = parent.join(format!(".nexora-audio-{}-{nonce}-{attempt}.{extension}", std::process::id()));
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Не удалось подготовить временный файл рядом с экспортом: {e}")),
        }
    }
    Err("Не удалось создать уникальный временный файл экспорта".into())
}

fn mp3_codec(cancel: &AtomicBool) -> Result<String, String> {
    let output = capture_command("ffmpeg", &["-hide_banner".into(), "-encoders".into()], cancel, MAX_CAPTURE_BYTES)?;
    let listing = String::from_utf8_lossy(&output);
    if listing.lines().any(|line| line.split_whitespace().any(|token| token == "libmp3lame")) {
        Ok("libmp3lame".into())
    } else if listing.lines().any(|line| line.split_whitespace().any(|token| token == "libshine")) {
        Ok("libshine".into())
    } else {
        Err("В этой сборке FFmpeg нет MP3-кодера; попробуйте WAV или FLAC".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_segments() -> Vec<Segment> {
        vec![Segment { start: 0.0, end: 4.0 }, Segment { start: 8.0, end: 12.0 }]
    }

    #[test]
    fn duration_and_slice_map_timeline_to_original_source() {
        let segments = sample_segments();
        assert_eq!(timeline_duration(&segments), 8.0);
        assert_eq!(slice_segments(&segments, 2.0, 6.0), vec![
            Segment { start: 2.0, end: 4.0 }, Segment { start: 8.0, end: 10.0 },
        ]);
    }

    #[test]
    fn selected_range_can_trim_and_delete_across_existing_cuts() {
        let segments = sample_segments();
        assert_eq!(slice_segments(&segments, 1.0, 7.0), vec![
            Segment { start: 1.0, end: 4.0 }, Segment { start: 8.0, end: 11.0 },
        ]);
        let mut deleted = slice_segments(&segments, 0.0, 2.0);
        deleted.extend(slice_segments(&segments, 6.0, timeline_duration(&segments)));
        assert_eq!(deleted, vec![
            Segment { start: 0.0, end: 2.0 }, Segment { start: 10.0, end: 12.0 },
        ]);
    }

    #[test]
    fn export_filter_is_non_destructive_and_has_fades_and_volume() {
        let graph = filter_graph(&sample_segments(), 1.25, 0.5, 1.0).unwrap();
        assert!(graph.contains("asplit=2[s0][s1]"));
        assert!(graph.contains("atrim=start=0.000000:end=4.000000"));
        assert!(graph.contains("atrim=start=8.000000:end=12.000000"));
        assert!(graph.contains("volume=1.25000"));
        assert!(graph.contains("afade=t=in:st=0:d=0.500000"));
        assert!(graph.contains("afade=t=out:st=7.000000:d=1.000000"));
    }

    #[test]
    fn mp3_format_never_falls_back_to_a_different_or_fake_codec() {
        assert_eq!(ExportFormat::Wav.codec(), "pcm_s16le");
        assert_eq!(ExportFormat::Flac.codec(), "flac");
        assert_eq!(ExportFormat::Mp3.codec(), "libmp3lame");
    }

    #[test]
    fn real_short_audio_load_and_flac_export_when_ffmpeg_is_available() {
        if Command::new("ffmpeg").arg("-version").output().is_err() { return; }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("nexora-audio-test-{}-{nonce}", std::process::id()));
        if fs::create_dir_all(&root).is_err() { return; }
        let source = root.join("tone.wav");
        let target = root.join("tone-edited.flac");
        let generated = Command::new("ffmpeg").args([
            "-hide_banner", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=880:duration=0.25",
            "-c:a", "pcm_s16le", "-y",
        ]).arg(&source).output();
        assert!(generated.as_ref().is_ok_and(|result| result.status.success()));
        let cancel = AtomicBool::new(false);
        let original_bytes = fs::read(&source).unwrap();
        let media = load_media(source.clone(), &cancel).expect("short sine-wave WAV should open and draw");
        assert!((media.duration - 0.25).abs() < 0.03);
        assert_eq!(media.waveform.len(), WAVE_WIDTH);
        assert!(media.waveform.iter().any(|point| point.amplitude > 0.05));
        let result = export_audio(
            &source, &target, ExportFormat::Flac, &[
                Segment { start: 0.02, end: 0.10 }, Segment { start: 0.15, end: 0.22 },
            ],
            0.8, 0.01, 0.01, 0.15, &cancel, |_| {},
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(target.metadata().is_ok_and(|metadata| metadata.len() > 500));
        assert_eq!(fs::read(&source).unwrap(), original_bytes);
        let protected = root.join("keep.flac");
        fs::write(&protected, b"do not overwrite").unwrap();
        let denied = export_audio(
            &source, &protected, ExportFormat::Flac, &[Segment { start: 0.0, end: 0.2 }],
            1.0, 0.0, 0.0, 0.2, &cancel, |_| {},
        );
        assert!(denied.is_err());
        assert_eq!(fs::read(&protected).unwrap(), b"do not overwrite");
        let _ = fs::remove_dir_all(root);
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 820.0])
            .with_min_inner_size([760.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native("NexoraAudio", options, Box::new(|_cc| Ok(Box::new(AudioEditor::new()))))
}
