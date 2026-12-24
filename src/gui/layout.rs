//! Геометрия окна: общая для рендера и обработки кликов (единый источник).

use crate::gui::draw::Rect;
use crate::gui::theme::*;

#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
}

/// Действия панели инструментов.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Import,
    Open,
    Save,
    Export,
    Play,
    Stop,
    Undo,
    Redo,
    Help,
}

/// Кнопки в шапке дорожки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderAction {
    Mute,
    Solo,
    Lock,
}

/// Кнопки модального окна (индексы совпадают в рендере и обработчике).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalButton {
    Primary,
    Secondary,
    /// Кнопка циклического выбора (формат экспорта).
    Cycle,
}

impl Layout {
    pub fn new(w: i32, h: i32) -> Layout {
        Layout { w, h }
    }

    pub fn toolbar(&self) -> Rect {
        Rect::new(0, 0, self.w, TOOLBAR_H)
    }

    pub fn ruler(&self) -> Rect {
        Rect::new(0, TOOLBAR_H, self.w, RULER_H)
    }

    pub fn tracks_top(&self) -> i32 {
        TOOLBAR_H + RULER_H
    }

    /// Низ области дорожек (выше строки состояния).
    pub fn content_bottom(&self) -> i32 {
        (self.h - STATUS_H - TRANSPORT_H).max(self.tracks_top())
    }

    pub fn status(&self) -> Rect {
        Rect::new(0, self.h - STATUS_H - TRANSPORT_H, self.w, STATUS_H)
    }

    pub fn transport(&self) -> Rect {
        Rect::new(0, self.h - TRANSPORT_H, self.w, TRANSPORT_H)
    }

    pub fn tracks_area(&self) -> Rect {
        Rect::new(
            0,
            self.tracks_top(),
            self.w,
            self.content_bottom() - self.tracks_top(),
        )
    }

    pub fn track_row(&self, index: i32) -> Rect {
        Rect::new(0, self.tracks_top() + index * TRACK_H, self.w, TRACK_H)
    }

    pub fn header(&self, index: i32) -> Rect {
        Rect::new(0, self.tracks_top() + index * TRACK_H, HEADER_W, TRACK_H)
    }

    pub fn lane(&self, index: i32) -> Rect {
        Rect::new(
            HEADER_W,
            self.tracks_top() + index * TRACK_H,
            (self.w - HEADER_W).max(0),
            TRACK_H,
        )
    }

    /// Сколько дорожек помещается.
    pub fn visible_tracks(&self, total: usize) -> usize {
        let avail = (self.content_bottom() - self.tracks_top()).max(0) as usize;
        total.min(avail / TRACK_H as usize)
    }

    pub fn track_index_at(&self, y: i32) -> Option<i32> {
        if y < self.tracks_top() || y >= self.content_bottom() {
            return None;
        }
        Some((y - self.tracks_top()) / TRACK_H)
    }

    /// Кнопки панели инструментов слева направо.
    pub fn toolbar_buttons(&self) -> Vec<(Rect, ToolbarAction)> {
        const ITEMS: [(ToolbarAction, &str); 9] = [
            (ToolbarAction::Import, "Импорт"),
            (ToolbarAction::Open, "Открыть"),
            (ToolbarAction::Save, "Сохранить"),
            (ToolbarAction::Export, "Экспорт"),
            (ToolbarAction::Play, "▶/⏸"),
            (ToolbarAction::Stop, "⏹"),
            (ToolbarAction::Undo, "↶"),
            (ToolbarAction::Redo, "↷"),
            (ToolbarAction::Help, "?"),
        ];
        let mut x = 6;
        let mut out = Vec::new();
        for (action, label) in ITEMS {
            let w = if label.len() > 2 { 92 } else { 40 };
            out.push((Rect::new(x, 6, w, 28), action));
            x += w + 4;
        }
        out
    }

    /// Кнопки M/S/L в шапке дорожки.
    pub fn header_buttons(&self, index: i32) -> Vec<(Rect, HeaderAction)> {
        let row = self.header(index);
        let y = row.y + TRACK_H - 26;
        vec![
            (Rect::new(row.x + 6, y, 30, 20), HeaderAction::Mute),
            (Rect::new(row.x + 40, y, 30, 20), HeaderAction::Solo),
            (Rect::new(row.x + 74, y, 30, 20), HeaderAction::Lock),
        ]
    }

    /// Кадр под координатой x на линейке.
    pub fn ruler_frame(&self, x: i32, view_start: u64, px_per_sec: f64, rate: u32) -> u64 {
        let rel = (x as f64 - HEADER_W as f64).max(0.0);
        let secs = rel / px_per_sec;
        let frame = view_start as f64 + secs * rate as f64;
        frame.max(0.0) as u64
    }

    /// Экранная позиция кадра (учитывает прокрутку).
    pub fn frame_to_x(&self, frame: u64, view_start: u64, px_per_sec: f64, rate: u32) -> i32 {
        let d = frame as f64 - view_start as f64;
        (HEADER_W as f64 + d / rate as f64 * px_per_sec) as i32
    }
}

// ---------------------------------------------------------------------------
// Модальные окна
// ---------------------------------------------------------------------------

/// Панель модального окна (по центру).
pub fn modal_panel(window: (i32, i32)) -> Rect {
    let (w, h) = window;
    let pw = 560;
    let ph = 220;
    Rect::new(((w - pw) / 2).max(0), ((h - ph) / 2).max(0), pw, ph)
}

/// Ряд кнопок модального окна: слева направо, у правого края панели.
pub fn modal_button_rects(panel: Rect, labels_len: usize) -> Vec<Rect> {
    let bw = 116;
    let bh = 32;
    let gap = 10;
    let mut x = panel.right() - 12 - bw;
    let mut out = Vec::with_capacity(labels_len);
    for _ in 0..labels_len {
        out.push(Rect::new(x, panel.bottom() - 12 - bh, bw, bh));
        x -= bw + gap;
    }
    out.reverse(); // слева направо
    out
}

/// Поле ввода модального окна.
pub fn modal_input_rect(panel: Rect) -> Rect {
    Rect::new(panel.x + 16, panel.y + 96, panel.w - 32, 34)
}

/// Строки текста модального окна (заголовок + сообщение).
pub fn modal_text_lines(panel: Rect) -> (i32, i32) {
    (panel.x + 16, panel.y + 44)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_partitions_window() {
        let l = Layout::new(1280, 800);
        assert_eq!(l.toolbar().bottom(), TOOLBAR_H);
        assert_eq!(l.ruler().y, TOOLBAR_H);
        assert_eq!(l.tracks_top(), TOOLBAR_H + RULER_H);
        assert_eq!(l.status().bottom() + TRANSPORT_H, 800);
        assert_eq!(l.transport().bottom(), 800);
        assert!(l.content_bottom() < l.status().y + 1);
    }

    #[test]
    fn track_hit_testing() {
        let l = Layout::new(1280, 800);
        let top = l.tracks_top();
        assert_eq!(l.track_index_at(top), Some(0));
        assert_eq!(l.track_index_at(top + TRACK_H - 1), Some(0));
        assert_eq!(l.track_index_at(top + TRACK_H), Some(1));
        assert!(l.track_index_at(l.content_bottom() - 1).is_some());
        assert_eq!(l.track_index_at(l.ruler().y), None);
        assert_eq!(l.track_index_at(799), None);
    }

    #[test]
    fn toolbar_buttons_do_not_overlap() {
        let l = Layout::new(1280, 800);
        let btns = l.toolbar_buttons();
        assert_eq!(btns.len(), 9);
        for w in btns.windows(2) {
            assert!(w[0].0.right() <= w[1].0.x, "кнопки пересекаются");
        }
    }

    #[test]
    fn frame_mapping_roundtrip() {
        let l = Layout::new(1280, 800);
        let rate = 48_000u32;
        let view = 48_000u64; // 1 с
        let pps = 80.0;
        let x = l.frame_to_x(72_000, view, pps, rate); // 1.5 с → +40px
        assert_eq!(x, HEADER_W + 40);
        let back = l.ruler_frame(x, view, pps, rate);
        assert!((back as i64 - 72_000).abs() <= 600, "{back}");
        // Левее шапки → прижимается к началу области линейки.
        assert_eq!(l.ruler_frame(0, 0, pps, rate), 0);
    }

    #[test]
    fn modal_geometry_centred() {
        let panel = modal_panel((1280, 800));
        assert_eq!(panel.w, 560);
        assert!(panel.x > 0 && panel.right() < 1280);
        let btns = modal_button_rects(panel, 2);
        assert_eq!(btns.len(), 2);
        assert!(btns[0].x < btns[1].x);
        for b in &btns {
            assert!(panel.contains(b.x, b.y));
            assert!(panel.contains(b.right() - 1, b.bottom() - 1));
        }
        let input = modal_input_rect(panel);
        assert!(panel.contains(input.x, input.y));
    }
}
