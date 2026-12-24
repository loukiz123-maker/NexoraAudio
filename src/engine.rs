//! Единый микширующий движок.
//!
//! Принципы:
//! - один общий «тикающий» источник времени ([`Transport`]) и один поток
//!   воспроизведения: устройство вызывает [`PlaybackEngine::on_block`],
//!   который микширует все активные клипы за блок — «плееров на клип» нет;
//! - в аудиоколбэке нет блокирующих операций и аллокаций: снапшоты проекта и
//!   медиа приходят через неблокирующий `try_recv`, буферы предвыделены;
//! - микшер — чистая функция от (проект, медиа, позиция): тестируется без
//!   аудиоустройства и GUI;
//! - защита от клиппинга: мягкий ограничитель [`soft_clip`] (порог 0.95,
//!   ниже порога — бит-в-бит прозрачен) + индикатор перегрузки в [`Meters`].

use crate::device::AudioCallback;
use crate::media::AudioBuffer;
use crate::project::Project;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

/// Максимум дорожек с метром (индекс = позиция дорожки в снапшоте).
pub const MAX_METER_TRACKS: usize = 128;
/// Размер внутреннего блока микшера (защита от аллокаций в колбэке).
const MIX_BLOCK: usize = 4096;

/// ДБ → линейный коэффициент амплитуды.
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Мягкое ограничение: |x| ≤ 0.95 проходит бит-в-бит, выше — сглаживание
/// к ±1.0. Памятьно-нейтрально (детерминировано, без состояния).
pub fn soft_clip(x: f32) -> f32 {
    const T: f32 = 0.95;
    if x > T {
        T + (1.0 - T) * ((x - T) / (1.0 - T)).tanh()
    } else if x < -T {
        -T - (1.0 - T) * ((-x - T) / (1.0 - T)).tanh()
    } else {
        x
    }
}

// ---------------------------------------------------------------------------
// Микшер
// ---------------------------------------------------------------------------

/// Состояние микшера: предвыделенный scratch-буфер и результаты последнего
/// блока (пики дорожек/мастера, флаг клиппинга).
pub struct Mixer {
    scratch: Vec<f32>,
    peaks: Vec<f32>,
    master_peak: f32,
    clipped: bool,
}

impl Mixer {
    pub fn new() -> Mixer {
        Mixer {
            scratch: vec![0.0; MIX_BLOCK * 2],
            peaks: Vec::new(),
            master_peak: 0.0,
            clipped: false,
        }
    }

    /// Микширует `frames` кадров проекта, начиная с кадра `start`, в `out`
    /// (interleaved stereo, не меньше `frames * 2`). Обнуляет `out` сам.
    pub fn mix(
        &mut self,
        project: &Project,
        media: &HashMap<u64, Arc<AudioBuffer>>,
        start: u64,
        frames: usize,
        out: &mut [f32],
    ) {
        debug_assert!(out.len() >= frames * 2);
        self.peaks.clear();
        self.peaks.resize(project.tracks.len(), 0.0);
        self.master_peak = 0.0;
        self.clipped = false;

        let solo_active = project.tracks.iter().any(|t| t.solo);
        let mut pos = start;
        let mut done = 0usize;
        while done < frames {
            let b = MIX_BLOCK.min(frames - done);
            let out_blk = &mut out[done * 2..(done + b) * 2];
            out_blk.fill(0.0);

            for (ti, track) in project.tracks.iter().enumerate() {
                if track.mute || (solo_active && !track.solo) {
                    continue;
                }
                // Сумма клипов дорожки в scratch (затем — уровень дорожки).
                self.scratch[..b * 2].fill(0.0);
                for clip in &track.clips {
                    let Some(buf) = media.get(&clip.media_id) else {
                        continue; // медиа ещё не декодировано — тишина
                    };
                    let clip_end = clip.start.saturating_add(clip.len);
                    let ov_start = clip.start.max(pos);
                    let ov_end = clip_end.min(pos + b as u64);
                    if ov_start >= ov_end {
                        continue;
                    }
                    let g_clip = db_to_lin(clip.gain_db);
                    let t0 = ov_start - clip.start;
                    let t1 = ov_end - clip.start;
                    let base = (ov_start - pos) as usize;
                    for t in t0..t1 {
                        let src = clip.source_offset + t;
                        if src >= buf.frames {
                            continue;
                        }
                        let mut g = g_clip;
                        if clip.fade_in > 0 && t < clip.fade_in {
                            g *= t as f32 / clip.fade_in as f32;
                        }
                        if clip.fade_out > 0 && t + clip.fade_out >= clip.len {
                            g *= (clip.len - t) as f32 / clip.fade_out as f32;
                        }
                        let si = src as usize * 2;
                        let di = (base + (t - t0) as usize) * 2;
                        self.scratch[di] += buf.data[si] * g;
                        self.scratch[di + 1] += buf.data[si + 1] * g;
                    }
                }

                // Уровень дорожки + пик для метра (пост-фейдер).
                let tg = db_to_lin(track.gain_db);
                let mut tp = 0.0f32;
                for s in &mut self.scratch[..b * 2] {
                    *s *= tg;
                    let a = s.abs();
                    if a > tp {
                        tp = a;
                    }
                }
                if ti < self.peaks.len() && tp > self.peaks[ti] {
                    self.peaks[ti] = tp;
                }
                for (o, sc) in out_blk.iter_mut().zip(&self.scratch[..b * 2]) {
                    *o += *sc;
                }
            }

            // Мастер: пики, флаг перегрузки, мягкий лимитер.
            for s in out_blk.iter_mut() {
                let a = s.abs();
                if a > self.master_peak {
                    self.master_peak = a;
                }
                if a > 1.0 {
                    self.clipped = true;
                }
                *s = soft_clip(*s);
            }

            done += b;
            pos += b as u64;
        }
    }

    /// Пики последнего `mix` по дорожкам (пост-фейдер, без мьют).
    pub fn peaks(&self) -> &[f32] {
        &self.peaks
    }

    /// Пик мастера последнего `mix` (до ограничителя — видно перегрузку).
    pub fn master_peak(&self) -> f32 {
        self.master_peak
    }

    /// Был ли выход выше ±1.0 в последнем `mix`.
    pub fn clipped(&self) -> bool {
        self.clipped
    }
}

impl Default for Mixer {
    fn default() -> Self {
        Mixer::new()
    }
}

// ---------------------------------------------------------------------------
// Транспорт (общие часы)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TransportState {
    Stopped = 0,
    Playing = 1,
    Paused = 2,
}

/// Общие часы воспроизведения. Атомики: UI пишет команды, аудиопоток читает
/// и двигает позицию — без мьютексов.
#[derive(Debug)]
pub struct Transport {
    state: AtomicU8,
    position: AtomicU64,
    seek_to: AtomicI64,
}

impl Transport {
    pub fn new() -> Transport {
        Transport {
            state: AtomicU8::new(TransportState::Stopped as u8),
            position: AtomicU64::new(0),
            seek_to: AtomicI64::new(-1),
        }
    }

    pub fn state(&self) -> TransportState {
        match self.state.load(Ordering::SeqCst) {
            1 => TransportState::Playing,
            2 => TransportState::Paused,
            _ => TransportState::Stopped,
        }
    }

    pub fn position(&self) -> u64 {
        self.position.load(Ordering::SeqCst)
    }

    pub fn play(&self) {
        self.state
            .store(TransportState::Playing as u8, Ordering::SeqCst);
    }

    pub fn pause(&self) {
        self.state
            .store(TransportState::Paused as u8, Ordering::SeqCst);
    }

    /// Стоп: пауза + запрос перемотки в начало.
    pub fn stop(&self) {
        self.seek_to.store(0, Ordering::SeqCst);
        self.state
            .store(TransportState::Stopped as u8, Ordering::SeqCst);
    }

    /// Запрос перемотки (применяется аудиопотоком на следующем блоке).
    pub fn seek(&self, frame: u64) {
        // Позиция обновляется сразу (интерфейс), аудиопоток дополнительно
        // применит цель через take_seek (сброс SRC).
        self.position.store(frame, Ordering::SeqCst);
        self.seek_to.store(frame as i64, Ordering::SeqCst);
    }

    /// Аудиопоток: применить запрос перемотки; возвращает целевую позицию.
    pub(crate) fn take_seek(&self) -> Option<u64> {
        let s = self.seek_to.swap(-1, Ordering::SeqCst);
        if s >= 0 {
            Some(s as u64)
        } else {
            None
        }
    }

    pub(crate) fn store_position(&self, frame: u64) {
        self.position.store(frame, Ordering::SeqCst);
    }

    pub(crate) fn finish(&self) {
        self.state
            .store(TransportState::Stopped as u8, Ordering::SeqCst);
    }
}

impl Default for Transport {
    fn default() -> Self {
        Transport::new()
    }
}

// ---------------------------------------------------------------------------
// Метры (реальные значения из микшера)
// ---------------------------------------------------------------------------

/// Пики в виде битов f32 в атомиках: аудиопоток пишет, UI читает без локов.
#[derive(Debug)]
pub struct Meters {
    track: [AtomicU32; MAX_METER_TRACKS],
    master: AtomicU32,
    clipped: AtomicBool,
}

impl Meters {
    pub fn new() -> Meters {
        Meters {
            track: std::array::from_fn(|_| AtomicU32::new(0)),
            master: AtomicU32::new(0),
            clipped: AtomicBool::new(false),
        }
    }

    pub fn set_track_peak(&self, index: usize, peak: f32) {
        if index < MAX_METER_TRACKS {
            self.track[index].store(peak.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn track_peak(&self, index: usize) -> f32 {
        if index < MAX_METER_TRACKS {
            f32::from_bits(self.track[index].load(Ordering::Relaxed))
        } else {
            0.0
        }
    }

    pub fn set_master_peak(&self, peak: f32) {
        self.master.store(peak.to_bits(), Ordering::Relaxed);
    }

    pub fn master_peak(&self) -> f32 {
        f32::from_bits(self.master.load(Ordering::Relaxed))
    }

    pub fn mark_clipped(&self) {
        self.clipped.store(true, Ordering::Relaxed);
    }

    /// Сброс индикатора перегрузки (пользователь нажал «сбросить»).
    pub fn take_clipped(&self) -> bool {
        self.clipped.swap(false, Ordering::Relaxed)
    }

    pub fn is_clipped(&self) -> bool {
        self.clipped.load(Ordering::Relaxed)
    }

    /// Обнулить все метры (пауза/стоп).
    pub fn zero_all(&self) {
        for t in &self.track {
            t.store(0, Ordering::Relaxed);
        }
        self.master.store(0, Ordering::Relaxed);
    }
}

impl Default for Meters {
    fn default() -> Self {
        Meters::new()
    }
}

// ---------------------------------------------------------------------------
// Преобразование частоты (общее для воспроизведения и экспорта)
// ---------------------------------------------------------------------------

/// Линейный ресамплер «проектная частота → частота устройства/экспорта».
/// Работает подблоками в предвыделенном буфере: аллокаций нет.
pub struct SrcConverter {
    phase: f64,
    buf: Vec<f32>,
}

impl SrcConverter {
    pub fn new() -> SrcConverter {
        SrcConverter {
            phase: 0.0,
            buf: vec![0.0; MIX_BLOCK * 2 + 16],
        }
    }

    /// Сбрасывает фазу (после перемотки).
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// Генерирует `out.len()/2` выходных кадров из потока проектной частоты.
    /// `step` = project_rate / out_rate. `mix_at(pos, frames, buf)` обязан
    /// заполнить buf[0..frames*2] полностью. Возвращает число израсходованных
    /// кадров проекта (целая часть).
    pub fn pull(
        &mut self,
        pos: u64,
        out: &mut [f32],
        step: f64,
        mut mix_at: impl FnMut(u64, usize, &mut [f32]),
    ) -> u64 {
        let total = out.len() / 2;
        let mut cur = pos;
        let mut produced = 0usize;
        while produced < total {
            let remaining = total - produced;
            let max_in = self.buf.len() / 2;
            let max_out = (((max_in.saturating_sub(2)) as f64 - self.phase) / step)
                .floor()
                .max(1.0) as usize;
            let n = remaining.min(max_out);
            let last_t = self.phase + (n as f64 - 1.0) * step;
            let need = (last_t.ceil() as usize).saturating_add(2);
            mix_at(cur, need, &mut self.buf[..need * 2]);
            let dst = &mut out[produced * 2..(produced + n) * 2];
            for i in 0..n {
                let x = self.phase + i as f64 * step;
                let j = (x.floor() as usize).min(need.saturating_sub(2));
                let frac = (x - j as f64) as f32;
                let a = j * 2;
                let b = a + 2;
                dst[i * 2] = self.buf[a] + (self.buf[b] - self.buf[a]) * frac;
                dst[i * 2 + 1] = self.buf[a + 1] + (self.buf[b + 1] - self.buf[a + 1]) * frac;
            }
            let consumed = self.phase + n as f64 * step;
            self.phase = consumed.fract();
            cur += consumed.floor() as u64;
            produced += n;
        }
        cur - pos
    }
}

impl Default for SrcConverter {
    fn default() -> Self {
        SrcConverter::new()
    }
}

// ---------------------------------------------------------------------------
// Движок воспроизведения (вызывается из аудиоколбэка)
// ---------------------------------------------------------------------------

/// Сообщения снапшотов из UI-потока в аудиопоток (try_recv — неблокирующе).
pub enum Snapshot {
    Project(Arc<Project>),
    Media(Arc<HashMap<u64, Arc<AudioBuffer>>>),
}

/// Движок: микширует блок под блоке для устройства.
pub struct PlaybackEngine {
    mixer: Mixer,
    project: Arc<Project>,
    media: Arc<HashMap<u64, Arc<AudioBuffer>>>,
    transport: Arc<Transport>,
    meters: Arc<Meters>,
    rx: Receiver<Snapshot>,
    device_rate: u32,
    end_frame: u64,
    /// Преобразование частоты устройства (если частоты совпадают — не используется).
    src: SrcConverter,
}

impl PlaybackEngine {
    pub fn new(
        project: Arc<Project>,
        media: Arc<HashMap<u64, Arc<AudioBuffer>>>,
        transport: Arc<Transport>,
        meters: Arc<Meters>,
        rx: Receiver<Snapshot>,
        device_rate: u32,
    ) -> PlaybackEngine {
        let end_frame = project.end_frame();
        PlaybackEngine {
            mixer: Mixer::new(),
            project,
            media,
            transport,
            meters,
            rx,
            device_rate,
            end_frame,
            src: SrcConverter::new(),
        }
    }

    /// Неблокирующее принятие снапшотов (вызывается в начале блока).
    fn pump_snapshots(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Snapshot::Project(p) => {
                    self.end_frame = p.end_frame();
                    self.project = p;
                }
                Snapshot::Media(m) => self.media = m,
            }
        }
    }

    /// Один блок аудиовыхода. `out` — interleaved stereo, ≥ frames*2.
    /// Нет аллокаций и блокировок: только атомики, try_recv и предвыделенные
    /// буферы. Вызывается из колбэка устройства (или напрямую в тестах).
    pub fn on_block(&mut self, out: &mut [f32], frames: usize) {
        if frames == 0 {
            return;
        }
        self.pump_snapshots();

        // 1) Перемотка.
        if let Some(target) = self.transport.take_seek() {
            self.transport.store_position(target);
            self.src.reset();
        }

        // 2) Воспроизводим ли?
        let playing = self.transport.state() == TransportState::Playing;
        if !playing {
            out[..frames * 2].fill(0.0);
            self.meters.zero_all();
            return;
        }
        if self.end_frame == 0 {
            // Проект пуст — играть нечего.
            self.transport.finish();
            out[..frames * 2].fill(0.0);
            self.meters.zero_all();
            return;
        }

        let pos = self.transport.position();
        if pos >= self.end_frame {
            // Доиграло до конца: стоп на конце.
            self.transport.finish();
            out[..frames * 2].fill(0.0);
            self.meters.zero_all();
            return;
        }

        // 3) Микш + (при необходимости) преобразование частоты устройства.
        let proj_rate = self.project.sample_rate.max(1);
        if proj_rate == self.device_rate {
            self.mixer.mix(&self.project, &self.media, pos, frames, out);
            self.transport
                .store_position(pos.saturating_add(frames as u64));
        } else {
            // Преобразование частоты устройства через общий ресамплер.
            let step = proj_rate as f64 / self.device_rate as f64;
            let project = Arc::clone(&self.project);
            let media = Arc::clone(&self.media);
            let mixer = &mut self.mixer;
            let advance = self.src.pull(pos, out, step, |p, n, buf| {
                mixer.mix(&project, &media, p, n, buf);
            });
            self.transport.store_position(pos.saturating_add(advance));
        }

        // 4) Метры из реального микшера.
        self.publish_meters();
    }

    fn publish_meters(&mut self) {
        self.meters.set_master_peak(self.mixer.master_peak());
        if self.mixer.clipped() {
            self.meters.mark_clipped();
        }
        let peaks = self.mixer.peaks();
        for i in 0..MAX_METER_TRACKS {
            let v = peaks.get(i).copied().unwrap_or(0.0);
            self.meters.set_track_peak(i, v);
        }
    }

    /// Текущий снапшот проекта (для диагностики/тестов).
    pub fn project(&self) -> &Arc<Project> {
        &self.project
    }
}

impl AudioCallback for PlaybackEngine {
    fn on_block(&mut self, out: &mut [f32], frames: usize) {
        PlaybackEngine::on_block(self, out, frames);
    }
}
