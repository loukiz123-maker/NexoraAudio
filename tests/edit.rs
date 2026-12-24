//! Тесты операций шкалы: перемещение, обрезка, разрез, дублирование,
//! удаление, блокировки, отмена/повтор.

mod common;

use nexoraaudio::edit::*;
use nexoraaudio::project::{Clip, MediaEntry, Project};

fn base_project() -> (Project, u64, u64, u64) {
    // Две дорожки, два клипа на первых двух медиа (project_frames = 48000).
    let mut p = Project::new("Тест", 48_000);
    for i in 0..2u64 {
        p.media.push(MediaEntry {
            id: i + 1,
            path: std::path::PathBuf::from(format!("m{i}.wav")),
            format: "WAV".into(),
            sample_rate: 48_000,
            channels: 2,
            source_frames: 48_000,
            project_frames: 48_000,
            file_size: 100,
            mtime: 0,
        });
    }
    p.ids.clip = 100;
    let t0 = p.tracks[0].id;
    let t1 = p.add_track();
    // клип 100: [0, 48000), клип 101: [96000, 144000)
    p.track_mut(t0).unwrap().clips.push(Clip {
        id: 100,
        media_id: 1,
        start: 0,
        len: 48_000,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    p.track_mut(t0).unwrap().clips.push(Clip {
        id: 101,
        media_id: 2,
        start: 96_000,
        len: 48_000,
        source_offset: 0,
        gain_db: 0.0,
        fade_in: 0,
        fade_out: 0,
    });
    p.ids.clip = 102;
    (p, t0, t1, 100)
}

fn clip(p: &Project, id: u64) -> &Clip {
    p.find_clip(id).unwrap().1
}

// ---------------------------------------------------------------------------

#[test]
fn move_clip_between_tracks() {
    let (mut p, t0, t1, c) = base_project();
    move_clip(&mut p, c, t1, 48_000).expect("перемещение");
    let rest: Vec<u64> = p.track(t0).unwrap().clips.iter().map(|c| c.id).collect();
    assert_eq!(rest, vec![101], "второй клип остался на исходной дорожке");
    assert_eq!(p.track(t1).unwrap().clips.len(), 1);
    let moved = clip(&p, c);
    assert_eq!(moved.start, 48_000);
    assert_eq!(moved.media_id, 1, "медиа сохраняется");
}

#[test]
fn move_clip_sorts_by_start() {
    let (mut p, _t0, t1, c) = base_project();
    move_clip(&mut p, c, t1, 200_000).unwrap();
    // переносим второй клип перед ним — порядок по позиции
    move_clip(&mut p, 101, t1, 10).unwrap();
    let starts: Vec<u64> = p.track(t1).unwrap().clips.iter().map(|c| c.start).collect();
    assert_eq!(starts, vec![10, 200_000]);
}

#[test]
fn move_clip_rejected_on_locked_track() {
    let (mut p, t0, t1, c) = base_project();

    // заблокирована исходная
    p.track_mut(t0).unwrap().locked = true;
    let before = p.clone();
    let err = move_clip(&mut p, c, t1, 0).expect_err("заблокирована");
    assert!(matches!(err, EditError::TrackLocked { .. }));
    assert!(err.to_string().contains("заблокирована"), "{err}");
    assert_eq!(p, before, "проект не изменился");

    // заблокирована целевая
    p.track_mut(t0).unwrap().locked = false;
    p.track_mut(t1).unwrap().locked = true;
    let before = p.clone();
    let err = move_clip(&mut p, c, t1, 0).expect_err("цель заблокирована");
    assert!(matches!(err, EditError::TrackLocked { .. }));
    assert_eq!(p, before);
}

#[test]
fn trim_right_respects_source_length() {
    let (mut p, _t0, _t1, c) = base_project();

    // сжать справа
    trim_clip(&mut p, c, Edge::Right, 24_000).expect("trim-in");
    assert_eq!(clip(&p, c).len, 24_000);
    assert_eq!(clip(&p, c).source_offset, 0);

    // расширить в пределах источника (48000 кадров, offset 0)
    trim_clip(&mut p, c, Edge::Right, 48_000).expect("расширение");
    assert_eq!(clip(&p, c).len, 48_000);

    // дальше конца источника — отказ
    let before = p.clone();
    let err = trim_clip(&mut p, c, Edge::Right, 48_001).expect_err("за пределами");
    assert!(matches!(err, EditError::OutOfBounds { .. }));
    assert!(err.to_string().contains("конец источника"), "{err}");
    assert_eq!(p, before);
}

#[test]
fn trim_left_adjusts_offset_and_length() {
    let (mut p, t0, _t1, c) = base_project();

    // срез слева: start 0→1000, offset 0→1000, len 48000→47000
    trim_clip(&mut p, c, Edge::Left, 1_000).expect("срез слева");
    let cl = clip(&p, c);
    assert_eq!((cl.start, cl.len, cl.source_offset), (1_000, 47_000, 1_000));

    // расширение влево: start 1000→500, offset 1000→500, len 47000→47500
    trim_clip(&mut p, c, Edge::Left, 500).expect("расширение влево");
    let cl = clip(&p, c);
    assert_eq!((cl.start, cl.len, cl.source_offset), (500, 47_500, 500));

    // упираемся в начало источника: offset ровно 0
    trim_clip(&mut p, c, Edge::Left, 0).expect("до начала источника");
    let cl = clip(&p, c);
    assert_eq!((cl.start, cl.len, cl.source_offset), (0, 48_000, 0));

    // Перемещаем клип вправо (offset остаётся 0) — теперь расширение влево
    // ушло бы левее начала источника.
    move_clip(&mut p, c, t0, 3_000).unwrap();
    let before = p.clone();
    let err = trim_clip(&mut p, c, Edge::Left, 0).expect_err("левее источника");
    assert!(matches!(err, EditError::OutOfBounds { .. }));
    assert!(
        err.to_string().contains("начала источника"),
        "сообщение: {err}"
    );
    assert_eq!(p, before);

    // правее правого края клипа (start 3000 + len 48000 = 51000)
    let err = trim_clip(&mut p, c, Edge::Left, 51_000).expect_err("правее края");
    assert!(matches!(err, EditError::OutOfBounds { .. }));
    assert_eq!(p, before);
}

#[test]
fn trim_rejected_when_media_not_decoded() {
    let (mut p, _t0, _t1, c) = base_project();
    p.media[0].project_frames = 0; // ещё не декодировано
    let err = trim_clip(&mut p, c, Edge::Right, 1_000).expect_err("нет данных");
    assert!(matches!(err, EditError::MediaNotReady { media: 1 }));
    assert!(err.to_string().contains("не декодирован"), "{err}");
}

#[test]
fn split_clip_creates_continuous_halves() {
    let (mut p, t0, _t1, c) = base_project();
    let right_id = split_clip(&mut p, c, 20_000).expect("разрез");
    let track = p.track(t0).unwrap();
    assert_eq!(track.clips.len(), 3);
    let left = clip(&p, c);
    let right = clip(&p, right_id);
    assert_eq!((left.start, left.len), (0, 20_000));
    assert_eq!((right.start, right.len), (20_000, 28_000));
    // непрерывность источника
    assert_eq!(left.source_offset + left.len, right.source_offset);
    assert_eq!(right.media_id, left.media_id);
    assert_ne!(right.id, left.id);
}

#[test]
fn split_outside_clip_rejected() {
    let (mut p, _t0, _t1, c) = base_project();
    let before = p.clone();
    for at in [0, 48_000, 500_000] {
        let err = split_clip(&mut p, c, at).expect_err("вне клипа");
        assert!(
            matches!(err, EditError::OutsideClip { .. }),
            "at={at}: {err}"
        );
    }
    // строго внутри — ок
    split_clip(&mut p, c, 1).expect("внутри");
    assert_ne!(p, before);
}

#[test]
fn duplicate_places_after_original() {
    let (mut p, t0, _t1, c) = base_project();
    let new_id = duplicate_clip(&mut p, c).expect("дублирование");
    let track = p.track(t0).unwrap();
    assert_eq!(track.clips.len(), 3);
    let orig = clip(&p, c);
    let copy = clip(&p, new_id);
    assert_eq!(copy.start, orig.start + orig.len);
    assert_eq!(copy.len, orig.len);
    assert_eq!(copy.media_id, orig.media_id);
    assert_ne!(copy.id, orig.id);
}

#[test]
fn delete_clip_keeps_media_entry() {
    let (mut p, t0, _t1, c) = base_project();
    delete_clip(&mut p, c).expect("удаление");
    assert!(p.find_clip(c).is_none());
    assert_eq!(p.track(t0).unwrap().clips.len(), 1, "соседний клип цел");
    assert_eq!(p.media.len(), 2, "записи медиа не удаляются");
}

#[test]
fn locked_track_rejects_structural_edits_but_allows_mix_controls() {
    let (mut p, t0, _t1, c) = base_project();
    p.track_mut(t0).unwrap().locked = true;
    let before = p.clone();

    assert!(trim_clip(&mut p, c, Edge::Right, 1_000).is_err());
    assert!(split_clip(&mut p, c, 1_000).is_err());
    assert!(delete_clip(&mut p, c).is_err());
    assert!(duplicate_clip(&mut p, c).is_err());
    assert!(rename_track(&mut p, t0, "Новое имя").is_err());
    assert!(
        add_clip(&mut p, t0, 1, 0, 100, 0).is_err(),
        "добавление клипа на заблокированную дорожку — отказ"
    );
    assert!(
        set_clip_gain(&mut p, c, 3.0).is_err(),
        "правка клипа на заблокированной дорожке — отказ"
    );
    assert_eq!(p, before, "ничего не изменилось");

    // Микшерные управления разрешены
    set_track_gain(&mut p, t0, -6.0).expect("gain разрешён");
    set_track_mute(&mut p, t0, true).expect("mute разрешён");
    set_track_solo(&mut p, t0, true).expect("solo разрешён");
    assert_eq!(p.track(t0).unwrap().gain_db, -6.0);
    assert!(p.track(t0).unwrap().mute && p.track(t0).unwrap().solo);

    // Разблокировка разрешена
    set_track_locked(&mut p, t0, false).expect("разблокировка");
    assert!(!p.track(t0).unwrap().locked);
    rename_track(&mut p, t0, "Теперь можно").expect("после разблокировки");
}

#[test]
fn add_clip_validates() {
    let (mut p, t0, _t1, _c) = base_project();
    let id = add_clip(&mut p, t0, 1, 300_000, 5_000, 100).expect("добавление");
    let c = clip(&p, id);
    assert_eq!((c.start, c.len, c.source_offset), (300_000, 5_000, 100));

    let err = add_clip(&mut p, t0, 999, 0, 10, 0).expect_err("нет медиа");
    assert!(matches!(err, EditError::MediaNotFound(999)));
    let err = add_clip(&mut p, t0, 1, 0, 0, 0).expect_err("нулевая длина");
    assert!(matches!(err, EditError::ZeroLength));
    let err = add_clip(&mut p, 999, 1, 0, 10, 0).expect_err("нет дорожки");
    assert!(matches!(err, EditError::TrackNotFound(999)));
}

#[test]
fn fades_and_gain_validation() {
    let (mut p, _t0, _t1, c) = base_project();
    set_clip_gain(&mut p, c, -4.5).unwrap();
    assert_eq!(clip(&p, c).gain_db, -4.5);

    set_clip_fades(&mut p, c, 1_000, 2_000).unwrap();
    assert_eq!((clip(&p, c).fade_in, clip(&p, c).fade_out), (1_000, 2_000));

    let before = p.clone();
    let err = set_clip_fades(&mut p, c, 30_000, 30_000).expect_err("сумма > длины");
    assert!(matches!(err, EditError::OutOfBounds { .. }));
    assert_eq!(p, before);
}

#[test]
fn rename_rejects_empty_name() {
    let (mut p, t0, _t1, _c) = base_project();
    let err = rename_track(&mut p, t0, "   ").expect_err("пусто");
    assert!(matches!(err, EditError::EmptyName));
    rename_track(&mut p, t0, "  Голос  ").unwrap();
    assert_eq!(p.track(t0).unwrap().name, "Голос");
}

// ---------------------------------------------------------------------------
// Отмена/повтор
// ---------------------------------------------------------------------------

#[test]
fn undo_redo_restores_exact_states() {
    let (p, t0, _t1, c) = base_project();
    let mut ed = Editor::new(p);
    let initial = ed.project.clone();
    assert!(!ed.dirty);

    ed.apply(|pr| move_clip(pr, c, t0, 555)).unwrap();
    let after_move = ed.project.clone();
    assert!(ed.dirty);
    assert_ne!(after_move, initial);

    ed.apply(|pr| trim_clip(pr, c, Edge::Right, 1_000)).unwrap();
    let after_trim = ed.project.clone();

    assert!(ed.undo());
    assert_eq!(ed.project, after_move, "откат обрезки");
    assert!(ed.undo());
    assert_eq!(ed.project, initial, "откат перемещения");
    assert!(!ed.undo(), "больше откатывать нечего");

    assert!(ed.redo());
    assert_eq!(ed.project, after_move);
    assert!(ed.redo());
    assert_eq!(ed.project, after_trim);
    assert!(!ed.redo());
}

#[test]
fn failed_op_is_atomic_and_keeps_history() {
    let (p, _t0, t1, c) = base_project();
    let mut ed = Editor::new(p);
    ed.apply(|pr| move_clip(pr, c, t1, 1_000)).unwrap();
    let depth = ed.undo_depth();

    // Заблокированная дорожка: структурная операция отклоняется.
    ed.project.track_mut(t1).unwrap().locked = true;
    let locked_state = ed.project.clone();
    let err = ed
        .apply(|pr| delete_clip(pr, c))
        .expect_err("заблокирована");
    assert!(matches!(err, EditError::TrackLocked { .. }));
    assert_eq!(ed.project, locked_state, "проект не изменился при ошибке");
    assert_eq!(ed.undo_depth(), depth, "ошибка не создаёт запись отмены");

    // Многошаговая замыкание с ошибкой: частичные изменения откатываются.
    let err = ed
        .apply(|pr| {
            set_track_mute(pr, t1, true)?;
            delete_clip(pr, c)
        })
        .expect_err("вторая шаг падает");
    assert!(matches!(err, EditError::TrackLocked { .. }));
    assert_eq!(ed.project, locked_state, "частичные изменения откачены");
    assert_eq!(ed.undo_depth(), depth);
}

#[test]
fn noop_op_creates_no_undo_entry() {
    let (p, _t0, t1, c) = base_project();
    let mut ed = Editor::new(p);
    // перемещение на ту же позицию/дорожку ничего не меняет
    let start = ed.project.find_clip(c).unwrap().1.start;
    let track_of = ed.project.find_clip(c).unwrap().0;
    ed.apply(|pr| move_clip(pr, c, track_of, start)).unwrap();
    assert!(!ed.can_undo(), "no-op не должен создавать запись отмены");
    let _ = t1;
}

#[test]
fn redo_cleared_after_new_edit() {
    let (p, _t0, t1, c) = base_project();
    let mut ed = Editor::new(p);
    ed.apply(|pr| move_clip(pr, c, t1, 100)).unwrap();
    assert!(ed.undo());
    assert!(ed.can_redo());
    ed.apply(|pr| delete_clip(pr, 101)).unwrap();
    assert!(!ed.can_redo(), "новая правка сбрасывает повтор");
}

#[test]
fn undo_limit_is_enforced() {
    let (p, _t0, _t1, _c) = base_project();
    let mut ed = Editor::new(p);
    for i in 0..(UNDO_LIMIT as u64 + 20) {
        ed.apply(|pr| {
            let t = pr.tracks[0].id;
            add_clip(pr, t, 1, 1_000_000 + i * 10, 100, 0).map(|_| ())
        })
        .unwrap();
    }
    assert_eq!(ed.undo_depth(), UNDO_LIMIT, "стек ограничен");
}
