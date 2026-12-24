//! Импорт медиа: декодирование источника → приведение к стерео и частоте
//! проекта → пики волновой формы с дисковым кэшем; реестр состояний медиа.
//!
//! Всё выполняется в фоновом воркере (см. [`spawn_media_worker`]): UI-поток
//! получает события [`MediaEvent`] через канал и никогда не блокируется на
//! декодировании. Кэш пиков читается заранее, чтобы волновая форма
//! появилась на таймлайне до готовности аудиобуфера.

use crate::decode::{sniff_format, AudioFormat, Decoder, MediaError};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Частота проекта (MVP): всё в проекте хранится в 48 кГц, стерео.
pub const PROJECT_SAMPLE_RATE: u32 = 48_000;
/// Каналы проекта (шина микшера).
pub const PROJECT_CHANNELS: usize = 2;
/// Размер «пики» для кэша: кадров на колонку.
pub const PEAK_BUCKET: u32 = 256;

/// Информация об исходном файле (для панели «свойства источника»).
#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub path: PathBuf,
    /// Формат по сигнатуре файла.
    pub format: AudioFormat,
    /// Частота исходного файла (до приведения к частоте проекта).
    pub sample_rate: u32,
    /// Каналы исходного файла (1 = моно, 2 = стерео, >2 — используются первые два).
    pub channels: u32,
    /// Всего кадров в источнике (фактически прочитано).
    pub frames: u64,
    /// Размер файла в байтах.
    pub file_size: u64,
    /// mtime файла (секунды от Unix epoch) — часть ключа кэша.
    pub mtime: u64,
}

impl SourceInfo {
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.frames as f64 / self.sample_rate as f64
    }
}

/// Аудиобуфер проекта: interleaved f32, стерео, частота проекта.
#[derive(Debug, Clone)]
pub struct AudioBuffer {
    pub sample_rate: u32,
    pub channels: usize,
    pub frames: u64,
    pub data: Vec<f32>,
}

impl AudioBuffer {
    pub fn sample(&self, frame: u64, channel: usize) -> f32 {
        let i = (frame as usize).saturating_mul(self.channels) + channel;
        self.data.get(i).copied().unwrap_or(0.0)
    }

    /// Диапазон кадров, покрывающий буфер (для проверок в тестах).
    pub fn rms_all(&self) -> f64 {
        if self.data.is_empty() {
            return 0.0;
        }
        let sum: f64 = self.data.iter().map(|&s| (s as f64) * (s as f64)).sum();
        (sum / self.data.len() as f64).sqrt()
    }
}

/// Пики волновой формы: по паре (min, max) на бакет на канал.
#[derive(Debug, Clone)]
pub struct Peaks {
    /// Кадров на бакет.
    pub bucket: u32,
    /// Всего кадров в источнике (после приведения к частоте проекта).
    pub frames: u64,
    pub channels: usize,
    /// Интерлив: для бакета b и канала ch индексы (b*channels+ch)*2 и +1.
    pub levels: Vec<i16>,
}

impl Peaks {
    pub fn buckets(&self) -> usize {
        self.levels.len() / (self.channels * 2)
    }

    pub fn min_at(&self, bucket: usize, channel: usize) -> i16 {
        let i = (bucket * self.channels + channel) * 2;
        self.levels.get(i).copied().unwrap_or(0)
    }

    pub fn max_at(&self, bucket: usize, channel: usize) -> i16 {
        let i = (bucket * self.channels + channel) * 2 + 1;
        self.levels.get(i).copied().unwrap_or(0)
    }
}

/// Фазы прогресса импорта (для статуса в UI).
#[derive(Debug, Clone, Copy)]
pub enum ImportPhase {
    /// Чтение/декодирование; f32 в 0..=1 или NAN — определённая длина неизвестна.
    Decoding(f32),
    /// Приведение каналов/частоты и расчёт пиков.
    Processing,
    /// Запись кэша пиков.
    SavingCache,
}

/// Результат импорта одного файла.
#[derive(Debug)]
pub struct ImportOutcome {
    pub info: SourceInfo,
    pub buffer: AudioBuffer,
    pub peaks: Peaks,
    /// Пики взяты из дискового кэша (не пересчитывались).
    pub from_cache: bool,
    /// Предупреждение (например, «каналов больше двух — используются первые два»).
    pub warning: Option<String>,
}

// ---------------------------------------------------------------------------
// Импорт
// ---------------------------------------------------------------------------

/// Импортирует файл: декодирует целиком, приводит к стерео и частоте проекта,
/// считает (или читает из кэша) пики. Проверяет `cancel` на каждой порции.
pub fn import_file(
    path: &Path,
    project_rate: u32,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ImportPhase),
) -> Result<ImportOutcome, MediaError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(MediaError::Cancelled);
    }

    let meta = fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => MediaError::NotFound(path.to_path_buf()),
        std::io::ErrorKind::PermissionDenied => MediaError::AccessDenied(path.to_path_buf()),
        _ => MediaError::Io {
            path: path.to_path_buf(),
            detail: e.to_string(),
        },
    })?;
    let file_size = meta.len();
    let mtime = mtime_secs(&meta);
    let format = sniff_format(path);

    progress(ImportPhase::Decoding(f32::NAN));

    let mut dec = Decoder::open(path)?;
    let src_rate = dec.sample_rate;
    let src_ch = dec.channels as usize;
    let declared = dec.total_frames;

    // Кэш пиков: если валиден — пересчёт не нужен (кэш ключуется по
    // идентичности файла + частоте проекта + размеру бакета).
    let cached = if project_rate == PROJECT_SAMPLE_RATE {
        read_waveform_cache(path, file_size, mtime, project_rate, PEAK_BUCKET)
    } else {
        None
    };

    // Полное чтение в staging (исходные каналы, исходная частота, f32).
    let mut staging: Vec<f32> = Vec::new();
    if let Some(total) = declared {
        staging.reserve((total as usize).saturating_mul(src_ch));
    }
    let chunk_frames = 4096usize;
    let mut chunk = vec![0f32; chunk_frames * src_ch];
    let mut total_read: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(MediaError::Cancelled);
        }
        let got = dec.read(&mut chunk)?;
        if got == 0 {
            break;
        }
        staging.extend_from_slice(&chunk[..got * src_ch]);
        total_read += got as u64;
        if let Some(total) = declared {
            if total > 0 {
                progress(ImportPhase::Decoding(
                    (total_read as f32 / total as f32).min(1.0),
                ));
            }
        }
    }

    if total_read == 0 {
        return Err(MediaError::Corrupt {
            path: path.to_path_buf(),
            detail: "аудиокадры отсутствуют".into(),
        });
    }

    progress(ImportPhase::Processing);
    if cancel.load(Ordering::Relaxed) {
        return Err(MediaError::Cancelled);
    }

    // 1) Каналы → стерео.
    let (stereo, warning) = match channels_to_stereo(&staging, src_ch) {
        Ok(v) => v,
        Err(msg) => {
            return Err(MediaError::Corrupt {
                path: path.to_path_buf(),
                detail: msg,
            })
        }
    };

    // 2) Частота проекта.
    let data = resample_linear(&stereo, PROJECT_CHANNELS, src_rate, project_rate);
    let frames = (data.len() / PROJECT_CHANNELS) as u64;

    let info = SourceInfo {
        path: path.to_path_buf(),
        format,
        sample_rate: src_rate,
        channels: src_ch as u32,
        frames: total_read,
        file_size,
        mtime,
    };

    // 3) Пики: из кэша или расчёт.
    let (peaks, from_cache) = match cached {
        Some(p) if p.frames == frames && p.channels == PROJECT_CHANNELS => (p, true),
        _ => {
            let buffer_for_peaks = AudioBuffer {
                sample_rate: project_rate,
                channels: PROJECT_CHANNELS,
                frames,
                data: data.clone(),
            };
            let p = compute_peaks(&buffer_for_peaks, PEAK_BUCKET);
            progress(ImportPhase::SavingCache);
            let _ = write_waveform_cache(path, file_size, mtime, project_rate, PEAK_BUCKET, &p);
            (p, false)
        }
    };

    Ok(ImportOutcome {
        info,
        buffer: AudioBuffer {
            sample_rate: project_rate,
            channels: PROJECT_CHANNELS,
            frames,
            data,
        },
        peaks,
        from_cache,
        warning,
    })
}

fn mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Приводит interleaved-данные к стерео.
/// Возвращает (данные, предупреждение). >2 каналов: берутся первые два.
pub fn channels_to_stereo(
    src: &[f32],
    src_ch: usize,
) -> Result<(Vec<f32>, Option<String>), String> {
    match src_ch {
        0 => Err("ноль каналов в источнике".into()),
        1 => Ok((src.iter().flat_map(|&s| [s, s]).collect(), None)),
        2 => Ok((src.to_vec(), None)),
        n => {
            let frames = src.len() / n;
            let mut out = Vec::with_capacity(frames * 2);
            for f in 0..frames {
                out.push(src[f * n]);
                out.push(src[f * n + 1]);
            }
            Ok((
                out,
                Some(format!(
                    "В файле {n} каналов — используются первые два (стерео)."
                )),
            ))
        }
    }
}

/// Линейная интерполяция: `src` — interleaved с `channels` каналами,
/// частота `from` → `to`. Если частоты равны — копия.
pub fn resample_linear(src: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    if from == to || src.is_empty() {
        return src.to_vec();
    }
    let in_frames = src.len() / channels;
    // Округление вверх-вниз симметрично: out = round(in * to / from).
    let out_frames = ((in_frames as u64 * to as u64 + from as u64 / 2) / from as u64) as usize;
    if out_frames == 0 {
        return Vec::new();
    }
    let step = from as f64 / to as f64;
    let mut out = vec![0f32; out_frames * channels];
    let last = in_frames - 1;
    for i in 0..out_frames {
        let pos = i as f64 * step;
        let j = (pos.floor() as usize).min(last);
        let j2 = (j + 1).min(last);
        let frac = (pos - j as f64) as f32;
        for c in 0..channels {
            let a = src[j * channels + c];
            let b = src[j2 * channels + c];
            out[i * channels + c] = a + (b - a) * frac;
        }
    }
    out
}

/// Считает пики (min/max в i16) по бакетам.
pub fn compute_peaks(buffer: &AudioBuffer, bucket: u32) -> Peaks {
    let bucket = bucket.max(1) as usize;
    let frames = buffer.frames as usize;
    let ch = buffer.channels;
    let buckets = frames.div_ceil(bucket);
    let mut levels = vec![0i16; buckets * ch * 2];
    for b in 0..buckets {
        let start = b * bucket;
        let end = ((start + bucket).min(frames)) as u64;
        for c in 0..ch {
            let mut mn = f32::INFINITY;
            let mut mx = f32::NEG_INFINITY;
            for f in start as u64..end {
                let s = buffer.sample(f, c);
                if s < mn {
                    mn = s;
                }
                if s > mx {
                    mx = s;
                }
            }
            if !mn.is_finite() {
                mn = 0.0;
                mx = 0.0;
            }
            let i = (b * ch + c) * 2;
            levels[i] = (mn * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
            levels[i + 1] = (mx * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
    Peaks {
        bucket: bucket as u32,
        frames: buffer.frames,
        channels: ch,
        levels,
    }
}

// ---------------------------------------------------------------------------
// Дисковый кэш пиков
// ---------------------------------------------------------------------------

const CACHE_MAGIC: &[u8; 8] = b"NEXNWP01";

fn cache_key(path: &Path, size: u64, mtime: u64, rate: u32, bucket: u32) -> String {
    // FNV-1a 64 — без зависимостей, достаточно для имени кэш-файла.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(path.as_os_str().as_bytes());
    feed(&size.to_le_bytes());
    feed(&mtime.to_le_bytes());
    feed(&rate.to_le_bytes());
    feed(&bucket.to_le_bytes());
    feed(CACHE_MAGIC);
    format!("{h:016x}")
}

/// Каталог кэша: `$XDG_CACHE_HOME/nexoraaudio/waveforms` либо `~/.cache/...`.
pub fn waveform_cache_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("nexoraaudio").join("waveforms");
        }
    }
    if let Some(h) = std::env::var_os("HOME") {
        return PathBuf::from(h)
            .join(".cache")
            .join("nexoraaudio")
            .join("waveforms");
    }
    PathBuf::from("/tmp")
        .join("nexoraaudio-cache")
        .join("waveforms")
}

fn waveform_cache_file(path: &Path, size: u64, mtime: u64, rate: u32, bucket: u32) -> PathBuf {
    waveform_cache_dir().join(format!(
        "{}.nwp",
        cache_key(path, size, mtime, rate, bucket)
    ))
}

/// Читает кэш пиков; None — кэша нет, он битый или не подходит.
pub fn read_waveform_cache(
    path: &Path,
    size: u64,
    mtime: u64,
    rate: u32,
    bucket: u32,
) -> Option<Peaks> {
    let file = waveform_cache_file(path, size, mtime, rate, bucket);
    let mut f = fs::File::open(file).ok()?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).ok()?;
    if &head[0..8] != CACHE_MAGIC {
        return None;
    }
    let file_bucket = u32::from_le_bytes(head[8..12].try_into().ok()?);
    let channels = u32::from_le_bytes(head[12..16].try_into().ok()?);
    let frames = u64::from_le_bytes(head[16..24].try_into().ok()?);
    if channels == 0 || channels > 8 || file_bucket == 0 {
        return None;
    }
    let buckets = (frames as usize).div_ceil(file_bucket as usize);
    let mut levels = vec![0i16; buckets * channels as usize * 2];
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            levels.as_mut_ptr() as *mut u8,
            std::mem::size_of_val(&levels[..]),
        )
    };
    f.read_exact(bytes).ok()?;
    // Формат little-endian уже соответствует платформе (x86_64/arm64 LE);
    // для явности проверим, что буфер заполнен полностью (read_exact выше).
    Some(Peaks {
        bucket: file_bucket,
        frames,
        channels: channels as usize,
        levels,
    })
}

/// Атомарно записывает кэш (временный файл + rename). Ошибка не фатальна.
pub fn write_waveform_cache(
    path: &Path,
    size: u64,
    mtime: u64,
    rate: u32,
    bucket: u32,
    peaks: &Peaks,
) -> std::io::Result<()> {
    let dir = waveform_cache_dir();
    fs::create_dir_all(&dir)?;
    let target = waveform_cache_file(path, size, mtime, rate, bucket);
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        cache_key(path, size, mtime, rate, bucket),
        std::process::id()
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(CACHE_MAGIC)?;
        f.write_all(&peaks.bucket.to_le_bytes())?;
        f.write_all(&(peaks.channels as u32).to_le_bytes())?;
        f.write_all(&peaks.frames.to_le_bytes())?;
        let bytes = unsafe {
            std::slice::from_raw_parts(
                peaks.levels.as_ptr() as *const u8,
                std::mem::size_of_val(&peaks.levels[..]),
            )
        };
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &target)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Реестр медиа (состояния для UI) и фоновый воркер
// ---------------------------------------------------------------------------

/// Состояние одного файла медиа в проекте.
#[derive(Debug, Clone)]
pub enum MediaState {
    /// Декодируется; peaks — из кэша, если был (волна уже видна).
    Loading { peaks: Option<Arc<Peaks>> },
    /// Готов к воспроизведению.
    Ready {
        info: Arc<SourceInfo>,
        buffer: Arc<AudioBuffer>,
        peaks: Arc<Peaks>,
    },
    /// Ошибка (сообщение на русском).
    Failed { message: String },
    /// Файл отсутствует — нужна перелинковка.
    Missing { path: PathBuf },
}

/// Реестр состояний медиа проекта (поток UI).
#[derive(Default)]
pub struct MediaStore {
    states: HashMap<u64, MediaState>,
}

impl MediaStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, id: u64, state: MediaState) {
        self.states.insert(id, state);
    }

    pub fn get(&mut self, id: u64) -> Option<&MediaState> {
        self.states.get(&id)
    }

    pub fn remove(&mut self, id: u64) {
        self.states.remove(&id);
    }

    pub fn iter(&self) -> impl Iterator<Item = (u64, &MediaState)> {
        self.states.iter().map(|(&k, v)| (k, v))
    }

    /// id файлов, ожидающих перелинковки (Missing) или упавших с ошибкой.
    pub fn problems(&self) -> Vec<(u64, PathBuf, Option<String>)> {
        self.states
            .iter()
            .filter_map(|(&id, s)| match s {
                MediaState::Missing { path } => Some((id, path.clone(), None)),
                MediaState::Failed { message } => {
                    // Путь берём из... Failed хранит только сообщение; путь
                    // восстанавливается из проекта на стороне UI.
                    Some((id, PathBuf::new(), Some(message.clone())))
                }
                _ => None,
            })
            .collect()
    }

    /// Снимок готовых буферов для микширующего движка (Arc-клёны, без I/O).
    pub fn snapshot_buffers(&self) -> HashMap<u64, Arc<AudioBuffer>> {
        self.states
            .iter()
            .filter_map(|(&id, s)| match s {
                MediaState::Ready { buffer, .. } => Some((id, Arc::clone(buffer))),
                _ => None,
            })
            .collect()
    }

    /// Снимок пиков для отрисовки (id → peaks).
    pub fn snapshot_peaks(&self) -> HashMap<u64, Arc<Peaks>> {
        self.states
            .iter()
            .filter_map(|(&id, s)| match s {
                MediaState::Ready { peaks, .. } => Some((id, Arc::clone(peaks))),
                MediaState::Loading { peaks: Some(p) } => Some((id, Arc::clone(p))),
                _ => None,
            })
            .collect()
    }

    pub fn ready_count(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, MediaState::Ready { .. }))
            .count()
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

/// Задание фонового воркера: загрузить/импортировать файл.
#[derive(Debug)]
pub struct MediaJob {
    pub id: u64,
    pub path: PathBuf,
    pub project_rate: u32,
}

/// События воркера для UI-потока.
#[derive(Debug)]
pub enum MediaEvent {
    Progress {
        id: u64,
        phase: ImportPhase,
    },
    /// Пики из кэша — можно рисовать волну сразу.
    Peaks {
        id: u64,
        peaks: Arc<Peaks>,
    },
    Ready {
        id: u64,
        info: Arc<SourceInfo>,
        buffer: Arc<AudioBuffer>,
        peaks: Arc<Peaks>,
        from_cache: bool,
        warning: Option<String>,
    },
    Failed {
        id: u64,
        message: String,
    },
    Missing {
        id: u64,
        path: PathBuf,
    },
}

/// Запускает единственный фоновый воркер импорта: последовательно обрабатывает
/// задания, шлёт события в `events_tx`. Проверяет `shutdown` на каждой порции
/// декодирования, поэтому закрытие приложения не ждёт длинных файлов.
pub fn spawn_media_worker(
    jobs_rx: Receiver<MediaJob>,
    events_tx: Sender<MediaEvent>,
    shutdown: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("nexora-media".into())
        .spawn(move || {
            while let Ok(job) = jobs_rx.recv() {
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let MediaJob {
                    id,
                    path,
                    project_rate,
                } = job;

                // Быстрый пик из кэша — волна видна до конца декодирования.
                if let Ok(meta) = fs::metadata(&path) {
                    let size = meta.len();
                    let mtime = mtime_secs(&meta);
                    if project_rate == PROJECT_SAMPLE_RATE {
                        if let Some(peaks) =
                            read_waveform_cache(&path, size, mtime, project_rate, PEAK_BUCKET)
                        {
                            let _ = events_tx.send(MediaEvent::Peaks {
                                id,
                                peaks: Arc::new(peaks),
                            });
                        }
                    }
                }

                let mut last_sent: Option<(u8, i32)> = None;
                let result = import_file(&path, project_rate, &shutdown, &mut |phase| {
                    // Троттлинг: не более события на 1% прогресса.
                    let bucket = match phase {
                        ImportPhase::Decoding(p) => {
                            if p.is_nan() {
                                (0, 0)
                            } else {
                                (1u8, (p * 100.0) as i32)
                            }
                        }
                        ImportPhase::Processing => (2, 0),
                        ImportPhase::SavingCache => (3, 0),
                    };
                    if last_sent != Some(bucket) {
                        last_sent = Some(bucket);
                        let _ = events_tx.send(MediaEvent::Progress { id, phase });
                    }
                });

                match result {
                    Ok(out) => {
                        let _ = events_tx.send(MediaEvent::Ready {
                            id,
                            info: Arc::new(out.info),
                            buffer: Arc::new(out.buffer),
                            peaks: Arc::new(out.peaks),
                            from_cache: out.from_cache,
                            warning: out.warning,
                        });
                    }
                    Err(MediaError::Cancelled) => {
                        if shutdown.load(Ordering::Relaxed) {
                            break;
                        }
                    }
                    Err(MediaError::NotFound(p)) => {
                        let _ = events_tx.send(MediaEvent::Missing { id, path: p });
                    }
                    Err(e) => {
                        let _ = events_tx.send(MediaEvent::Failed {
                            id,
                            message: e.to_string(),
                        });
                    }
                }
            }
        })
        .expect("не удалось запустить воркер импорта")
}
