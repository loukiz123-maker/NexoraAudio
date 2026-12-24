//! Экспорт проекта в WAV: полный или по диапазону, с прогрессом, отменой и
//! атомарной публикацией (временный файл → rename).
//!
//! Форматы: PCM 16/24/32 бит и IEEE float 32. Частота выхода может
//! отличаться от частоты проекта — применяется линейный ресамплер
//! [`SrcConverter`] (тот же, что при воспроизведении).

use crate::engine::{Mixer, SrcConverter};
use crate::media::AudioBuffer;
use crate::project::Project;
use std::collections::HashMap;
use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Формат сэмплов в выходном WAV.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmFormat {
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}

impl PcmFormat {
    pub fn bits(self) -> u16 {
        match self {
            PcmFormat::Pcm16 => 16,
            PcmFormat::Pcm24 => 24,
            PcmFormat::Pcm32 => 32,
            PcmFormat::Float32 => 32,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, PcmFormat::Float32)
    }

    pub fn label(self) -> &'static str {
        match self {
            PcmFormat::Pcm16 => "PCM 16 бит",
            PcmFormat::Pcm24 => "PCM 24 бита",
            PcmFormat::Pcm32 => "PCM 32 бита",
            PcmFormat::Float32 => "Float 32 бита",
        }
    }

    /// Байт на кадр (стерео считается отдельно — здесь на канал).
    pub fn bytes_per_sample(self) -> u32 {
        (self.bits() / 8) as u32
    }
}

/// Параметры экспорта.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub format: PcmFormat,
    /// Частота выходного файла (может отличаться от частоты проекта).
    pub sample_rate: u32,
    /// Диапазон в кадрах проекта: [start_frame, end_frame).
    pub start_frame: u64,
    pub end_frame: u64,
    /// Разрешить перезапись существующего файла.
    pub overwrite: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            format: PcmFormat::Pcm16,
            sample_rate: 48_000,
            start_frame: 0,
            end_frame: 0,
            overwrite: false,
        }
    }
}

#[derive(Debug)]
pub enum ExportError {
    /// Файл уже есть, а перезапись не подтверждена.
    TargetExists(PathBuf),
    InvalidRange {
        start: u64,
        end: u64,
    },
    /// Выходной файл превысил предел WAV (4 ГБ).
    TooLarge {
        bytes: u64,
    },
    Cancelled,
    Io {
        path: PathBuf,
        detail: String,
    },
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::TargetExists(p) => write!(
                f,
                "Файл уже существует: {} — подтвердите перезапись",
                p.display()
            ),
            ExportError::InvalidRange { start, end } => write!(
                f,
                "Недопустимый диапазон экспорта: начало {start} не меньше конца {end}"
            ),
            ExportError::TooLarge { bytes } => write!(
                f,
                "Файл получился бы слишком большим ({bytes} Б) — WAV ограничивается 4 ГБ"
            ),
            ExportError::Cancelled => write!(f, "Экспорт отменён"),
            ExportError::Io { path, detail } => {
                write!(f, "Ошибка экспорта {}: {detail}", path.display())
            }
        }
    }
}

impl std::error::Error for ExportError {}

/// Итоги экспорта (для строки состояния).
#[derive(Debug, Clone, Copy)]
pub struct ExportStats {
    pub frames: u64,
    pub bytes: u64,
    pub sample_rate: u32,
    pub format: PcmFormat,
}

const CHUNK_PROJECT: usize = 4096;

/// Полный запрос экспорта.
#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub project: Project,
    pub media: HashMap<u64, Arc<AudioBuffer>>,
    pub path: PathBuf,
    pub opts: ExportOptions,
}

/// Исполняет [`ExportRequest`]: валидация → запись во временный файл →
/// атомарная публикация.
pub fn export_wav_to(
    req: &ExportRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<ExportStats, ExportError> {
    let project = &req.project;
    let media = &req.media;
    let opts = &req.opts;
    let path = &req.path;

    let (start, end) = (opts.start_frame, opts.end_frame);
    if start >= end {
        return Err(ExportError::InvalidRange { start, end });
    }
    if opts.sample_rate < 8_000 || opts.sample_rate > 384_000 {
        return Err(ExportError::Io {
            path: path.clone(),
            detail: format!("недопустимая частота {} Гц", opts.sample_rate),
        });
    }

    if path.exists() && !opts.overwrite {
        return Err(ExportError::TargetExists(path.clone()));
    }

    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&dir).map_err(|e| ExportError::Io {
        path: path.clone(),
        detail: e.to_string(),
    })?;
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export.wav".to_string());
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));

    let result = render_to_tmp(project, media, opts, &tmp, cancel, progress);
    match result {
        Ok(stats) => {
            // Публикация: rename атомарен в пределах одного каталога.
            if let Err(e) = fs::rename(&tmp, path) {
                let _ = fs::remove_file(&tmp);
                return Err(ExportError::Io {
                    path: path.clone(),
                    detail: e.to_string(),
                });
            }
            Ok(stats)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn render_to_tmp(
    project: &Project,
    media: &HashMap<u64, Arc<AudioBuffer>>,
    opts: &ExportOptions,
    tmp: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<ExportStats, ExportError> {
    let start = opts.start_frame;
    let end = opts.end_frame;
    let range_proj = end - start;
    let proj_rate = project.sample_rate.max(1);
    let out_rate = opts.sample_rate;
    let channels: u16 = 2;

    // Оценка размера для предела 4 ГБ.
    let out_frames: u64 = if out_rate == proj_rate {
        range_proj
    } else {
        ((range_proj as u128 * out_rate as u128 + proj_rate as u128 / 2) / proj_rate as u128) as u64
    };
    let bytes_per_frame = opts.format.bytes_per_sample() * channels as u32;
    let total_bytes = 44 + out_frames * bytes_per_frame as u64;
    if total_bytes > u32::MAX as u64 {
        return Err(ExportError::TooLarge { bytes: total_bytes });
    }

    let mut f = fs::File::create(tmp).map_err(|e| ExportError::Io {
        path: tmp.to_path_buf(),
        detail: e.to_string(),
    })?;
    // Заглушка заголовка: заполним после рендера (data_len известен точно).
    write_placeholder_header(&mut f, opts, out_rate, channels, 0).map_err(|e| ExportError::Io {
        path: tmp.to_path_buf(),
        detail: e,
    })?;

    let mut mixer = Mixer::new();
    let mut src = SrcConverter::new();
    let mut proj_buf = vec![0f32; CHUNK_PROJECT * 2];
    let mut dev_buf = vec![0f32; CHUNK_PROJECT * 2];
    let mut sample_buf: Vec<u8> = Vec::with_capacity(CHUNK_PROJECT * 8);
    let mut written_frames: u64 = 0;
    let mut pos = start;

    while written_frames < out_frames {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }

        let (n_out, samples_src): (usize, &[f32]) = if out_rate == proj_rate {
            let n = (CHUNK_PROJECT as u64)
                .min(end - pos)
                .min(out_frames - written_frames) as usize;
            if n == 0 {
                break;
            }
            mixer.mix(project, media, pos, n, &mut proj_buf[..n * 2]);
            (n, &proj_buf[..n * 2])
        } else {
            let step = proj_rate as f64 / out_rate as f64;
            let want = (CHUNK_PROJECT).min((out_frames - written_frames) as usize);
            let dst = &mut dev_buf[..want * 2];
            let mixer_ref = &mut mixer;
            let project_ref = project;
            let media_ref = media;
            let end_clamped = end;
            let advance = src.pull(pos, dst, step, |p, n, buf| {
                // Микшируем только внутри диапазона [.., end); дальше — тишина.
                if p < end_clamped {
                    let m = (n as u64).min(end_clamped - p) as usize;
                    if m > 0 {
                        mixer_ref.mix(project_ref, media_ref, p, m, &mut buf[..m * 2]);
                    }
                    if m < n {
                        buf[m * 2..n * 2].fill(0.0);
                    }
                } else {
                    buf[..n * 2].fill(0.0);
                }
            });
            pos = pos.saturating_add(advance);
            (want, dst)
        };

        if n_out == 0 {
            break;
        }
        sample_buf.clear();
        encode_samples(samples_src, opts.format, &mut sample_buf);
        f.write_all(&sample_buf).map_err(|e| ExportError::Io {
            path: tmp.to_path_buf(),
            detail: e.to_string(),
        })?;
        written_frames += n_out as u64;
        if out_rate == proj_rate {
            pos = pos.saturating_add(n_out as u64);
        }
        progress(written_frames as f32 / out_frames as f32);
    }

    if written_frames == 0 {
        return Err(ExportError::InvalidRange { start, end });
    }

    // Дописываем настоящий заголовок с длиной данных.
    let data_len = written_frames * bytes_per_frame as u64;
    f.seek(SeekFrom::Start(0)).map_err(|e| ExportError::Io {
        path: tmp.to_path_buf(),
        detail: e.to_string(),
    })?;
    write_placeholder_header(&mut f, opts, out_rate, channels, data_len as u32).map_err(|e| {
        ExportError::Io {
            path: tmp.to_path_buf(),
            detail: e,
        }
    })?;
    f.sync_all().map_err(|e| ExportError::Io {
        path: tmp.to_path_buf(),
        detail: e.to_string(),
    })?;
    drop(f);

    // Реальный размер: RIFF(12) + fmt + fact(только float) + data(8 + данные).
    let header_len = if opts.format.is_float() { 58u64 } else { 44u64 };
    Ok(ExportStats {
        frames: written_frames,
        bytes: header_len + data_len,
        sample_rate: out_rate,
        format: opts.format,
    })
}

/// Кодирует f32 (stereo interleaved) в байты выбранного формата.
fn encode_samples(samples: &[f32], format: PcmFormat, out: &mut Vec<u8>) {
    match format {
        PcmFormat::Pcm16 => {
            out.reserve(samples.len() * 2);
            for &s in samples {
                let v = ((s.clamp(-1.0, 1.0) as f64) * 32767.0).round() as i32;
                out.extend_from_slice(&(v as i16).to_le_bytes());
            }
        }
        PcmFormat::Pcm24 => {
            out.reserve(samples.len() * 3);
            for &s in samples {
                let v = ((s.clamp(-1.0, 1.0) as f64) * 8_388_607.0).round() as i32;
                let b = v.to_le_bytes();
                out.extend_from_slice(&b[..3]);
            }
        }
        PcmFormat::Pcm32 => {
            out.reserve(samples.len() * 4);
            for &s in samples {
                let v = ((s.clamp(-1.0, 1.0) as f64) * 2_147_483_647.0).round() as i32;
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        PcmFormat::Float32 => {
            out.reserve(samples.len() * 4);
            for &s in samples {
                out.extend_from_slice(&s.to_le_bytes());
            }
        }
    }
}

/// WAV-заголовок: PCM → fmt(16), float → fmt(18) + fact.
fn write_placeholder_header(
    f: &mut fs::File,
    opts: &ExportOptions,
    sample_rate: u32,
    channels: u16,
    data_len: u32,
) -> Result<(), String> {
    let format = opts.format;
    let bits = format.bits();
    let byte_rate = sample_rate * channels as u32 * format.bytes_per_sample();
    let block_align = channels * (bits / 8);
    let is_float = format.is_float();
    let fmt_size: u32 = if is_float { 18 } else { 16 };
    let fact_len: u32 = if is_float { 12 } else { 0 }; // "fact" + size + frames
    let riff_size = 4 + (8 + fmt_size) + fact_len + (8 + data_len);

    let put = |f: &mut fs::File, b: &[u8]| -> Result<(), String> {
        f.write_all(b).map_err(|e| e.to_string())
    };
    put(f, b"RIFF")?;
    put(f, &riff_size.to_le_bytes())?;
    put(f, b"WAVE")?;
    put(f, b"fmt ")?;
    put(f, &fmt_size.to_le_bytes())?;
    let tag: u16 = if is_float { 3 } else { 1 };
    put(f, &tag.to_le_bytes())?;
    put(f, &channels.to_le_bytes())?;
    put(f, &sample_rate.to_le_bytes())?;
    put(f, &byte_rate.to_le_bytes())?;
    put(f, &block_align.to_le_bytes())?;
    put(f, &bits.to_le_bytes())?;
    if is_float {
        put(f, &0u16.to_le_bytes())?; // cbSize = 0
        put(f, b"fact")?;
        put(f, &4u32.to_le_bytes())?;
        // Для float fact хранит число кадров; при заглушке — 0, исправим ниже.
        let frames = data_len / (channels as u32 * format.bytes_per_sample());
        put(f, &frames.to_le_bytes())?;
    }
    put(f, b"data")?;
    put(f, &data_len.to_le_bytes())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Фоновый воркер экспорта
// ---------------------------------------------------------------------------

/// Задание воркера экспорта.
#[derive(Debug)]
pub struct ExportJob {
    pub request: ExportRequest,
    pub cancel: Arc<AtomicBool>,
}

/// События воркера экспорта для UI.
#[derive(Debug)]
pub enum ExportEvent {
    Progress(f32),
    Done(ExportStats),
    Failed(String),
    Cancelled,
}

/// Запускает воркер: последовательно выполняет задания экспорта.
pub fn spawn_export_worker(
    jobs_rx: std::sync::mpsc::Receiver<ExportJob>,
    events_tx: std::sync::mpsc::Sender<ExportEvent>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("nexora-export".into())
        .spawn(move || {
            while let Ok(job) = jobs_rx.recv() {
                let mut last = -1.0f32;
                let result = export_wav_to(&job.request, &job.cancel, &mut |p| {
                    if (p - last).abs() >= 0.01 || p == 1.0 {
                        last = p;
                        let _ = events_tx.send(ExportEvent::Progress(p));
                    }
                });
                match result {
                    Ok(stats) => {
                        let _ = events_tx.send(ExportEvent::Done(stats));
                    }
                    Err(ExportError::Cancelled) => {
                        let _ = events_tx.send(ExportEvent::Cancelled);
                    }
                    Err(e) => {
                        let _ = events_tx.send(ExportEvent::Failed(e.to_string()));
                    }
                }
            }
        })
        .expect("не удалось запустить воркер экспорта")
}
