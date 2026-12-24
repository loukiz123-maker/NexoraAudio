//! Операции мультитрековой шкалы: перемещение, обрезка, разрез, дублирование,
//! удаление, параметры дорожек/клипов — плюс отмена/повтор.
//!
//! Гарантии:
//! - операции атомарны: при ошибке проект не меняется;
//! - структурные операции на заблокированной дорожке отклоняются с сообщением
//!   (уровень/громкость/соло/мьют разблокированы — они не трогают данные
//!   клипов; разблокировка самой дорожки тоже разрешена);
//! - [`Editor`] ведёт стек отмены (снимки проекта) и флаг «есть изменения».

use crate::project::{Clip, ClipId, MediaId, Project, TrackId};
use std::fmt;

/// Граница клипа для обрезки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    /// Дорожка заблокирована: структурная правка запрещена.
    TrackLocked {
        track: TrackId,
        name: String,
    },
    TrackNotFound(TrackId),
    ClipNotFound(ClipId),
    MediaNotFound(MediaId),
    /// Точка разреза не лежит строго внутри клипа.
    OutsideClip {
        clip: ClipId,
        at: u64,
    },
    /// Обрезка выходит за допустимые границы.
    OutOfBounds {
        clip: ClipId,
        detail: String,
    },
    /// Медиа ещё не декодировано — границы правого края неизвестны.
    MediaNotReady {
        media: MediaId,
    },
    /// Пустое имя дорожки.
    EmptyName,
    /// Нулевая длительность клипа.
    ZeroLength,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::TrackLocked { name, .. } => {
                write!(f, "Дорожка «{name}» заблокирована — изменение не выполнено")
            }
            EditError::TrackNotFound(id) => write!(f, "Дорожка {id} не найдена"),
            EditError::ClipNotFound(id) => write!(f, "Клип {id} не найден"),
            EditError::MediaNotFound(id) => write!(f, "Медиафайл {id} не найден в проекте"),
            EditError::OutsideClip { clip, at } => write!(
                f,
                "Точка {at} вне клипа {clip}: разрез возможен только внутри клипа"
            ),
            EditError::OutOfBounds { clip, detail } => {
                write!(f, "Клип {clip}: {detail}")
            }
            EditError::MediaNotReady { media } => write!(
                f,
                "Медиафайл {media} ещё не декодирован — дождитесь окончания загрузки"
            ),
            EditError::EmptyName => write!(f, "Имя дорожки не может быть пустым"),
            EditError::ZeroLength => write!(f, "Длительность клипа должна быть больше нуля"),
        }
    }
}

impl std::error::Error for EditError {}

fn locked_check(p: &Project, track_id: TrackId) -> Result<(), EditError> {
    let t = p
        .track(track_id)
        .ok_or(EditError::TrackNotFound(track_id))?;
    if t.locked {
        return Err(EditError::TrackLocked {
            track: t.id,
            name: t.name.clone(),
        });
    }
    Ok(())
}

/// Клип + id дорожки, либо ошибка.
fn clip_of(p: &Project, clip: ClipId) -> Result<(TrackId, &Clip), EditError> {
    p.find_clip(clip).ok_or(EditError::ClipNotFound(clip))
}

// ---------------------------------------------------------------------------
// Структурные операции
// ---------------------------------------------------------------------------

/// Перемещает клип на другую дорожку/позицию. Обе дорожки не должны быть
/// заблокированы. Пересечения разрешены (микшер суммирует).
pub fn move_clip(
    p: &mut Project,
    clip_id: ClipId,
    to_track: TrackId,
    new_start: u64,
) -> Result<(), EditError> {
    let (from_track, _) = clip_of(p, clip_id)?;
    locked_check(p, from_track)?;
    locked_check(p, to_track)?;
    if p.track(to_track).is_none() {
        return Err(EditError::TrackNotFound(to_track));
    }
    // Извлекаем клип (атомарность: сначала все проверки).
    let pos_in_from = p
        .track(from_track)
        .and_then(|t| t.clips.iter().position(|c| c.id == clip_id))
        .ok_or(EditError::ClipNotFound(clip_id))?;
    let mut clip = p.track_mut(from_track).unwrap().clips.remove(pos_in_from);
    clip.start = new_start;
    let target = p.track_mut(to_track).unwrap();
    target.clips.push(clip);
    target.clips.sort_by_key(|c| c.start);
    Ok(())
}

/// Обрезка левого/правого края. Проверяет границы источника
/// (`MediaEntry::project_frames`, кадры проекта) и блокировку дорожки.
pub fn trim_clip(
    p: &mut Project,
    clip_id: ClipId,
    edge: Edge,
    new_pos: u64,
) -> Result<(), EditError> {
    let (track_id, c) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;

    let media_id = c.media_id;
    let media = p
        .media(media_id)
        .ok_or(EditError::MediaNotFound(media_id))?;
    if media.project_frames == 0 {
        return Err(EditError::MediaNotReady { media: media_id });
    }
    let source_len = media.project_frames;

    let (old_start, old_len, old_off) = (c.start, c.len, c.source_offset);
    match edge {
        Edge::Left => {
            if new_pos >= old_start + old_len {
                return Err(EditError::OutOfBounds {
                    clip: clip_id,
                    detail: "новая позиция левого края правее правого края".into(),
                });
            }
            let delta = new_pos as i64 - old_start as i64; // >0 — срез слева, <0 — расширение
            let new_off = old_off as i64 + delta;
            if new_off < 0 {
                return Err(EditError::OutOfBounds {
                    clip: clip_id,
                    detail: "нельзя расширить левее начала источника".into(),
                });
            }
            let new_start = old_start as i64 + delta;
            if new_start < 0 {
                return Err(EditError::OutOfBounds {
                    clip: clip_id,
                    detail: "нельзя уйти левее начала шкалы".into(),
                });
            }
            // Правой край не двигается: len = old_len - delta.
            let new_len = old_len as i64 - delta;
            let c = p.find_clip_mut(clip_id).unwrap().1;
            c.start = new_start as u64;
            c.source_offset = new_off as u64;
            c.len = new_len as u64;
            Ok(())
        }
        Edge::Right => {
            if new_pos <= old_start {
                return Err(EditError::OutOfBounds {
                    clip: clip_id,
                    detail: "правый край должен быть правее левого".into(),
                });
            }
            let available = source_len.saturating_sub(old_off);
            let max_end = old_start + available;
            if new_pos > max_end {
                return Err(EditError::OutOfBounds {
                    clip: clip_id,
                    detail: format!("правый край не может выходить за конец источника ({max_end})"),
                });
            }
            let c = p.find_clip_mut(clip_id).unwrap().1;
            c.len = new_pos - old_start;
            Ok(())
        }
    }
}

/// Разрезает клип в точке `at` (должна быть строго внутри). Возвращает id
/// правого (нового) клипа. Фейды: левый сохраняет fade_in, правый — fade_out.
pub fn split_clip(p: &mut Project, clip_id: ClipId, at: u64) -> Result<ClipId, EditError> {
    let (track_id, c) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;
    if at <= c.start || at >= c.start + c.len {
        return Err(EditError::OutsideClip { clip: clip_id, at });
    }
    let right_id = p.ids.clip;
    p.ids.clip += 1;

    let track = p.track_mut(track_id).unwrap();
    let idx = track.clips.iter().position(|c| c.id == clip_id).unwrap();
    let left = &mut track.clips[idx];
    let split_in_clip = at - left.start;
    let mut right = left.clone();
    right.id = right_id;
    right.start = at;
    right.source_offset = left.source_offset + split_in_clip;
    right.len = left.len - split_in_clip;
    right.fade_in = 0;
    left.len = split_in_clip;
    left.fade_out = 0;
    track.clips.push(right);
    track.clips.sort_by_key(|c| c.start);
    Ok(right_id)
}

/// Дублирует клип: сразу после оригинала на той же дорожке, новый id.
pub fn duplicate_clip(p: &mut Project, clip_id: ClipId) -> Result<ClipId, EditError> {
    let (track_id, c) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;
    let mut copy = c.clone();
    let new_end = c.start + c.len;
    let new_id = p.ids.clip;
    p.ids.clip += 1;
    copy.id = new_id;
    copy.start = new_end;
    let track = p.track_mut(track_id).unwrap();
    track.clips.push(copy);
    track.clips.sort_by_key(|c| c.start);
    Ok(new_id)
}

/// Удаляет клип (запись медиа в проекте остаётся — файл не трогается).
pub fn delete_clip(p: &mut Project, clip_id: ClipId) -> Result<(), EditError> {
    let (track_id, _) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;
    let track = p.track_mut(track_id).unwrap();
    let idx = track
        .clips
        .iter()
        .position(|c| c.id == clip_id)
        .ok_or(EditError::ClipNotFound(clip_id))?;
    track.clips.remove(idx);
    Ok(())
}

/// Добавляет клип (например, после импорта). Медиа обязано быть в проекте.
pub fn add_clip(
    p: &mut Project,
    track_id: TrackId,
    media_id: MediaId,
    start: u64,
    len: u64,
    source_offset: u64,
) -> Result<ClipId, EditError> {
    locked_check(p, track_id)?;
    if p.track(track_id).is_none() {
        return Err(EditError::TrackNotFound(track_id));
    }
    if p.media(media_id).is_none() {
        return Err(EditError::MediaNotFound(media_id));
    }
    if len == 0 {
        return Err(EditError::ZeroLength);
    }
    let id = p.ids.clip;
    p.ids.clip += 1;
    p.track_mut(track_id).unwrap().clips.push(Clip {
        id,
        media_id,
        start,
        len,
        source_offset,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    p.track_mut(track_id)
        .unwrap()
        .clips
        .sort_by_key(|c| c.start);
    Ok(id)
}

// ---------------------------------------------------------------------------
// Параметры (не структурные, но с проверками)
// ---------------------------------------------------------------------------

pub fn rename_track(p: &mut Project, track_id: TrackId, name: &str) -> Result<(), EditError> {
    locked_check(p, track_id)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(EditError::EmptyName);
    }
    p.track_mut(track_id).unwrap().name = name.to_string();
    Ok(())
}

/// Уровень дорожки. Разрешён и на заблокированной дорожке.
pub fn set_track_gain(p: &mut Project, track_id: TrackId, gain_db: f32) -> Result<(), EditError> {
    p.track_mut(track_id)
        .ok_or(EditError::TrackNotFound(track_id))?
        .gain_db = gain_db;
    Ok(())
}

pub fn set_track_mute(p: &mut Project, track_id: TrackId, mute: bool) -> Result<(), EditError> {
    p.track_mut(track_id)
        .ok_or(EditError::TrackNotFound(track_id))?
        .mute = mute;
    Ok(())
}

pub fn set_track_solo(p: &mut Project, track_id: TrackId, solo: bool) -> Result<(), EditError> {
    p.track_mut(track_id)
        .ok_or(EditError::TrackNotFound(track_id))?
        .solo = solo;
    Ok(())
}

/// Блокировка/разблокировка: сама операция блокировки разрешена всегда.
pub fn set_track_locked(p: &mut Project, track_id: TrackId, locked: bool) -> Result<(), EditError> {
    p.track_mut(track_id)
        .ok_or(EditError::TrackNotFound(track_id))?
        .locked = locked;
    Ok(())
}

/// Уровень клипа. На заблокированной дорожке — отклоняется.
pub fn set_clip_gain(p: &mut Project, clip_id: ClipId, gain_db: f32) -> Result<(), EditError> {
    let (track_id, _) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;
    p.find_clip_mut(clip_id).unwrap().1.gain_db = gain_db;
    Ok(())
}

/// Затухания клипа (кадры). Проверка: сумма не больше длины клипа.
pub fn set_clip_fades(
    p: &mut Project,
    clip_id: ClipId,
    fade_in: u64,
    fade_out: u64,
) -> Result<(), EditError> {
    let (track_id, c) = clip_of(p, clip_id)?;
    locked_check(p, track_id)?;
    if fade_in + fade_out > c.len {
        return Err(EditError::OutOfBounds {
            clip: clip_id,
            detail: "сумма затуханий больше длительности клипа".into(),
        });
    }
    let c = p.find_clip_mut(clip_id).unwrap().1;
    c.fade_in = fade_in;
    c.fade_out = fade_out;
    Ok(())
}

// ---------------------------------------------------------------------------
// Отмена/повтор
// ---------------------------------------------------------------------------

/// Максимум хранимых состояний отмены.
pub const UNDO_LIMIT: usize = 128;

/// Редактор: проект + стек отмены/повтора + флаг несохранённых изменений.
pub struct Editor {
    pub project: Project,
    undo: Vec<Project>,
    redo: Vec<Project>,
    pub dirty: bool,
}

impl Editor {
    pub fn new(project: Project) -> Editor {
        Editor {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
        }
    }

    /// Выполняет операцию, записывая состояние до неё в стек отмены.
    /// При ошибке проект не меняется и запись не создаётся. Если операция
    /// ничего не изменила — запись тоже не создаётся.
    pub fn apply<F>(&mut self, op: F) -> Result<(), EditError>
    where
        F: FnOnce(&mut Project) -> Result<(), EditError>,
    {
        let before = self.project.clone();
        if let Err(e) = op(&mut self.project) {
            // Гарантия атомарности: при ошибке проект возвращается как был,
            // даже если операция успела частично изменить состояние.
            self.project = before;
            return Err(e);
        }
        if before != self.project {
            self.push_undo(before);
            self.redo.clear();
            self.dirty = true;
        }
        Ok(())
    }

    fn push_undo(&mut self, state: Project) {
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(state);
    }

    /// Откат к предыдущему состоянию; false — откатывать нечего.
    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.project, prev);
        self.redo.push(current);
        self.dirty = true;
        true
    }

    /// Возврат отменённого; false — повторять нечего.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.project, next);
        self.undo.push(current);
        self.dirty = true;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Глубина стека отмены (для состояния кнопок/тестов).
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Глубина стека повтора.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Сброс стеков (после сохранения/загрузки стеки чистятся отдельно).
    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
