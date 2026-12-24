//! Тесты импорта: декодирование WAV/FLAC/MP3/OGG, ошибки, кэш, воркер.

mod common;

use common::*;
use nexoraaudio::decode::{sniff_format, AudioFormat, MediaError};
use nexoraaudio::media::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn import_generated_wav_44100_stereo() {
    let dir = TempDir::new("wav");
    let wav = dir.path().join("tone.wav");
    write_wav_i16(&wav, 44_100, 2, &sine_i16(440.0, 1.0, 44_100, 2, 0.5));

    let out =
        import_file(&wav, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {}).expect("импорт WAV");
    assert_eq!(out.info.format, AudioFormat::Wav);
    assert_eq!(out.info.sample_rate, 44_100);
    assert_eq!(out.info.channels, 2);
    assert!((out.info.duration_secs() - 1.0).abs() < 0.01);

    // Буфер проекта: 48 кГц, стерео, ~1 c.
    assert_eq!(out.buffer.sample_rate, PROJECT_SAMPLE_RATE);
    assert_eq!(out.buffer.channels, 2);
    let frames = out.buffer.frames;
    assert!(
        (frames as i64 - 48_000).abs() <= 1,
        "ожидалось ~48000 кадров, получено {frames}"
    );

    // Синус 440 Гц сохраняется: количество восходящих нулевых пересечений ≈ 440.
    let mut rising = 0u32;
    for f in 1..frames {
        let a = out.buffer.sample(f - 1, 0);
        let b = out.buffer.sample(f, 0);
        if a <= 0.0 && b > 0.0 {
            rising += 1;
        }
    }
    assert!(
        (rising as i64 - 440).abs() <= 3,
        "ноль-пересечений {rising}, ожидалось ~440"
    );

    // Пики непустые.
    assert!(out.peaks.buckets() > 100);
    let mut saw_pos = false;
    let mut saw_neg = false;
    for b in 0..out.peaks.buckets() {
        if out.peaks.max_at(b, 0) > 5000 {
            saw_pos = true;
        }
        if out.peaks.min_at(b, 0) < -5000 {
            saw_neg = true;
        }
    }
    assert!(
        saw_pos && saw_neg,
        "пики не содержат ни положительных, ни отрицательных значений"
    );
    assert!(!out.from_cache);
}

#[test]
fn import_mono_flac_upmixes_to_stereo() {
    let path = fixtures_dir().join("mono44k.flac");
    let out =
        import_file(&path, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {}).expect("импорт FLAC");
    assert_eq!(out.info.format, AudioFormat::Flac);
    assert_eq!(out.info.channels, 1, "исходник моно");
    assert_eq!(out.buffer.channels, 2, "буфер проекта стерео");
    assert!(out.buffer.frames > 0);
    // Моно продублировано: L == R.
    let f = out.buffer.frames / 2;
    assert_eq!(out.buffer.sample(f, 0), out.buffer.sample(f, 1));
    assert!(out.warning.is_none());
}

#[test]
fn import_mp3_fixture() {
    let path = fixtures_dir().join("meandr90.mp3");
    let out =
        import_file(&path, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {}).expect("импорт MP3");
    assert_eq!(out.info.format, AudioFormat::Mp3);
    assert!(
        out.buffer.frames > 1000,
        "слишком короткий mp3: {}",
        out.buffer.frames
    );
    assert_eq!(out.buffer.sample_rate, PROJECT_SAMPLE_RATE);
}

#[test]
fn import_ogg_vorbis_fixture() {
    let path = fixtures_dir().join("crowd.ogg");
    let out = import_file(&path, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {})
        .expect("импорт OGG Vorbis");
    assert_eq!(out.info.format, AudioFormat::OggVorbis);
    assert!(out.buffer.frames > 1000);
    assert_eq!(out.buffer.channels, 2);
}

#[test]
fn import_garbage_reports_useful_error() {
    let dir = TempDir::new("garbage");
    let p = dir.path().join("garbage.wav");
    std::fs::write(
        &p,
        b"this is definitely not audio data at all, just text padding...",
    )
    .unwrap();
    let err = import_file(&p, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {})
        .expect_err("ошибка ожидается");
    let msg = err.to_string();
    assert!(
        matches!(
            err,
            MediaError::Corrupt { .. } | MediaError::Unsupported { .. }
        ),
        "неожиданный тип ошибки: {err:?}"
    );
    assert!(
        msg.contains("garbage.wav"),
        "сообщение должно содержать путь: {msg}"
    );
    assert!(!msg.is_empty());
}

#[test]
fn import_missing_file_reports_not_found() {
    let err = import_file(
        Path::new("/nonexistent/dir/song.wav"),
        PROJECT_SAMPLE_RATE,
        &no_cancel(),
        &mut |_| {},
    )
    .expect_err("ошибка ожидается");
    assert!(matches!(err, MediaError::NotFound(_)));
    assert!(err.to_string().contains("не найден"));
}

#[test]
fn import_cancel_before_start() {
    let dir = TempDir::new("cancel");
    let wav = dir.path().join("t.wav");
    write_wav_i16(&wav, 48_000, 1, &sine_i16(100.0, 0.1, 48_000, 1, 0.4));
    let cancel = AtomicBool::new(true);
    let err =
        import_file(&wav, PROJECT_SAMPLE_RATE, &cancel, &mut |_| {}).expect_err("отмена ожидается");
    assert!(matches!(err, MediaError::Cancelled));
}

#[test]
fn waveform_cache_hit_on_second_import() {
    let dir = TempDir::new("cache");
    let wav = dir.path().join("c.wav");
    write_wav_i16(&wav, 48_000, 2, &sine_i16(220.0, 0.5, 48_000, 2, 0.6));

    let first =
        import_file(&wav, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {}).expect("первый импорт");
    assert!(!first.from_cache);
    assert!(
        waveform_cache_dir().exists(),
        "кэш-каталог должен быть создан"
    );

    let second =
        import_file(&wav, PROJECT_SAMPLE_RATE, &no_cancel(), &mut |_| {}).expect("второй импорт");
    assert!(second.from_cache, "второй импорт должен взять пики из кэша");
    assert_eq!(second.peaks.buckets(), first.peaks.buckets());
    assert_eq!(second.peaks.levels, first.peaks.levels);
}

#[test]
fn resample_upsampling_preserves_length_and_tone() {
    // 1 c 44100 → 48000: длина с точностью до 1 кадра.
    let src = sine_i16(440.0, 1.0, 44_100, 2, 0.5);
    let src: Vec<f32> = src.iter().map(|&s| s as f32 / 32768.0).collect();
    let out = resample_linear(&src, 2, 44_100, 48_000);
    assert_eq!(out.len() % 2, 0);
    let frames = out.len() / 2;
    assert!((frames as i64 - 48_000).abs() <= 1, "кадров {frames}");

    // Энергия сохраняется (±5%).
    let rms_in =
        (src.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / src.len() as f64).sqrt();
    let rms_out =
        (out.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / out.len() as f64).sqrt();
    assert!(
        (rms_out - rms_in).abs() / rms_in < 0.05,
        "RMS изменился: {rms_in} → {rms_out}"
    );
}

#[test]
fn resample_identity_when_rates_equal() {
    let data = vec![0.1f32, -0.2, 0.3, -0.4];
    let out = resample_linear(&data, 2, 48_000, 48_000);
    assert_eq!(out, data);
}

#[test]
fn channels_to_stereo_mapping() {
    // Моно → дублирование.
    let (st, warn) = channels_to_stereo(&[0.5, 0.25], 1).unwrap();
    assert_eq!(st, vec![0.5, 0.5, 0.25, 0.25]);
    assert!(warn.is_none());

    // Стерео → без изменений.
    let (st, warn) = channels_to_stereo(&[0.1, 0.2, 0.3, 0.4], 2).unwrap();
    assert_eq!(st, vec![0.1, 0.2, 0.3, 0.4]);
    assert!(warn.is_none());

    // 4 канала → первые два + предупреждение.
    let data = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    let (st, warn) = channels_to_stereo(&data, 4).unwrap();
    assert_eq!(st, vec![1.0, 2.0, 5.0, 6.0]);
    assert!(warn.unwrap().contains("4"));
}

#[test]
fn worker_delivers_ready_event() {
    let dir = TempDir::new("worker");
    let wav = dir.path().join("w.wav");
    write_wav_i16(&wav, 44_100, 1, &sine_i16(330.0, 0.2, 44_100, 1, 0.5));

    let (jobs_tx, jobs_rx) = mpsc::channel::<MediaJob>();
    let (ev_tx, ev_rx) = mpsc::channel::<MediaEvent>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let handle = spawn_media_worker(jobs_rx, ev_tx, Arc::clone(&shutdown));

    jobs_tx
        .send(MediaJob {
            id: 7,
            path: wav.clone(),
            project_rate: PROJECT_SAMPLE_RATE,
        })
        .unwrap();

    let mut ready = None;
    for _ in 0..60 {
        match ev_rx.recv_timeout(Duration::from_millis(500)) {
            Ok(MediaEvent::Ready {
                id, info, buffer, ..
            }) => {
                assert_eq!(id, 7);
                ready = Some((info, buffer));
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let (info, buffer) = ready.expect("должно прийти событие Ready");
    assert_eq!(info.sample_rate, 44_100);
    assert_eq!(buffer.sample_rate, PROJECT_SAMPLE_RATE);

    shutdown.store(true, Ordering::Relaxed);
    drop(jobs_tx);
    handle.join().expect("воркер должен завершиться");
}

#[test]
fn sniff_matches_fixture_files() {
    assert_eq!(
        sniff_format(&fixtures_dir().join("mono44k.flac")),
        AudioFormat::Flac
    );
    assert_eq!(
        sniff_format(&fixtures_dir().join("meandr90.mp3")),
        AudioFormat::Mp3
    );
    assert_eq!(
        sniff_format(&fixtures_dir().join("crowd.ogg")),
        AudioFormat::OggVorbis
    );
}

use std::path::Path;
