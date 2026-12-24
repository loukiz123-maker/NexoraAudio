//! Тесты сохранения/загрузки проекта: атомарность, пути, миграции, ошибки.

mod common;

use common::TempDir;
use nexoraaudio::project::{
    Clip, LoadError, MediaEntry, Project, SaveError, CURRENT_VERSION, FORMAT_NAME,
};
use std::fs;
use std::path::PathBuf;

fn media_entry(id: u64, path: PathBuf) -> MediaEntry {
    MediaEntry {
        id,
        path,
        format: "WAV".into(),
        sample_rate: 44_100,
        channels: 2,
        source_frames: 44_100,
        project_frames: 48_000,
        file_size: 1024,
        mtime: 1_700_000_000,
    }
}

fn full_project(base: &std::path::Path) -> Project {
    let mut p = Project::new("Мой проект", 48_000);
    // медиа внутри каталога проекта (base = каталог будущего файла проекта)
    p.media.push(media_entry(1, base.join("audio/take1.wav")));
    // медиа вне каталога
    p.media
        .push(media_entry(2, PathBuf::from("/usr/share/sounds/ext.wav")));
    let t0 = p.tracks[0].id;
    let t1 = p.add_track();
    p.ids.clip = 10;
    p.track_mut(t0).unwrap().clips.push(Clip {
        id: 10,
        media_id: 1,
        start: 0,
        len: 48_000,
        source_offset: 0,
        gain_db: -2.0,
        fade_in: 480,
        fade_out: 0,
    });
    p.track_mut(t1).unwrap().clips.push(Clip {
        id: 11,
        media_id: 2,
        start: 24_000,
        len: 12_000,
        source_offset: 6_000,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 960,
    });
    p.track_mut(t1).unwrap().locked = true;
    p.track_mut(t1).unwrap().gain_db = -3.5;
    p.ids.clip = 12;
    p
}

#[test]
fn save_load_roundtrip_with_paths() {
    let dir = TempDir::new("proj-io");
    // Каталога sub ещё нет — сохранение должен создать его (create_dir_all).
    let sub = dir.path().join("sub");
    let proj_path = sub.join("мой.nexora.json");
    let p = full_project(&sub);

    p.save_to(&proj_path, 12_345).expect("сохранение");
    let loaded = Project::load_from(&proj_path).expect("загрузка");

    assert_eq!(loaded.project, p, "проект после цикла сохранение/загрузка");
    assert_eq!(loaded.playhead, 12_345, "курсор восстанавливается");

    // пути: относительный внутри проекта, абсолютный — снаружи
    let text = fs::read_to_string(&proj_path).unwrap();
    assert!(
        text.contains("\"path\": \"audio/take1.wav\""),
        "внутреннее медиа должно храниться относительным путём:\n{text}"
    );
    assert!(
        text.contains("\"path\": \"/usr/share/sounds/ext.wav\""),
        "внешнее медиа хранится абсолютным:\n{text}"
    );
    // каталог sub создан автоматически
    assert!(proj_path.is_file());
}

#[test]
fn save_is_atomic_on_failure() {
    let dir = TempDir::new("proj-atomic");
    // «блокер»: обычный файл на месте каталога — rename/create должны упасть
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, b"original-content").unwrap();

    let p = Project::new("Тест", 48_000);
    let bad_path = blocker.join("nested").join("p.nexora.json");
    let err = p
        .save_to(&bad_path, 0)
        .expect_err("сохранение должно упасть");
    assert!(matches!(err, SaveError::Io { .. }));
    assert!(err.to_string().contains("Не удалось сохранить"), "{err}");

    // Исходный файл не тронут, мусора не осталось
    assert_eq!(fs::read(&blocker).unwrap(), b"original-content");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(
        leftovers.len(),
        1,
        "не должно появиться лишних файлов: {leftovers:?}"
    );
}

#[test]
fn overwrites_existing_project_cleanly() {
    let dir = TempDir::new("proj-over");
    let path = dir.path().join("p.nexora.json");

    let p1 = Project::new("Первый", 48_000);
    p1.save_to(&path, 0).unwrap();

    let mut p2 = Project::new("Второй", 48_000);
    p2.tracks[0].name = "Изменённая".into();
    p2.save_to(&path, 7).unwrap();

    let loaded = Project::load_from(&path).unwrap();
    assert_eq!(loaded.project.name, "Второй");
    assert_eq!(loaded.project.tracks[0].name, "Изменённая");
    assert_eq!(loaded.playhead, 7);

    // Временных файлов не осталось
    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(
        names,
        vec!["p.nexora.json".to_string()],
        "tmp-файлы должны удаляться"
    );
}

#[test]
fn load_v0_project_migrates_to_current() {
    let dir = TempDir::new("proj-v0");
    let path = dir.path().join("old.nexora.json");
    // Ранний формат разработки (v0): нет version/sample_rate/lock/gain/fades.
    let v0 = r#"{
  "format": "nexoraaudio-project",
  "name": "Старый проект",
  "media": [
    {"id": 1, "path": "a.wav", "format": "WAV", "sample_rate": 44100,
     "channels": 2, "source_frames": 100, "file_size": 10, "mtime": 5}
  ],
  "tracks": [
    {"id": 1, "name": "Дорожка 1", "mute": false, "solo": false,
     "clips": [
       {"id": 1, "media_id": 1, "start": 0, "len": 50, "source_offset": 0}
     ]}
  ]
}"#;
    fs::write(&path, v0).unwrap();

    let loaded = Project::load_from(&path).expect("v0 должен мигрировать");
    let p = &loaded.project;
    assert_eq!(p.name, "Старый проект");
    assert_eq!(p.sample_rate, 44_100, "частота v0 по умолчанию 44100");
    assert!(!p.tracks[0].locked, "locked по умолчанию false");
    assert_eq!(p.tracks[0].gain_db, 0.0, "gain по умолчанию 0 дБ");
    let c = &p.tracks[0].clips[0];
    assert_eq!(c.gain_db, 0.0);
    assert_eq!(c.fade_in, 0);
    assert_eq!(c.fade_out, 0);

    // После сохранения файл становится текущей версией и снова загружается.
    let path2 = dir.path().join("new.nexora.json");
    p.save_to(&path2, 0).unwrap();
    let text = fs::read_to_string(&path2).unwrap();
    assert!(
        text.contains(&format!("\"version\": {CURRENT_VERSION}")),
        "после миграции — текущая версия:\n{text}"
    );
    let reloaded = Project::load_from(&path2).unwrap();
    assert_eq!(reloaded.project.sample_rate, 44_100);
}

#[test]
fn load_rejects_wrong_format_field() {
    let dir = TempDir::new("proj-fmt");
    let path = dir.path().join("other.nexora.json");
    fs::write(
        &path,
        "{\"format\":\"someone-else\",\"version\":1,\"name\":\"x\",\
         \"sample_rate\":48000,\"playhead\":0,\"next_track_id\":1,\
         \"next_clip_id\":1,\"next_media_id\":1,\"media\":[],\"tracks\":[]}",
    )
    .unwrap();
    let err = Project::load_from(&path).expect_err("чужой формат");
    assert!(matches!(err, LoadError::NotAProject { .. }));
    assert!(FORMAT_NAME.starts_with("nexoraaudio"));
}

#[test]
fn missing_media_detection_and_relink() {
    let dir = TempDir::new("proj-relink");
    let audio_dir = dir.path().join("audio");
    fs::create_dir_all(&audio_dir).unwrap();
    let wav = audio_dir.join("take.wav");
    fs::write(&wav, b"RIFF....WAVE").unwrap();

    let mut p = Project::new("Проект", 48_000);
    p.media.push(media_entry(1, wav.clone()));
    p.ids.clip = 1;
    p.tracks[0].clips.push(Clip {
        id: 1,
        media_id: 1,
        start: 0,
        len: 100,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });

    let proj_path = dir.path().join("p.nexora.json");
    p.save_to(&proj_path, 0).unwrap();

    // Файл на месте — проблем нет
    let mut loaded = Project::load_from(&proj_path).unwrap().project;
    assert!(loaded.check_media_paths().is_empty());

    // «Пропал» — обнаруживаем; клипы не трогаем
    fs::remove_file(&wav).unwrap();
    assert_eq!(loaded.check_media_paths(), vec![1]);
    assert_eq!(
        loaded.tracks[0].clips.len(),
        1,
        "клипы не удаляются при пропаже"
    );

    // Перелинковка на существующий файл
    let new_wav = dir.path().join("restored.wav");
    fs::write(&new_wav, b"RIFF....WAVE").unwrap();
    let old = loaded
        .relink_media(1, new_wav.clone())
        .expect("перелинковка успешна");
    assert_eq!(old, wav);
    assert_eq!(loaded.media[0].path, new_wav);
    assert!(loaded.check_media_paths().is_empty());
    assert_eq!(loaded.tracks[0].clips.len(), 1, "клипы сохраняются");

    // Перелинковка на несуществующий — ошибка, путь не меняется
    let err = loaded
        .relink_media(1, dir.path().join("nope.wav"))
        .expect_err("нет файла");
    assert!(err.contains("не найден"));
    assert_eq!(loaded.media[0].path, new_wav);
}
