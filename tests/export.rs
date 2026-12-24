//! Тесты экспорта WAV: полный/диапазон, частоты, форматы, прогресс, отмена,
//! перезапись, атомарная публикация.

mod common;

use common::{read_wav, TempDir};
use nexoraaudio::engine::Transport;
use nexoraaudio::export::*;
use nexoraaudio::media::AudioBuffer;
use nexoraaudio::project::{Clip, MediaEntry, Project};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::Arc;

fn sine_buf(frames: u64, freq: f64, rate: u32) -> AudioBuffer {
    let mut data = Vec::with_capacity(frames as usize * 2);
    for i in 0..frames {
        let v =
            (0.5f64 * (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin()) as f32;
        data.push(v);
        data.push(v);
    }
    AudioBuffer {
        sample_rate: rate,
        channels: 2,
        frames,
        data,
    }
}

/// Проект 48 кГц с одним клипом [0, len) из синуса.
fn sine_project(len: u64, freq: f64) -> (Project, HashMap<u64, Arc<AudioBuffer>>) {
    let mut p = Project::new("Экспорт", 48_000);
    p.media.push(MediaEntry {
        id: 1,
        path: PathBuf::from("s.wav"),
        format: "WAV".into(),
        sample_rate: 48_000,
        channels: 2,
        source_frames: len,
        project_frames: len,
        file_size: 1,
        mtime: 0,
    });
    p.ids.clip = 10;
    p.tracks[0].clips.push(Clip {
        id: 10,
        media_id: 1,
        start: 0,
        len,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    let mut media = HashMap::new();
    media.insert(1, Arc::new(sine_buf(len, freq, 48_000)));
    (p, media)
}

fn request(
    p: Project,
    media: HashMap<u64, Arc<AudioBuffer>>,
    path: PathBuf,
    opts: ExportOptions,
) -> ExportRequest {
    ExportRequest {
        project: p,
        media,
        path,
        opts,
    }
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn export_full_pcm16_roundtrip() {
    let dir = TempDir::new("exp-full");
    let (p, media) = sine_project(48_000, 440.0);
    let target = dir.path().join("out.wav");
    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 48_000,
        start_frame: 0,
        end_frame: 48_000,
        overwrite: false,
    };
    let req = request(p, media, target.clone(), opts);
    let mut progress_values = Vec::new();
    let stats =
        export_wav_to(&req, &no_cancel(), &mut |p| progress_values.push(p)).expect("экспорт");

    assert_eq!(stats.frames, 48_000);
    assert_eq!(stats.sample_rate, 48_000);

    let wav = read_wav(&target);
    assert_eq!(wav.sample_rate, 48_000);
    assert_eq!(wav.channels, 2);
    assert_eq!(wav.bits, 16);
    assert!(!wav.is_float);
    assert_eq!(wav.frames(), 48_000);

    // Сэмплы совпадают с источником с точностью до квантования 16 бит.
    let out = wav.samples_f32();
    let src = sine_buf(48_000, 440.0, 48_000);
    let mut max_err = 0f32;
    for (a, b) in out.iter().zip(&src.data) {
        max_err = max_err.max((a - b).abs());
    }
    assert!(max_err < 1.0 / 10_000.0, "макс. ошибка {max_err}");

    // Прогресс: от 0 до 1, без скачков назад.
    assert!(progress_values.len() >= 2, "прогресс должен подаваться");
    assert!((progress_values[0] - 0.0).abs() < 1e-6 || progress_values[0] > 0.0);
    assert_eq!(*progress_values.last().unwrap(), 1.0);
    for w in progress_values.windows(2) {
        assert!(w[1] >= w[0], "прогресс монотонен: {w:?}");
    }
    assert!(
        !dir.path().join(".out.wav.tmp").exists(),
        "временных файлов нет"
    );
}

#[test]
fn export_range_slices_correctly() {
    let dir = TempDir::new("exp-range");
    let (p, media) = sine_project(48_000, 440.0);
    let target = dir.path().join("range.wav");
    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 48_000,
        start_frame: 24_000,
        end_frame: 36_000,
        overwrite: false,
    };
    let req = request(p, media, target.clone(), opts);
    let stats = export_wav_to(&req, &no_cancel(), &mut |_| {}).expect("экспорт");
    assert_eq!(stats.frames, 12_000);

    let wav = read_wav(&target);
    assert_eq!(wav.frames(), 12_000);
    let out = wav.samples_f32();
    let src = sine_buf(48_000, 440.0, 48_000);
    // Первый сэмпл диапазона = кадр 24000 источника.
    let expect = src.data[24_000 * 2];
    assert!(
        (out[0] - expect).abs() < 1.0 / 10_000.0,
        "начало диапазона: {} vs {expect}",
        out[0]
    );
    // Последний = кадр 35999.
    let expect_last = src.data[35_999 * 2];
    let last = out[(12_000 - 1) * 2];
    assert!((last - expect_last).abs() < 1.0 / 10_000.0);
}

#[test]
fn export_refuses_overwrite_without_confirmation() {
    let dir = TempDir::new("exp-over");
    let (p, media) = sine_project(4_800, 440.0);
    let target = dir.path().join("exists.wav");
    fs::write(&target, b"OLD-CONTENT").unwrap();

    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 48_000,
        start_frame: 0,
        end_frame: 4_800,
        overwrite: false,
    };
    let req = request(p.clone(), media.clone(), target.clone(), opts.clone());
    let err = export_wav_to(&req, &no_cancel(), &mut |_| {}).expect_err("отказ");
    assert!(matches!(err, ExportError::TargetExists(_)));
    assert!(err.to_string().contains("существует"), "{err}");
    assert_eq!(fs::read(&target).unwrap(), b"OLD-CONTENT", "файл не тронут");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(leftovers.len(), 1, "tmp-файлов быть не должно");

    // С подтверждением — перезаписывает.
    let mut opts2 = opts;
    opts2.overwrite = true;
    let req2 = request(p, media, target.clone(), opts2);
    export_wav_to(&req2, &no_cancel(), &mut |_| {}).expect("перезапись");
    let wav = read_wav(&target);
    assert_eq!(wav.frames(), 4_800, "теперь это настоящий WAV");
}

#[test]
fn export_cancel_leaves_no_files() {
    let dir = TempDir::new("exp-cancel");
    let (p, media) = sine_project(48_000, 440.0);
    let target = dir.path().join("cancel.wav");
    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 48_000,
        start_frame: 0,
        end_frame: 48_000,
        overwrite: false,
    };
    let req = request(p, media, target.clone(), opts);
    let cancel = AtomicBool::new(false);
    let err = export_wav_to(&req, &cancel, &mut |p| {
        if p > 0.0 {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    })
    .expect_err("отмена");
    assert!(matches!(err, ExportError::Cancelled));
    assert!(err.to_string().contains("отменён"), "{err}");
    assert!(!target.exists(), "целевой файл не создан");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert!(leftovers.is_empty(), "нет ни целевого, ни временного файла");
}

#[test]
fn export_at_44100_resamples() {
    let dir = TempDir::new("exp-441");
    let (p, media) = sine_project(48_000, 440.0);
    let target = dir.path().join("441.wav");
    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 44_100,
        start_frame: 0,
        end_frame: 48_000,
        overwrite: false,
    };
    let req = request(p, media, target.clone(), opts);
    let stats = export_wav_to(&req, &no_cancel(), &mut |_| {}).expect("экспорт");
    assert_eq!(stats.sample_rate, 44_100);

    let wav = read_wav(&target);
    assert_eq!(wav.sample_rate, 44_100);
    // секунда проекта → 44100 кадров (±1).
    assert!(
        (wav.frames() as i64 - 44_100).abs() <= 1,
        "кадров {}",
        wav.frames()
    );

    // Синус 440 Гц: ≈440 восходящих нулевых пересечений.
    let samples = wav.samples_f32();
    let mut crossings = 0u32;
    for w in samples.windows(2) {
        if w[0] <= 0.0 && w[1] > 0.0 {
            crossings += 1;
        }
    }
    assert!(
        (crossings as i64 - 440).abs() <= 6,
        "пересечений {crossings}"
    );
}

#[test]
fn export_all_pcm_formats() {
    let cases = [
        (PcmFormat::Pcm16, 16u16, false, 1.0 / 10_000.0f32),
        (PcmFormat::Pcm24, 24, false, 1.0 / 1_000_000.0),
        (PcmFormat::Pcm32, 32, false, 1.0 / 1_000_000.0),
        (PcmFormat::Float32, 32, true, 1.0 / 1_000_000.0),
    ];
    for (format, bits, is_float, tol) in cases {
        let dir = TempDir::new("exp-fmt");
        let (p, media) = sine_project(4_800, 220.0);
        let target = dir.path().join("f.wav");
        let opts = ExportOptions {
            format,
            sample_rate: 48_000,
            start_frame: 0,
            end_frame: 4_800,
            overwrite: false,
        };
        let req = request(p, media, target.clone(), opts);
        export_wav_to(&req, &no_cancel(), &mut |_| {}).unwrap_or_else(|e| {
            panic!("формат {}: {e}", format.label());
        });
        let wav = read_wav(&target);
        assert_eq!(wav.bits, bits, "битность {}", format.label());
        assert_eq!(wav.is_float, is_float, "тег {}", format.label());
        assert_eq!(wav.frames(), 4_800);

        let out = wav.samples_f32();
        let src = sine_buf(4_800, 220.0, 48_000);
        let mut max_err = 0f32;
        for (a, b) in out.iter().zip(&src.data) {
            max_err = max_err.max((a - b).abs());
        }
        assert!(max_err < tol, "{}: ошибка {max_err}", format.label());
    }
}

#[test]
fn export_invalid_range_rejected() {
    let dir = TempDir::new("exp-range-bad");
    let (p, media) = sine_project(4_800, 220.0);
    for (s, e) in [(100u64, 100u64), (200, 100)] {
        let opts = ExportOptions {
            format: PcmFormat::Pcm16,
            sample_rate: 48_000,
            start_frame: s,
            end_frame: e,
            overwrite: false,
        };
        let req = request(p.clone(), media.clone(), dir.path().join("x.wav"), opts);
        let err = export_wav_to(&req, &no_cancel(), &mut |_| {}).expect_err("ошибка диапазона");
        assert!(matches!(err, ExportError::InvalidRange { .. }));
    }
    assert!(
        fs::read_dir(dir.path()).unwrap().next().is_none(),
        "ничего не создано"
    );
}

#[test]
fn export_worker_delivers_events() {
    let dir = TempDir::new("exp-worker");
    let (p, media) = sine_project(48_000, 440.0);
    let target = dir.path().join("worker.wav");
    let opts = ExportOptions {
        format: PcmFormat::Pcm16,
        sample_rate: 48_000,
        start_frame: 0,
        end_frame: 48_000,
        overwrite: false,
    };
    let (jobs_tx, jobs_rx) = mpsc::channel::<ExportJob>();
    let (ev_tx, ev_rx) = mpsc::channel::<ExportEvent>();
    let handle = spawn_export_worker(jobs_rx, ev_tx);

    jobs_tx
        .send(ExportJob {
            request: request(p, media, target.clone(), opts),
            cancel: Arc::new(AtomicBool::new(false)),
        })
        .unwrap();

    let mut done = None;
    let mut saw_progress = false;
    for _ in 0..100 {
        match ev_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(ExportEvent::Progress(p)) => {
                saw_progress = true;
                assert!((0.0..=1.0).contains(&p));
            }
            Ok(ExportEvent::Done(stats)) => {
                done = Some(stats);
                break;
            }
            Ok(ExportEvent::Failed(m)) => panic!("ошибка воркера: {m}"),
            Ok(ExportEvent::Cancelled) => panic!("неожиданная отмена"),
            Err(_) => break,
        }
    }
    let stats = done.expect("событие Done");
    assert_eq!(stats.frames, 48_000);
    assert!(saw_progress, "прогресс должен передаваться");
    assert!(target.is_file());

    drop(jobs_tx);
    handle.join().expect("воркер завершается");
}

#[test]
fn stop_and_transport_helpers_compile_with_export() {
    // Небольшой смоук: транспорт не мешает экспорту (общие типы в проекте).
    let t = Transport::new();
    assert_eq!(t.state(), nexoraaudio::engine::TransportState::Stopped);
    assert_eq!(t.position(), 0);
}
