//! Тесты микширующего движка: уровни, мьют/соло, фейды, лимитер, метры,
//! транспорт, преобразование частоты устройства. Без аудиоустройства и GUI:
//! микшер вызывается напрямую.

use nexoraaudio::engine::*;
use nexoraaudio::media::AudioBuffer;
use nexoraaudio::project::{Clip, MediaEntry, Project};
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Arc;

/// Стерео-буфер с постоянным значением (DC) — удобно проверять уровни.
fn dc(frames: u64, value: f32) -> AudioBuffer {
    AudioBuffer {
        sample_rate: 48_000,
        channels: 2,
        frames,
        data: vec![value; frames as usize * 2],
    }
}

/// Стерео-синусоида f32.
fn sine(frames: u64, freq: f64, rate: u32) -> AudioBuffer {
    let mut data = Vec::with_capacity(frames as usize * 2);
    for i in 0..frames {
        let v = (2.0 * std::f64::consts::PI * freq * i as f64 / rate as f64).sin() as f32;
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

fn media_map(id: u64, buf: AudioBuffer) -> HashMap<u64, Arc<AudioBuffer>> {
    let mut m = HashMap::new();
    m.insert(id, Arc::new(buf));
    m
}

fn entry(id: u64, project_frames: u64) -> MediaEntry {
    MediaEntry {
        id,
        path: std::path::PathBuf::from(format!("m{id}.wav")),
        format: "WAV".into(),
        sample_rate: 48_000,
        channels: 2,
        source_frames: project_frames,
        project_frames,
        file_size: 1,
        mtime: 0,
    }
}

fn clip(id: u64, media_id: u64, start: u64, len: u64) -> Clip {
    Clip {
        id,
        media_id,
        start,
        len,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    }
}

/// Проект с одной дорожкой и одним клипом [0, len).
fn simple_project(len: u64) -> (Project, HashMap<u64, Arc<AudioBuffer>>) {
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, len));
    p.ids.clip = 10;
    p.tracks[0].clips.push(clip(10, 1, 0, len));
    let media = media_map(1, dc(len, 0.5));
    (p, media)
}

fn mix_one(
    p: &Project,
    media: &HashMap<u64, Arc<AudioBuffer>>,
    start: u64,
    frames: usize,
) -> (Vec<f32>, Vec<f32>) {
    let mut mixer = Mixer::new();
    let mut out = vec![0f32; frames * 2];
    mixer.mix(p, media, start, frames, &mut out);
    (out, mixer.peaks().to_vec())
}

// ---------------------------------------------------------------------------

#[test]
fn soft_clip_transparent_below_threshold() {
    for &x in &[0.0f32, 0.1, -0.1, 0.5, -0.95, 0.9499] {
        assert_eq!(soft_clip(x), x, "тихий сигнал не должен меняться: {x}");
    }
    // Ограничение: |out| < 1.0, монотонность, симметрия.
    let a = soft_clip(2.0);
    let b = soft_clip(50.0);
    assert!(a > 0.95 && a <= 1.0, "a={a}");
    assert!(b >= a && b <= 1.0, "b={b}");
    assert_eq!(soft_clip(-2.0), -a, "симметрия");
    assert!(soft_clip(0.96) > 0.95);
}

#[test]
fn mix_single_clip_passthrough_and_range() {
    let (p, media) = simple_project(100);
    let (out, _) = mix_one(&p, &media, 0, 200);
    // первые 100 кадров — 0.5, дальше тишина
    assert_eq!(out[0], 0.5);
    assert_eq!(out[99 * 2 + 1], 0.5);
    assert_eq!(out[100 * 2], 0.0);
    assert_eq!(out[199 * 2 + 1], 0.0);

    // старт в середине клипа
    let (out, _) = mix_one(&p, &media, 60, 80);
    assert_eq!(out[0], 0.5); // кадр 60 внутри
    assert_eq!(out[39 * 2], 0.5); // кадр 99 — последний клипа
    assert_eq!(out[40 * 2], 0.0); // кадр 100 — уже мимо
}

#[test]
fn clip_and_track_gain() {
    let (mut p, media) = simple_project(100);
    p.tracks[0].clips[0].gain_db = 20.0 * 0.5f32.log10(); // ×0.5
    let (out, _) = mix_one(&p, &media, 0, 10);
    assert!(
        (out[0] - 0.25).abs() < 1e-6,
        "ожидалось 0.25, получено {}",
        out[0]
    );

    // уровень дорожки -6.02 дБ → ещё ×0.5
    p.tracks[0].gain_db = 20.0 * 0.5f32.log10();
    let (out, peaks) = mix_one(&p, &media, 0, 10);
    assert!((out[0] - 0.125).abs() < 1e-5, "получено {}", out[0]);
    assert!(
        (peaks[0] - 0.125).abs() < 1e-5,
        "пик дорожки пост-фейдер: {}",
        peaks[0]
    );
}

#[test]
fn mute_solo_semantics() {
    // Две дорожки с DC 0.3 в одном диапазоне.
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, 100));
    p.ids.clip = 10;
    let t1 = p.add_track();
    p.tracks[0].clips.push(clip(10, 1, 0, 100));
    p.track_mut(t1).unwrap().clips.push(clip(11, 1, 0, 100));
    let media = media_map(1, dc(100, 0.3));

    // базово: 0.3 + 0.3 = 0.6
    let (out, _) = mix_one(&p, &media, 0, 4);
    assert!((out[0] - 0.6).abs() < 1e-6, "сумма: {}", out[0]);

    // мьют первой: только 0.3
    p.tracks[0].mute = true;
    let (out, peaks) = mix_one(&p, &media, 0, 4);
    assert!((out[0] - 0.3).abs() < 1e-6);
    assert_eq!(peaks[0], 0.0, "замьюченная дорожка не даёт пика");

    // соло второй: играет только вторая (0.3)
    p.tracks[0].mute = false;
    p.tracks[1].solo = true;
    let (out, _) = mix_one(&p, &media, 0, 4);
    assert!((out[0] - 0.3).abs() < 1e-6, "соло: {}", out[0]);

    // мьют побеждает соло: соло-дорожка замьючена → тишина
    p.tracks[1].mute = true;
    let (out, _) = mix_one(&p, &media, 0, 4);
    assert_eq!(out[0], 0.0, "mute важнее solo");
}

#[test]
fn fades_are_linear_ramps() {
    let (mut p, mut media) = simple_project(300);
    // 0.9 < порога лимитера (0.95): тракт прозрачен, видна сама огибающая.
    media.insert(1, Arc::new(dc(300, 0.9)));
    p.tracks[0].clips[0].fade_in = 100;
    p.tracks[0].clips[0].fade_out = 50;

    let (out, _) = mix_one(&p, &media, 0, 300);
    let at = |t: usize| out[t * 2];
    assert_eq!(at(0), 0.0, "начало fade-in — ноль");
    assert!((at(50) - 0.45).abs() < 1e-6, "середина fade-in: {}", at(50));
    assert_eq!(at(100), 0.9, "конец fade-in");
    assert_eq!(at(200), 0.9, "середина — без изменений");
    assert!(
        (at(275) - 0.45).abs() < 1e-6,
        "середина fade-out: {}",
        at(275)
    );
    assert!(at(299) < 0.045, "последний кадр близок к нулю: {}", at(299));
}

#[test]
fn overlapping_clips_sum_and_clip_flag() {
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, 100));
    p.ids.clip = 10;
    let t1 = p.add_track();
    p.tracks[0].clips.push(clip(10, 1, 0, 100));
    p.track_mut(t1).unwrap().clips.push(clip(11, 1, 0, 100));
    let media = media_map(1, dc(100, 0.8));

    let mut mixer = Mixer::new();
    let mut out = vec![0f32; 100 * 2];
    mixer.mix(&p, &media, 0, 100, &mut out);

    assert!(mixer.clipped(), "сумма 1.6 > 1.0 — флаг перегрузки");
    assert!(
        (mixer.master_peak() - 1.6).abs() < 1e-6,
        "пик до лимитера: {}",
        mixer.master_peak()
    );
    assert!(
        out[0] <= 1.0 && out[0] > 0.95,
        "выход ограничен: {}",
        out[0]
    );
    assert!(out[0] > 0.99, "мягкий лимитер почти у потолка: {}", out[0]);
}

#[test]
fn missing_media_yields_silence_not_panic() {
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, 100));
    p.ids.clip = 10;
    p.tracks[0].clips.push(clip(10, 42, 0, 100)); // медиа 42 не загружено
    let empty = HashMap::new();
    let (out, peaks) = mix_one(&p, &empty, 0, 50);
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(peaks[0], 0.0);
}

// ---------------------------------------------------------------------------
// Транспорт и движок
// ---------------------------------------------------------------------------

struct Harness {
    transport: Arc<Transport>,
    meters: Arc<Meters>,
    engine: PlaybackEngine,
    tx: mpsc::Sender<Snapshot>,
}

fn harness(p: Project, media: HashMap<u64, Arc<AudioBuffer>>, device_rate: u32) -> Harness {
    let (tx, rx) = mpsc::channel();
    let transport = Arc::new(Transport::new());
    let meters = Arc::new(Meters::new());
    let engine = PlaybackEngine::new(
        Arc::new(p),
        Arc::new(media),
        Arc::clone(&transport),
        Arc::clone(&meters),
        rx,
        device_rate,
    );
    Harness {
        transport,
        meters,
        engine,
        tx,
    }
}

#[test]
fn transport_play_pause_seek_stop() {
    let (p, media) = simple_project(1_000);
    let mut h = harness(p, media, 48_000);
    let mut out = vec![0f32; 256 * 2];

    // до play — тишина
    h.engine.on_block(&mut out, 256);
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(h.transport.state(), TransportState::Stopped);

    h.transport.play();
    h.engine.on_block(&mut out, 256);
    assert_eq!(h.transport.position(), 256, "часы идут");
    assert!(out[0].abs() > 0.4, "звучит: {}", out[0]);
    assert!(h.meters.master_peak() > 0.4, "метры реальные");

    // пауза: позиция стоит, выход тихий, метры в ноль
    h.transport.pause();
    h.engine.on_block(&mut out, 256);
    assert_eq!(h.transport.position(), 256, "пауза не двигает позицию");
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(h.meters.master_peak(), 0.0);

    // перемотка применяется на следующем блоке
    h.transport.seek(900);
    h.transport.play();
    h.engine.on_block(&mut out, 100);
    assert_eq!(h.transport.position(), 1_000, "900 + 100");

    // конец проекта → стоп (проверяем только записанный блок из 50 кадров)
    h.engine.on_block(&mut out, 50);
    assert_eq!(
        h.transport.state(),
        TransportState::Stopped,
        "автостоп в конце"
    );
    assert_eq!(h.transport.position(), 1_000);
    assert!(out[..100].iter().all(|&s| s == 0.0));
}

#[test]
fn stop_rewinds_to_start() {
    let (p, media) = simple_project(5_000);
    let mut h = harness(p, media, 48_000);
    let mut out = vec![0f32; 100 * 2];
    h.transport.play();
    h.engine.on_block(&mut out, 100);
    assert_eq!(h.transport.position(), 100);
    h.transport.stop();
    h.engine.on_block(&mut out, 10);
    assert_eq!(h.transport.state(), TransportState::Stopped);
    assert_eq!(h.transport.position(), 0, "стоп перематывает в начало");
}

#[test]
fn empty_project_stops_immediately() {
    let p = Project::new("Пусто", 48_000);
    let mut h = harness(p, HashMap::new(), 48_000);
    let mut out = vec![0f32; 64 * 2];
    h.transport.play();
    h.engine.on_block(&mut out, 64);
    assert_eq!(
        h.transport.state(),
        TransportState::Stopped,
        "пустой проект"
    );
    assert!(out.iter().all(|&s| s == 0.0));
}

#[test]
fn snapshot_updates_reach_engine_between_blocks() {
    let (p, media) = simple_project(500);
    let mut h = harness(p, media.clone(), 48_000);
    let mut out = vec![0f32; 64 * 2];
    h.transport.play();
    h.engine.on_block(&mut out, 64);
    assert!(out[0].abs() > 0.4);

    // Новый снапшот: клип уже не там (перемещён далеко) — следующий блок тихий.
    let mut p2 = (**h.engine.project()).clone();
    p2.tracks[0].clips[0].start = 10_000;
    h.tx.send(Snapshot::Project(Arc::new(p2))).unwrap();
    h.engine.on_block(&mut out, 64);
    assert!(
        out.iter().all(|&s| s == 0.0),
        "снапшот применён: клип уехал"
    );
    assert_eq!(h.transport.position(), 128);
}

#[test]
fn src_converts_device_rate_44100() {
    // Проект 48 кГц, устройство 44.1 кГц: секунда синуса 440 Гц.
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, 48_000));
    p.ids.clip = 10;
    p.tracks[0].clips.push(clip(10, 1, 0, 48_000));
    let media = media_map(1, sine(48_000, 440.0, 48_000));
    let mut h = harness(p, media, 44_100);
    let mut out = vec![0f32; 512 * 2];

    h.transport.play();

    let mut total_out = 0usize;
    let mut prev = 0f32;
    let mut crossings = 0u32;
    let mut max_abs = 0f32;
    let mut nan = false;
    let mut pos_at_50 = None;
    while h.transport.state() == TransportState::Playing && total_out < 200_000 {
        h.engine.on_block(&mut out, 512);
        for i in 0..512 {
            let smp = out[i * 2];
            if smp.is_nan() {
                nan = true;
            }
            max_abs = max_abs.max(smp.abs());
            if prev <= 0.0 && smp > 0.0 {
                crossings += 1;
            }
            prev = smp;
        }
        total_out += 512;
        if total_out == 50 * 512 {
            pos_at_50 = Some(h.transport.position());
        }
    }

    // Точность SRC: после 50 блоков позиция ≈ device_frames * 48000/44100.
    let dev_frames = 50.0 * 512.0;
    let expected_pos = dev_frames * 48_000.0 / 44_100.0;
    let pos = pos_at_50.expect("50-й блок проигран") as f64;
    assert!(
        (pos - expected_pos).abs() <= 1.0,
        "позиция {pos}, ожидалось {expected_pos}"
    );

    assert!(!nan, "NaN в выходе SRC");
    assert!(
        max_abs <= 1.0 && max_abs > 0.9,
        "амплитуда сохранена: {max_abs}"
    );
    assert_eq!(
        h.transport.state(),
        TransportState::Stopped,
        "автостоп в конце"
    );

    // Секунда синуса 440 Гц ≈ 440 восходящих пересечений.
    assert!(
        (crossings as i64 - 440).abs() <= 6,
        "пересечений {crossings}, ожидалось ≈440"
    );
    // Выход: от полной секунды (44100) до секунды + тихий хвост до стопа.
    assert!(
        (44_100..=45_700).contains(&total_out),
        "вышло {total_out} кадров устройства"
    );
}

#[test]
fn meters_track_peaks_and_clip_reset() {
    let mut p = Project::new("Т", 48_000);
    p.media.push(entry(1, 100));
    p.ids.clip = 10;
    p.tracks[0].clips.push(clip(10, 1, 0, 100));
    let media = media_map(1, dc(100, 0.9));
    let mut h = harness(p, media, 48_000);
    let mut out = vec![0f32; 50 * 2];

    h.transport.play();
    h.engine.on_block(&mut out, 50);
    let peak = h.meters.track_peak(0);
    assert!((peak - 0.9).abs() < 1e-6, "пик дорожки: {peak}");
    assert!((h.meters.master_peak() - 0.9).abs() < 1e-6);
    assert!(!h.meters.is_clipped(), "0.9 < 1.0 — клиппинга нет");

    // индикатор перегрузки: сбрасывается только явно
    h.meters.mark_clipped();
    assert!(h.meters.take_clipped());
    assert!(!h.meters.take_clipped(), "второй сброс — уже пусто");
}
