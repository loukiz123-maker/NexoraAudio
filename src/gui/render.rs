//! Отрисовка кадра интерфейса в буфер (без X11 — тестируемо).

use crate::engine::TransportState;
use crate::export::PcmFormat;
use crate::gui::app::{export_format_rect, App, Modal, EXPORT_FORMATS};
use crate::gui::draw::{Framebuffer, Rect};
use crate::gui::layout::{modal_button_rects, modal_panel, Layout};
use crate::gui::theme::*;

pub struct Fonts {
    pub regular: crate::gui::font::Font,
    pub bold: crate::gui::font::Font,
    pub small: crate::gui::font::Font,
}

impl Fonts {
    pub fn open() -> Result<Fonts, String> {
        let (regular, bold) = crate::gui::font::default_font_paths();
        Ok(Fonts {
            regular: crate::gui::font::Font::open(&regular, 14)?,
            bold: crate::gui::font::Font::open(&bold, 14)?,
            small: crate::gui::font::Font::open(&regular, 11)?,
        })
    }
}

pub fn render(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts) {
    let layout = Layout::new(app.window.0, app.window.1);
    fb.fill(BG);

    draw_toolbar(app, fb, fonts, &layout);
    draw_ruler(app, fb, fonts, &layout);
    draw_tracks(app, fb, fonts, &layout);
    draw_playhead(app, fb, &layout);
    draw_drag_ghost(app, fb, &layout);
    draw_status(app, fb, fonts, &layout);
    draw_transport(app, fb, fonts, &layout);

    if !matches!(app.modal, Modal::None) {
        draw_modal(app, fb, fonts);
    }
}

fn hovered(app: &App, r: Rect) -> bool {
    r.contains(app.mouse.0, app.mouse.1)
}

fn button(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, r: Rect, label: &str, primary: bool) {
    let bg = if hovered(app, r) {
        if primary {
            ACCENT
        } else {
            PANEL_LIGHT
        }
    } else if primary {
        ACCENT_DIM
    } else {
        PANEL
    };
    fb.fill_rect(r, bg);
    fb.stroke_rect(r, if primary { ACCENT } else { BORDER });
    let tw = fonts.regular.measure(label);
    let tx = r.x + (r.w - tw) / 2;
    let ty = r.y + (r.h - fonts.regular.px) / 2 - 1;
    fb.text(tx, ty, label, TEXT, &mut fonts.regular);
}

// ---------------------------------------------------------------------------
// Панель инструментов
// ---------------------------------------------------------------------------

fn draw_toolbar(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, layout: &Layout) {
    fb.fill_rect(layout.toolbar(), PANEL);
    fb.hline(0, layout.w - 1, layout.toolbar().bottom() - 1, BORDER);

    for (rect, action) in layout.toolbar_buttons() {
        use crate::gui::layout::ToolbarAction::*;
        let label = match action {
            Import => "Импорт",
            Open => "Открыть",
            Save => "Сохранить",
            Export => "Экспорт",
            Play => {
                if app.transport.state() == TransportState::Playing {
                    "⏸ Пауза"
                } else {
                    "▶ Игровать"
                }
            }
            Stop => "⏹ Стоп",
            Undo => "↶",
            Redo => "↷",
            Help => "?",
        };
        let enabled = match action {
            Undo => app.editor.can_undo(),
            Redo => app.editor.can_redo(),
            _ => true,
        };
        let bg = if !enabled {
            PANEL
        } else if hovered(app, rect) {
            PANEL_LIGHT
        } else {
            PANEL
        };
        fb.fill_rect(rect, bg);
        fb.stroke_rect(rect, BORDER);
        let color = if enabled { TEXT } else { TEXT_DIM };
        let tw = fonts.regular.measure(label);
        fb.text(
            rect.x + (rect.w - tw) / 2,
            rect.y + (rect.h - fonts.regular.px) / 2 - 1,
            label,
            color,
            &mut fonts.regular,
        );
    }

    // Справа: название проекта + устройство.
    let name = if app.editor.dirty {
        format!("{} *", app.editor.project.name)
    } else {
        app.editor.project.name.clone()
    };
    let right_x = layout.w - 12;
    let dev = &app.device_info;
    if !dev.is_empty() {
        let w = fonts.small.measure(dev);
        fb.text(right_x - w, 12, dev, TEXT_DIM, &mut fonts.small);
    }
    let w = fonts.regular.measure(&name);
    let dev_w = if dev.is_empty() {
        0
    } else {
        fonts.small.measure(dev) + 16
    };
    fb.text(
        right_x - dev_w - w - 16,
        11,
        &name,
        TEXT,
        &mut fonts.regular,
    );
}

// ---------------------------------------------------------------------------
// Линейка
// ---------------------------------------------------------------------------

fn draw_ruler(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, layout: &Layout) {
    let r = layout.ruler();
    fb.fill_rect(r, RULER);
    fb.hline(0, layout.w - 1, r.bottom() - 1, BORDER);
    let rate_u = app.sample_rate() as u64;
    let rate = rate_u as f64;
    let pps = app.px_per_sec;

    // Шаг подписей: чтобы крупная риска была ≥60px.
    let mut step = 1u64;
    for cand in [1u64, 2, 5, 10, 15, 30, 60, 120, 300] {
        step = cand;
        if cand as f64 * pps >= 60.0 {
            break;
        }
    }
    let first_frame = app.view_start;
    let span_frames = ((layout.w - HEADER_W) as f64 / pps * rate) as u64 + step * rate_u;
    let end_frame = first_frame + span_frames;
    let first_sec = first_frame / rate_u;
    let last_sec = end_frame / rate_u + 1;

    for sec in first_sec..=last_sec {
        let frame = sec * rate_u;
        let x = layout.frame_to_x(frame, app.view_start, pps, rate as u32);
        if x < HEADER_W - 1 || x >= layout.w {
            continue;
        }
        let major = sec % step == 0;
        let tick_h = if major { r.h } else { r.h / 2 };
        fb.vline(
            x,
            r.bottom() - tick_h,
            r.bottom() - 1,
            if major { BORDER } else { 0xFF2C313A },
        );
        if major {
            let label = format!("{}:{:02}", sec / 60, sec % 60);
            fb.text(x + 3, r.y + 3, &label, TEXT_DIM, &mut fonts.small);
        }
    }
    // Начало шапки дорожек.
    fb.fill_rect(Rect::new(0, r.y, HEADER_W, r.h), PANEL);
    fb.vline(HEADER_W - 1, r.y, r.bottom() - 1, BORDER);
    fb.text(6, r.y + 3, "Дорожки", TEXT_DIM, &mut fonts.small);
}

// ---------------------------------------------------------------------------
// Дорожки и клипы
// ---------------------------------------------------------------------------

fn draw_tracks(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, layout: &Layout) {
    let total = app.editor.project.tracks.len();
    let visible = app.visible_tracks();
    let peaks = app.media.snapshot_peaks();

    for i in 0..visible {
        let track = &app.editor.project.tracks[i];
        let row = layout.track_row(i as i32);
        let lane = layout.lane(i as i32);
        let header = layout.header(i as i32);

        // Фон дорожки.
        let row_bg = if i % 2 == 0 { PANEL } else { 0xFF191C22 };
        fb.fill_rect(row, row_bg);
        fb.hline(0, layout.w - 1, row.bottom() - 1, 0xFF242830);

        // Шапка.
        fb.fill_rect(
            header,
            if app.selection.track == Some(track.id) {
                0xFF232A3A
            } else {
                PANEL_LIGHT
            },
        );
        fb.vline(header.right() - 1, row.y, row.bottom() - 1, BORDER);
        let name_color = if track.locked { WARN } else { TEXT };
        fb.text_ellipsis(
            header.x + 6,
            header.y + 6,
            &track.name,
            header.w - 12,
            name_color,
            &mut fonts.regular,
        );
        let gain = format!("{:+.1} дБ", track.gain_db);
        fb.text(
            header.x + 6,
            header.y + 26,
            &gain,
            TEXT_DIM,
            &mut fonts.small,
        );

        // Кнопки M/S/L.
        for (rect, action) in layout.header_buttons(i as i32) {
            use crate::gui::layout::HeaderAction::*;
            let (label, on) = match action {
                Mute => ("M", track.mute),
                Solo => ("S", track.solo),
                Lock => ("L", track.locked),
            };
            let bg = if on {
                match action {
                    Mute => 0xFFB06A2F,
                    Solo => ACCENT_DIM,
                    Lock => 0xFF8A3A33,
                }
            } else if hovered(app, rect) {
                PANEL
            } else {
                0xFF20242C
            };
            fb.fill_rect(rect, bg);
            fb.stroke_rect(rect, BORDER);
            fb.text(
                rect.x + (rect.w - fonts.small.measure(label)) / 2,
                rect.y + 3,
                label,
                if on { TEXT } else { TEXT_DIM },
                &mut fonts.small,
            );
        }

        // Лана с клипами.
        fb.fill_rect(lane, 0xFF10131A);
        for clip in &track.clips {
            let x0 = layout.frame_to_x(
                clip.start,
                app.view_start,
                app.px_per_sec,
                app.sample_rate(),
            );
            let x1 = layout.frame_to_x(
                clip.start + clip.len,
                app.view_start,
                app.px_per_sec,
                app.sample_rate(),
            );
            if x1 < lane.x || x0 > lane.right() {
                continue;
            }
            let cx0 = x0.max(lane.x);
            let cx1 = x1.min(lane.right());
            let cr = Rect::new(cx0, lane.y + 6, (cx1 - cx0).max(1), lane.h - 12);
            let base = if i % 2 == 0 { CLIP_A } else { CLIP_B };
            fb.fill_rect(cr, base);
            fb.stroke_rect(cr, BORDER);

            // Волна из пиков.
            if let Some(peaks) = peaks.get(&clip.media_id) {
                draw_waveform(app, fb, layout, clip, peaks, cr);
            }

            // Выделение.
            if app.selection.clip == Some(clip.id) {
                fb.stroke_rect(cr, CLIP_SELECTED);
                fb.stroke_rect(
                    Rect::new(cr.x + 1, cr.y + 1, cr.w - 2, cr.h - 2),
                    CLIP_SELECTED,
                );
            }

            // Подпись — имя медиа.
            let mname = app
                .editor
                .project
                .media
                .iter()
                .find(|m| m.id == clip.media_id)
                .map(|m| {
                    m.path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| m.path.display().to_string())
                })
                .unwrap_or_else(|| format!("клик #{}", clip.id));
            fb.text_ellipsis(cr.x + 4, cr.y + 2, &mname, cr.w - 8, TEXT, &mut fonts.small);
        }

        // Пустая лана — подсказка один раз на первой дорожке.
        if i == 0 && track.clips.is_empty() {
            fb.text(
                lane.x + 12,
                lane.y + lane.h / 2 - 6,
                "Ctrl+I — импорт аудиофайла (или кнопка «Импорт»)",
                0xFF5A6070,
                &mut fonts.regular,
            );
        }
    }

    // Область ниже видимых дорожек.
    let used_bottom = layout.tracks_top() + (visible as i32) * TRACK_H;
    if used_bottom < layout.content_bottom() {
        fb.fill_rect(
            Rect::new(
                0,
                used_bottom,
                layout.w,
                layout.content_bottom() - used_bottom,
            ),
            BG,
        );
        if visible < total {
            fb.text(
                8,
                used_bottom + 6,
                &format!("…ещё дорожек: {} (прокрутки нет)", total - visible),
                TEXT_DIM,
                &mut fonts.small,
            );
        }
    }
}

fn draw_waveform(
    app: &App,
    fb: &mut Framebuffer,
    layout: &Layout,
    clip: &crate::project::Clip,
    peaks: &std::sync::Arc<crate::media::Peaks>,
    cr: Rect,
) {
    let rate = app.sample_rate();
    let px_per_frame = app.px_per_sec / rate as f64;
    if px_per_frame <= 0.0 {
        return;
    }
    let center = cr.y + cr.h / 2;
    let half = (cr.h / 2 - 6).max(2);
    let bucket_len = peaks.bucket.max(1) as f64;
    let n_buckets = peaks.buckets();
    let ch = peaks.channels.max(1);

    let x_end = cr.right();
    let mut x = cr.x;
    while x < x_end {
        // Кадр проекта под пикселем → источник.
        let frame = if x >= layout.frame_to_x(clip.start, app.view_start, app.px_per_sec, rate) {
            let rel = x as f64
                - layout.frame_to_x(clip.start, app.view_start, app.px_per_sec, rate) as f64;
            clip.start + (rel / app.px_per_sec * rate as f64) as u64
        } else {
            clip.start
        };
        let src = clip.source_offset + frame.saturating_sub(clip.start);
        let b = (src as f64 / bucket_len) as usize;
        if b >= n_buckets {
            break;
        }
        let mut amp = 0i32;
        for c in 0..ch {
            let mx = peaks.max_at(b, c).abs();
            let mn = peaks.min_at(b, c).abs();
            amp = amp.max(mx.max(mn) as i32);
        }
        let h = (amp as f64 / 32767.0 * half as f64) as i32;
        if h > 0 {
            fb.vline(x, center - h, center + h, WAVEFORM);
        }
        x += 1;
    }
}

fn draw_playhead(app: &App, fb: &mut Framebuffer, layout: &Layout) {
    let pos = app.transport.position();
    let x = layout.frame_to_x(pos, app.view_start, app.px_per_sec, app.sample_rate());
    if x < HEADER_W || x >= layout.w {
        return;
    }
    let area = layout.tracks_area();
    fb.vline(x, area.y, area.bottom() - 1, PLAYHEAD);
    // Ручка на линейке.
    let r = layout.ruler();
    for dy in 0..8 {
        let w = dy.min(7 - dy);
        fb.hline(x - w, x + w, r.y + dy, PLAYHEAD);
    }
}

fn draw_drag_ghost(app: &App, fb: &mut Framebuffer, layout: &Layout) {
    let Some(drag) = app.drag else { return };
    if drag.delta == 0 {
        return;
    }
    let Some(idx) = app
        .editor
        .project
        .tracks
        .iter()
        .position(|t| t.id == drag.track_id)
    else {
        return;
    };
    if idx >= app.visible_tracks() {
        return;
    }
    let Some(clip) = app.editor.project.tracks[idx]
        .clips
        .iter()
        .find(|c| c.id == drag.clip_id)
    else {
        return;
    };
    let new_start = (clip.start as i64 + drag.delta).max(0) as u64;
    let x0 = layout.frame_to_x(new_start, app.view_start, app.px_per_sec, app.sample_rate());
    let x1 = layout.frame_to_x(
        new_start + clip.len,
        app.view_start,
        app.px_per_sec,
        app.sample_rate(),
    );
    let lane = layout.lane(idx as i32);
    let r = Rect::new(x0, lane.y + 6, (x1 - x0).max(1), lane.h - 12);
    fb.stroke_rect(r, ACCENT);
    fb.stroke_rect(Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2), ACCENT);
}

// ---------------------------------------------------------------------------
// Нижние панели
// ---------------------------------------------------------------------------

fn fmt_time(frames: u64, rate: u32) -> String {
    let rate = rate.max(1) as u64;
    let total_ms = frames * 1000 / rate;
    let m = total_ms / 60_000;
    let s = (total_ms / 1000) % 60;
    let d = (total_ms / 100) % 10;
    format!("{m}:{s:02}.{d}")
}

fn draw_status(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, layout: &Layout) {
    let r = layout.status();
    fb.fill_rect(r, PANEL);
    fb.hline(0, layout.w - 1, r.y, BORDER);

    // Прогресс справа.
    let mut text_w_limit = r.w - 20;
    if let Some((label, frac)) = &app.progress {
        let bar_w = 180;
        let bx = r.right() - 12 - bar_w;
        fb.fill_rect(Rect::new(bx + 40, r.y + 6, bar_w, 14), 0xFF10131A);
        let fw = (bar_w as f32 * frac.clamp(0.0, 1.0)) as i32;
        fb.fill_rect(Rect::new(bx + 40, r.y + 6, fw.max(1), 14), ACCENT);
        let pct = format!("{} {:3.0}%", label, frac * 100.0);
        let pw = fonts.small.measure(&pct);
        fb.text(bx + 32 - pw, r.y + 6, &pct, TEXT, &mut fonts.small);
        text_w_limit = bx - 12;
    }
    fb.text_ellipsis(
        10,
        r.y + 5,
        &app.status,
        text_w_limit.max(50),
        TEXT,
        &mut fonts.small,
    );
}

fn draw_transport(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, layout: &Layout) {
    let r = layout.transport();
    fb.fill_rect(r, PANEL);
    fb.hline(0, layout.w - 1, r.y, BORDER);

    let rate = app.sample_rate();
    let pos = app.transport.position();
    let end = app.editor.project.end_frame();
    let time = format!("{} / {}", fmt_time(pos, rate), fmt_time(end, rate));
    fb.text(r.x + 12, r.y + 8, &time, TEXT, &mut fonts.bold);

    let state = match app.transport.state() {
        TransportState::Playing => ("▶ воспроизведение", OK),
        TransportState::Paused => ("⏸ пауза", WARN),
        TransportState::Stopped => ("⏹ остановлено", TEXT_DIM),
    };
    fb.text(r.x + 12, r.y + 30, state.0, state.1, &mut fonts.small);

    // Мастер-метр.
    let mx = r.x + 230;
    fb.text(mx, r.y + 6, "Мастер", TEXT_DIM, &mut fonts.small);
    let bar_w = 320;
    let peak = app.meters.master_peak();
    fb.fill_rect(Rect::new(mx, r.y + 22, bar_w, 16), 0xFF10131A);
    let fill = ((peak * bar_w as f32) as i32).clamp(0, bar_w);
    let color = if peak > 0.98 {
        DANGER
    } else if peak > 0.7 {
        WARN
    } else {
        OK
    };
    fb.fill_rect(
        Rect::new(mx, r.y + 22, fill.max(if peak > 0.0 { 1 } else { 0 }), 16),
        color,
    );
    if app.clip_flash > 0 {
        fb.text(mx + bar_w + 10, r.y + 22, "CLIP", DANGER, &mut fonts.bold);
    }
    let db = if peak > 0.0 {
        20.0 * peak.log10()
    } else {
        -90.0
    };
    fb.text(
        mx + bar_w + 10,
        r.y + 6,
        &format!("{db:+.1} дБ"),
        TEXT_DIM,
        &mut fonts.small,
    );

    // Справа — масштаб и подсказка.
    let zoom = format!("{} px/с", app.px_per_sec as u64);
    let zw = fonts.small.measure(&zoom);
    fb.text(
        r.right() - 12 - zw,
        r.y + 6,
        &zoom,
        TEXT_DIM,
        &mut fonts.small,
    );
    let hint = "F1 — справка";
    let hw = fonts.small.measure(hint);
    fb.text(
        r.right() - 12 - hw,
        r.y + 28,
        hint,
        TEXT_DIM,
        &mut fonts.small,
    );
}

// ---------------------------------------------------------------------------
// Модальные окна
// ---------------------------------------------------------------------------

fn draw_modal(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts) {
    // Затемнение.
    fb.fill_rect_blend(Rect::new(0, 0, app.window.0, app.window.1), 0x99000000);
    let panel = modal_panel(app.window);
    fb.fill_rect(panel, PANEL_LIGHT);
    fb.stroke_rect(panel, BORDER);

    let (tx, ty) = (panel.x + 16, panel.y + 14);

    match &app.modal {
        Modal::None => {}
        Modal::Help => {
            fb.text(tx, ty, "Горячие клавиши", TEXT, &mut fonts.bold);
            let lines = [
                "Пробел — воспроизведение/пауза      Home/End — в начало/конец",
                "←/→ — перемотка (Shift — по кадру)  ↑/↓ — выбор дорожки",
                "S — разрез на курсоре              D — дублировать клип",
                "Del — удалить клип                 M/L — mute/блокировка",
                "+/− — громкость дорожки            Ctrl+T — новая дорожка",
                "Ctrl+Z / Ctrl+Y — отмена/повтор    PageUp/Down — масштаб",
                "Ctrl+I — импорт                    Ctrl+O — открыть",
                "Ctrl+S — сохранить                 Ctrl+E — экспорт",
                "Клик по клипу — выбрать; перетаскивание — перемещение",
                "Клик по линейке — перемотка; Esc — снять выделение",
            ];
            for (i, line) in lines.iter().enumerate() {
                fb.text(tx, ty + 30 + (i as i32) * 18, line, TEXT, &mut fonts.small);
            }
        }
        Modal::Input { kind, title, value } => {
            fb.text(tx, ty, title, TEXT, &mut fonts.bold);
            let label = match kind {
                crate::gui::app::InputKind::Import => "Путь к аудиофайлу:",
                crate::gui::app::InputKind::Open => "Путь к проекту (.nexora.json):",
                crate::gui::app::InputKind::Save => "Куда сохранить:",
            };
            fb.text(tx, ty + 30, label, TEXT_DIM, &mut fonts.small);
            draw_input(app, fb, fonts, panel, value);
        }
        Modal::Export { path, format_idx } => {
            fb.text(tx, ty, "Экспорт в WAV", TEXT, &mut fonts.bold);
            fb.text(tx, ty + 30, "Путь к файлу:", TEXT_DIM, &mut fonts.small);
            draw_input(app, fb, fonts, panel, path);
            let fmt = EXPORT_FORMATS
                .get(*format_idx)
                .copied()
                .unwrap_or(PcmFormat::Pcm16);
            let rect = export_format_rect(panel);
            let label = format!("Формат: {}  (Tab — сменить)", fmt.label());
            let bg = if hovered(app, rect) {
                PANEL
            } else {
                0xFF20242C
            };
            fb.fill_rect(rect, bg);
            fb.stroke_rect(rect, if hovered(app, rect) { ACCENT } else { BORDER });
            fb.text(rect.x + 8, rect.y + 5, &label, TEXT, &mut fonts.small);
        }
        Modal::Confirm { title, message, .. } => {
            fb.text(tx, ty, title, TEXT, &mut fonts.bold);
            for (i, line) in message.split('\n').enumerate() {
                fb.text_ellipsis(
                    tx,
                    ty + 30 + (i as i32) * 20,
                    line,
                    panel.w - 32,
                    TEXT,
                    &mut fonts.regular,
                );
            }
        }
    }

    // Кнопки.
    let labels = app.modal.button_labels();
    let rects = modal_button_rects(panel, labels.len());
    for (label, rect) in labels.iter().zip(rects) {
        let primary = *label == "ОК" || *label == "Да" || *label == "Экспорт";
        button(app, fb, fonts, rect, label, primary);
    }
}

fn draw_input(app: &App, fb: &mut Framebuffer, fonts: &mut Fonts, panel: Rect, value: &str) {
    use crate::gui::layout::modal_input_rect;
    let rect = modal_input_rect(panel);
    fb.fill_rect(rect, 0xFF10131A);
    fb.stroke_rect(rect, if hovered(app, rect) { ACCENT } else { BORDER });
    let text = if value.is_empty() {
        "введите путь…".to_string()
    } else {
        format!("{value}_")
    };
    let color = if value.is_empty() { TEXT_DIM } else { TEXT };
    fb.text_ellipsis(
        rect.x + 8,
        rect.y + 8,
        &text,
        rect.w - 16,
        color,
        &mut fonts.regular,
    );
}
