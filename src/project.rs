//! Модель проекта и версионированный файл проекта `.nexora.json`.
//!
//! Структура файла (см. docs/PROJECT_FORMAT.md):
//! - атомарное сохранение: временный файл + `rename`, при сбое исходный файл
//!   не трогается;
//! - пути к медиа хранятся относительно каталога проекта, когда это возможно;
//! - миграция форматов: `migrate()` пошагово приводит старую версию к
//!   текущей ([`CURRENT_VERSION`]); файл более новой версии отклоняется с
//!   понятным сообщением;
//! - перелинковка отсутствующих файлов не удаляет клипы.

use crate::json::{self, Json};
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Идентификатор формата (поле `format` в файле).
pub const FORMAT_NAME: &str = "nexoraaudio-project";
/// Текущая версия формата.
pub const CURRENT_VERSION: u32 = 1;
/// Расширение файла проекта.
pub const PROJECT_EXT: &str = "nexora.json";

pub type TrackId = u64;
pub type ClipId = u64;
pub type MediaId = u64;

/// Трек: его клипы, уровень, режимы.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    /// Уровень дорожки в дБ.
    pub gain_db: f32,
    pub mute: bool,
    pub solo: bool,
    /// Блокировка: запрещает структурные правки клипов этой дорожки.
    pub locked: bool,
    pub clips: Vec<Clip>,
}

/// Клип: фрагмент медиа на шкале времени (кадры проекта).
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: ClipId,
    pub media_id: MediaId,
    /// Позиция начала на шкале времени (кадры от начала проекта).
    pub start: u64,
    /// Длительность на шкале (кадры).
    pub len: u64,
    /// Отступ внутри источника (кадры источника в частоте проекта).
    pub source_offset: u64,
    /// Уровень клипа в дБ.
    pub gain_db: f32,
    /// Затухание на входе (кадры, 0 = нет).
    pub fade_in: u64,
    /// Затухание на выходе (кадры, 0 = нет).
    pub fade_out: u64,
}

/// Запись о медиафайле в проекте.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaEntry {
    pub id: MediaId,
    /// Путь (в файле проекта — относительный, если файл рядом с проектом).
    pub path: PathBuf,
    /// Формат по сигнатуре (метка для свойств; пусто, пока не импортирован).
    pub format: String,
    /// Частота исходника (0 — ещё не прочитано).
    pub sample_rate: u32,
    /// Каналы исходника (0 — ещё не прочитано).
    pub channels: u32,
    /// Кадров в источнике при его частоте (0 — ещё не прочитано).
    pub source_frames: u64,
    /// Кадров после приведения к частоте проекта (0 — ещё не декодировано).
    /// По этому полю считается допустимая правка правого края клипа.
    pub project_frames: u64,
    pub file_size: u64,
    pub mtime: u64,
}

/// Счётчики идентификаторов (монаотонный рост; восстанавливается откатом).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ids {
    pub track: u64,
    pub clip: u64,
    pub media: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub name: String,
    /// Частота проекта (кадры/сек); медиа хранится в этой частоте.
    pub sample_rate: u32,
    pub tracks: Vec<Track>,
    pub media: Vec<MediaEntry>,
    pub ids: Ids,
}

/// Проект + позиция курсора, прочитанные из файла.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub project: Project,
    /// Курсор воспроизведения (кадры), сохранялся в файле.
    pub playhead: u64,
}

// ---------------------------------------------------------------------------
// Ошибки
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum LoadError {
    Io {
        path: PathBuf,
        detail: String,
    },
    /// Файл не является проектом NexoraAudio (нет нужного поля format).
    NotAProject {
        path: PathBuf,
    },
    /// Файл создан более новой версией приложения.
    UnsupportedVersion {
        path: PathBuf,
        version: u64,
    },
    /// Файл повреждён или не соответствует схеме.
    Malformed {
        path: PathBuf,
        detail: String,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io { path, detail } => {
                write!(f, "Не удалось прочитать проект {}: {detail}", path.display())
            }
            LoadError::NotAProject { path } => write!(
                f,
                "Файл не является проектом NexoraAudio: {}",
                path.display()
            ),
            LoadError::UnsupportedVersion { path, version } => write!(
                f,
                "Проект {} создан более новой версией NexoraAudio (формат v{version}); обновите приложение.",
                path.display()
            ),
            LoadError::Malformed { path, detail } => write!(
                f,
                "Файл проекта повреждён или некорректен: {} — {detail}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for LoadError {}

#[derive(Debug)]
pub enum SaveError {
    Io { path: PathBuf, detail: String },
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Io { path, detail } => {
                write!(
                    f,
                    "Не удалось сохранить проект {}: {detail}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for SaveError {}

// ---------------------------------------------------------------------------
// Конструкторы и запросы
// ---------------------------------------------------------------------------

impl Project {
    /// Новый пустой проект: имя, частота по умолчанию, одна дорожка.
    pub fn new(name: &str, sample_rate: u32) -> Project {
        let mut p = Project {
            name: name.to_string(),
            sample_rate,
            tracks: Vec::new(),
            media: Vec::new(),
            ids: Ids {
                track: 1,
                clip: 1,
                media: 1,
            },
        };
        p.add_track();
        p
    }

    pub fn add_track(&mut self) -> TrackId {
        let id = self.ids.track;
        self.ids.track += 1;
        self.tracks.push(Track {
            id,
            name: format!("Дорожка {}", self.tracks.len() + 1),
            gain_db: 0.0,
            mute: false,
            solo: false,
            locked: false,
            clips: Vec::new(),
        });
        id
    }

    /// Конец проекта: максимальный правый край клипа (0, если клипов нет).
    pub fn end_frame(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .map(|c| c.start + c.len)
            .max()
            .unwrap_or(0)
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: TrackId) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    /// Клип по id + id его дорожки.
    pub fn find_clip(&self, clip: ClipId) -> Option<(TrackId, &Clip)> {
        self.tracks
            .iter()
            .find_map(|t| t.clips.iter().find(|c| c.id == clip).map(|c| (t.id, c)))
    }

    pub fn find_clip_mut(&mut self, clip: ClipId) -> Option<(TrackId, &mut Clip)> {
        self.tracks
            .iter_mut()
            .find_map(|t| t.clips.iter_mut().find(|c| c.id == clip).map(|c| (t.id, c)))
    }

    pub fn media(&self, id: MediaId) -> Option<&MediaEntry> {
        self.media.iter().find(|m| m.id == id)
    }

    pub fn media_mut(&mut self, id: MediaId) -> Option<&mut MediaEntry> {
        self.media.iter_mut().find(|m| m.id == id)
    }

    /// id медиа, файл которых сейчас отсутствует на диске.
    pub fn check_media_paths(&self) -> Vec<MediaId> {
        self.media
            .iter()
            .filter(|m| !m.path.is_file())
            .map(|m| m.id)
            .collect()
    }

    /// Перелинковка: указать новый путь для медиа. Клипы сохраняются.
    /// Возвращает старый путь. Ошибка, если файла по новому пути нет.
    pub fn relink_media(&mut self, id: MediaId, new_path: PathBuf) -> Result<PathBuf, String> {
        if !new_path.is_file() {
            return Err(format!("Файл не найден: {}", new_path.display()));
        }
        let entry = self
            .media_mut(id)
            .ok_or_else(|| "медиа не найдено в проекте".to_string())?;
        let old = std::mem::replace(&mut entry.path, new_path.clone());
        // Свойства источника обновятся после декодирования.
        let meta = fs::metadata(&new_path).ok();
        entry.file_size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        entry.mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok(old)
    }
}

// ---------------------------------------------------------------------------
// Сохранение (атомарное)
// ---------------------------------------------------------------------------

impl Project {
    /// Атомарно сохраняет проект: временный файл в том же каталоге + rename.
    /// `playhead` — позиция курсора, она же восстановится при загрузке.
    pub fn save_to(&self, path: &Path, playhead: u64) -> Result<(), SaveError> {
        let io_err = |e: std::io::Error| SaveError::Io {
            path: path.to_path_buf(),
            detail: e.to_string(),
        };

        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        fs::create_dir_all(&dir).map_err(io_err)?;

        let file_name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project.nexora.json".to_string());
        let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));

        let value = self.to_json(playhead, &dir);
        let text = json::to_pretty(&value);

        let write_result = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(e));
        }
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(e));
        }
        Ok(())
    }

    /// Сериализует проект. `base` — каталог проекта: пути к медиа внутри него
    /// сохраняются относительными (переносимость проекта по дереву).
    pub fn to_json(&self, playhead: u64, base: &Path) -> Json {
        Json::Obj(vec![
            ("format".into(), Json::Str(FORMAT_NAME.into())),
            ("version".into(), Json::Num(CURRENT_VERSION as f64)),
            ("name".into(), Json::Str(self.name.clone())),
            ("sample_rate".into(), Json::Num(self.sample_rate as f64)),
            ("playhead".into(), Json::Num(playhead as f64)),
            ("next_track_id".into(), Json::Num(self.ids.track as f64)),
            ("next_clip_id".into(), Json::Num(self.ids.clip as f64)),
            ("next_media_id".into(), Json::Num(self.ids.media as f64)),
            (
                "media".into(),
                Json::Arr(self.media.iter().map(|m| media_to_json(m, base)).collect()),
            ),
            (
                "tracks".into(),
                Json::Arr(self.tracks.iter().map(track_to_json).collect()),
            ),
        ])
    }

    /// Декодирует относительные пути против каталога проекта (при загрузке).
    pub fn decode_paths(&mut self, base: &Path) {
        for m in &mut self.media {
            if m.path.is_relative() {
                m.path = base.join(&m.path);
            }
        }
    }
}

fn media_to_json(m: &MediaEntry, base: &Path) -> Json {
    // Относительный путь, если медиа лежит в дереве проекта; иначе абсолютный.
    let stored = match m.path.strip_prefix(base) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.to_string_lossy().replace('\\', "/"),
        _ => m.path.to_string_lossy().replace('\\', "/"),
    };
    Json::Obj(vec![
        ("id".into(), Json::Num(m.id as f64)),
        ("path".into(), Json::Str(stored)),
        ("format".into(), Json::Str(m.format.clone())),
        ("sample_rate".into(), Json::Num(m.sample_rate as f64)),
        ("channels".into(), Json::Num(m.channels as f64)),
        ("source_frames".into(), Json::Num(m.source_frames as f64)),
        ("project_frames".into(), Json::Num(m.project_frames as f64)),
        ("file_size".into(), Json::Num(m.file_size as f64)),
        ("mtime".into(), Json::Num(m.mtime as f64)),
    ])
}

fn track_to_json(t: &Track) -> Json {
    Json::Obj(vec![
        ("id".into(), Json::Num(t.id as f64)),
        ("name".into(), Json::Str(t.name.clone())),
        ("gain_db".into(), Json::Num(t.gain_db as f64)),
        ("mute".into(), Json::Bool(t.mute)),
        ("solo".into(), Json::Bool(t.solo)),
        ("locked".into(), Json::Bool(t.locked)),
        (
            "clips".into(),
            Json::Arr(t.clips.iter().map(clip_to_json).collect()),
        ),
    ])
}

fn clip_to_json(c: &Clip) -> Json {
    Json::Obj(vec![
        ("id".into(), Json::Num(c.id as f64)),
        ("media_id".into(), Json::Num(c.media_id as f64)),
        ("start".into(), Json::Num(c.start as f64)),
        ("len".into(), Json::Num(c.len as f64)),
        ("source_offset".into(), Json::Num(c.source_offset as f64)),
        ("gain_db".into(), Json::Num(c.gain_db as f64)),
        ("fade_in".into(), Json::Num(c.fade_in as f64)),
        ("fade_out".into(), Json::Num(c.fade_out as f64)),
    ])
}

// ---------------------------------------------------------------------------
// Загрузка + миграция
// ---------------------------------------------------------------------------

fn load_err(path: &Path, detail: impl Into<String>) -> LoadError {
    LoadError::Malformed {
        path: path.to_path_buf(),
        detail: detail.into(),
    }
}

fn field<'a>(v: &'a Json, key: &str) -> Result<&'a Json, String> {
    v.obj_get(key).ok_or_else(|| format!("нет поля «{key}»"))
}

fn field_u64(v: &Json, key: &str) -> Result<u64, String> {
    field(v, key)?
        .as_u64()
        .ok_or_else(|| format!("поле «{key}»: ожидалось целое число"))
}

fn field_str<'a>(v: &'a Json, key: &str) -> Result<&'a str, String> {
    field(v, key)?
        .as_str()
        .ok_or_else(|| format!("поле «{key}»: ожидалась строка"))
}

fn field_bool(v: &Json, key: &str) -> Result<bool, String> {
    field(v, key)?
        .as_bool()
        .ok_or_else(|| format!("поле «{key}»: ожидалось true/false"))
}

fn field_num(v: &Json, key: &str) -> Result<f64, String> {
    field(v, key)?
        .as_f64()
        .ok_or_else(|| format!("поле «{key}»: ожидалось число"))
}

impl Project {
    /// Читает проект из файла: JSON → миграция → проверка схемы.
    pub fn load_from(path: &Path) -> Result<Loaded, LoadError> {
        let text = fs::read_to_string(path).map_err(|e| LoadError::Io {
            path: path.to_path_buf(),
            detail: e.to_string(),
        })?;
        let value = json::parse(&text).map_err(|e| load_err(path, e.to_string()))?;

        let format = value.obj_get("format").and_then(Json::as_str).unwrap_or("");
        if format != FORMAT_NAME {
            return Err(LoadError::NotAProject {
                path: path.to_path_buf(),
            });
        }

        let version = match value.obj_get("version") {
            None => 0, // в v0 поля version ещё не было
            Some(v) => v
                .as_u64()
                .ok_or_else(|| load_err(path, "поле «version»: ожидалось целое число"))?,
        };
        if version > CURRENT_VERSION as u64 {
            return Err(LoadError::UnsupportedVersion {
                path: path.to_path_buf(),
                version,
            });
        }
        let value = migrate(value, version).map_err(|d| load_err(path, d))?;

        let project = Self::from_json(&value).map_err(|d| load_err(path, d))?;
        let playhead = value
            .obj_get("playhead")
            .and_then(Json::as_u64)
            .unwrap_or(0);

        let base = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let mut project = project;
        project.decode_paths(&base);

        Ok(Loaded { project, playhead })
    }

    pub fn from_json(v: &Json) -> Result<Project, String> {
        let name = field_str(v, "name")?.to_string();
        let sample_rate = field_u64(v, "sample_rate")? as u32;
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(format!(
                "поле «sample_rate»: недопустимая частота {sample_rate} Гц"
            ));
        }
        let ids = Ids {
            track: field_u64(v, "next_track_id")?,
            clip: field_u64(v, "next_clip_id")?,
            media: field_u64(v, "next_media_id")?,
        };

        // Медиа
        let media_json = field(v, "media")?
            .as_arr()
            .ok_or_else(|| "поле «media»: ожидался массив".to_string())?;
        let mut media = Vec::with_capacity(media_json.len());
        let mut seen_media = HashSet::new();
        for m in media_json {
            let id = field_u64(m, "id")?;
            if !seen_media.insert(id) {
                return Err(format!("дублирующийся id медиа {id}"));
            }
            let path = field_str(m, "path")?.to_string();
            if path.is_empty() {
                return Err(format!("медиа {id}: пустой путь"));
            }
            media.push(MediaEntry {
                id,
                path: PathBuf::from(path),
                format: field_str(m, "format")?.to_string(),
                sample_rate: field_u64(m, "sample_rate")? as u32,
                channels: field_u64(m, "channels")? as u32,
                source_frames: field_u64(m, "source_frames")?,
                project_frames: field_u64(m, "project_frames")?,
                file_size: field_u64(m, "file_size")?,
                mtime: field_u64(m, "mtime")?,
            });
        }
        let media_ids: HashSet<u64> = seen_media;

        // Дорожки
        let tracks_json = field(v, "tracks")?
            .as_arr()
            .ok_or_else(|| "поле «tracks»: ожидался массив".to_string())?;
        let mut tracks = Vec::with_capacity(tracks_json.len());
        let mut seen_tracks = HashSet::new();
        let mut seen_clips = HashSet::new();
        for t in tracks_json {
            let id = field_u64(t, "id")?;
            if !seen_tracks.insert(id) {
                return Err(format!("дублирующийся id дорожки {id}"));
            }
            let clips_json = field(t, "clips")?
                .as_arr()
                .ok_or_else(|| format!("дорожка {id}: поле «clips»: ожидался массив"))?;
            let mut clips = Vec::with_capacity(clips_json.len());
            for c in clips_json {
                let cid = field_u64(c, "id")?;
                if !seen_clips.insert(cid) {
                    return Err(format!("дублирующийся id клипа {cid}"));
                }
                let media_id = field_u64(c, "media_id")?;
                if !media_ids.contains(&media_id) {
                    return Err(format!(
                        "клип {cid} ссылается на несуществующее медиа {media_id}"
                    ));
                }
                let len = field_u64(c, "len")?;
                if len == 0 {
                    return Err(format!("клип {cid}: нулевая длительность"));
                }
                clips.push(Clip {
                    id: cid,
                    media_id,
                    start: field_u64(c, "start")?,
                    len,
                    source_offset: field_u64(c, "source_offset")?,
                    gain_db: field_num(c, "gain_db")? as f32,
                    fade_in: field_u64(c, "fade_in")?,
                    fade_out: field_u64(c, "fade_out")?,
                });
            }
            tracks.push(Track {
                id,
                name: field_str(t, "name")?.to_string(),
                gain_db: field_num(t, "gain_db")? as f32,
                mute: field_bool(t, "mute")?,
                solo: field_bool(t, "solo")?,
                locked: field_bool(t, "locked")?,
                clips,
            });
        }

        Ok(Project {
            name,
            sample_rate,
            tracks,
            media,
            ids,
        })
    }
}

/// Пошаговая миграция: каждая версия приводит к следующей.
/// Текущая — v1. Файл без поля version (или version: 0) считается v0 —
/// ранним форматом разработки без gain/lock/fades и частоты проекта.
fn migrate(value: Json, version: u64) -> Result<Json, String> {
    let mut v = value;
    let mut ver = version;
    while ver < CURRENT_VERSION as u64 {
        match ver {
            0 => {
                v = migrate_v0_to_v1(v)?;
                ver = 1;
            }
            other => return Err(format!("неизвестная миграция с версии {other}")),
        }
    }
    Ok(v)
}

fn has_key(pairs: &[(String, Json)], k: &str) -> bool {
    pairs.iter().any(|(key, _)| key == k)
}

fn migrate_v0_to_v1(mut v: Json) -> Result<Json, String> {
    // v0: отсутствуют sample_rate, gain_db/locked у дорожек, gain/fades у
    // клипов, счётчики id, playhead. Заполняем значениями по умолчанию.
    if let Json::Obj(pairs) = &mut v {
        if !has_key(pairs, "sample_rate") {
            pairs.push(("sample_rate".into(), Json::Num(44_100.0)));
        }
        if !has_key(pairs, "playhead") {
            pairs.push(("playhead".into(), Json::Num(0.0)));
        }
        if !has_key(pairs, "next_track_id") {
            pairs.push(("next_track_id".into(), Json::Num(1_000_000.0)));
        }
        if !has_key(pairs, "next_clip_id") {
            pairs.push(("next_clip_id".into(), Json::Num(1_000_000.0)));
        }
        if !has_key(pairs, "next_media_id") {
            pairs.push(("next_media_id".into(), Json::Num(1_000_000.0)));
        }
        if let Some(media) = pairs.iter_mut().find(|(k, _)| k == "media") {
            if let Json::Arr(list) = &mut media.1 {
                for m in list {
                    if let Json::Obj(mp) = m {
                        if !has_key(mp, "project_frames") {
                            mp.push(("project_frames".into(), Json::Num(0.0)));
                        }
                    }
                }
            }
        }
        if let Some(tracks) = pairs.iter_mut().find(|(k, _)| k == "tracks") {
            if let Json::Arr(list) = &mut tracks.1 {
                for t in list {
                    if let Json::Obj(tp) = t {
                        if !has_key(tp, "gain_db") {
                            tp.push(("gain_db".into(), Json::Num(0.0)));
                        }
                        if !has_key(tp, "locked") {
                            tp.push(("locked".into(), Json::Bool(false)));
                        }
                        if let Some(clips) = tp.iter_mut().find(|(k, _)| k == "clips") {
                            if let Json::Arr(cl) = &mut clips.1 {
                                for c in cl {
                                    if let Json::Obj(cp) = c {
                                        if !has_key(cp, "gain_db") {
                                            cp.push(("gain_db".into(), Json::Num(0.0)));
                                        }
                                        if !has_key(cp, "fade_in") {
                                            cp.push(("fade_in".into(), Json::Num(0.0)));
                                        }
                                        if !has_key(cp, "fade_out") {
                                            cp.push(("fade_out".into(), Json::Num(0.0)));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Поле version: выставляем текущую версию.
        match pairs.iter().position(|(k, _)| k == "version") {
            Some(i) => pairs[i].1 = Json::Num(CURRENT_VERSION as f64),
            None => pairs.push(("version".into(), Json::Num(CURRENT_VERSION as f64))),
        }
        Ok(v)
    } else {
        Err("корень JSON: ожидался объект".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_project() -> Project {
        let mut p = Project::new("Тест", 48_000);
        let media_id = {
            let id = p.ids.media;
            p.ids.media += 1;
            p.media.push(MediaEntry {
                id,
                path: PathBuf::from("audio/take.wav"),
                format: "WAV".into(),
                sample_rate: 44_100,
                channels: 2,
                source_frames: 44_100,
                project_frames: 48_000,
                file_size: 12345,
                mtime: 1_700_000_000,
            });
            id
        };
        let track_id = p.tracks[0].id;
        let clip_id = p.ids.clip;
        p.ids.clip += 1;
        p.track_mut(track_id).unwrap().clips.push(Clip {
            id: clip_id,
            media_id,
            start: 480,
            len: 9_600,
            source_offset: 240,
            gain_db: -1.5,
            fade_in: 48,
            fade_out: 96,
        });
        p
    }

    #[test]
    fn json_roundtrip_preserves_project() {
        let p = sample_project();
        let value = p.to_json(1234, Path::new("/base"));
        let text = json::to_pretty(&value);
        let parsed = json::parse(&text).expect("валидный JSON");
        let loaded = Project::from_json(&parsed).expect("схема сходится");
        assert_eq!(loaded, p);
    }

    #[test]
    fn end_frame_and_lookups() {
        let p = sample_project();
        assert_eq!(p.end_frame(), 480 + 9_600);
        let clip_id = p.tracks[0].clips[0].id;
        let (tid, c) = p.find_clip(clip_id).expect("клип находится");
        assert_eq!(tid, p.tracks[0].id);
        assert_eq!(c.source_offset, 240);
        assert!(p.find_clip(999_999).is_none());
    }

    #[test]
    fn media_path_check() {
        let p = sample_project();
        let id = p.media[0].id;
        assert_eq!(p.check_media_paths(), vec![id]);
    }

    #[test]
    fn relink_requires_existing_file() {
        let mut p = sample_project();
        let id = p.media[0].id;
        let err = p
            .relink_media(id, PathBuf::from("/definitely/missing/file.wav"))
            .expect_err("нет файла — ошибка");
        assert!(err.contains("не найден"));
        // путь не изменился
        assert_eq!(p.media[0].path, PathBuf::from("audio/take.wav"));
    }

    #[test]
    fn future_version_rejected() {
        let text = format!(
            "{{\"format\":\"{FORMAT_NAME}\",\"version\":99,\"name\":\"x\",\
             \"sample_rate\":48000,\"playhead\":0,\"next_track_id\":2,\
             \"next_clip_id\":2,\"next_media_id\":1,\"media\":[],\"tracks\":[]}}"
        );
        let dir = Tmp::new("futurever");
        let path = dir.path().join("p.nexora.json");
        std::fs::write(&path, text).unwrap();
        let err = Project::load_from(&path).expect_err("версия 99 должна отклоняться");
        assert!(matches!(
            err,
            LoadError::UnsupportedVersion { version: 99, .. }
        ));
        let msg = err.to_string();
        assert!(msg.contains("более новой"), "сообщение: {msg}");
    }

    #[test]
    fn not_a_project_rejected() {
        let dir = Tmp::new("notaproject");
        let path = dir.path().join("p.json");
        std::fs::write(&path, r#"{"hello": "world"}"#).unwrap();
        let err = Project::load_from(&path).expect_err("не проект");
        assert!(matches!(err, LoadError::NotAProject { .. }));
        assert!(err.to_string().contains("не является проектом"));
    }

    #[test]
    fn broken_json_reports_line() {
        let dir = Tmp::new("brokenjson");
        let path = dir.path().join("p.nexora.json");
        std::fs::write(&path, "{\n  \"format\": oops\n}").unwrap();
        let err = Project::load_from(&path).expect_err("битый JSON");
        let msg = err.to_string();
        assert!(msg.contains("повреждён"), "сообщение: {msg}");
        assert!(msg.contains("строка 2"), "позиция ошибки: {msg}");
    }

    #[test]
    fn clip_to_missing_media_rejected() {
        let mut p = sample_project();
        p.tracks[0].clips[0].media_id = 777;
        let value = p.to_json(0, Path::new("/base"));
        let err = Project::from_json(&value).expect_err("битая ссылка");
        assert!(err.contains("несуществующее медиа"), "ошибка: {err}");
    }

    #[test]
    fn duplicate_ids_rejected() {
        let mut p = sample_project();
        p.tracks.push(p.tracks[0].clone());
        let value = p.to_json(0, Path::new("/base"));
        let err = Project::from_json(&value).expect_err("дубликат id");
        assert!(err.contains("дублирующийся"), "ошибка: {err}");
    }

    // --- временный каталог с автоочисткой (без лишних зависимостей) ---

    struct Tmp {
        path: std::path::PathBuf,
        tag: String,
    }

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let path = std::env::temp_dir().join(format!(
                "nexoraaudio-projtest-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Tmp {
                path,
                tag: tag.to_string(),
            }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
            let _ = &self.tag;
        }
    }
}
