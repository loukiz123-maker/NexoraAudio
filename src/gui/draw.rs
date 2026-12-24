//! Прямоугольники и программный рендер в ARGB-кадровый буфер.
//! Не зависит от X11 — полностью тестируется без дисплея.

use crate::gui::font::Font;
use crate::gui::theme::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// Прямоугольник, вписанный с отступом.
    pub fn inset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2 * dx).max(0),
            (self.h - 2 * dy).max(0),
        )
    }
}

/// Кадровый буфер RGB (0xAARRGGBB), one-to-one с XImage после конвертации.
pub struct Framebuffer {
    pub w: i32,
    pub h: i32,
    pub px: Vec<Color>,
}

impl Framebuffer {
    pub fn new(w: i32, h: i32) -> Framebuffer {
        Framebuffer {
            w,
            h,
            px: vec![0; (w * h) as usize],
        }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        if w == self.w && h == self.h {
            return;
        }
        self.w = w;
        self.h = h;
        self.px = vec![0; (w.max(0) * h.max(0)) as usize];
    }

    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: Color) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        self.px[(y * self.w + x) as usize] = c;
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> Color {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0;
        }
        self.px[(y * self.w + x) as usize]
    }

    /// Альфа-смешивание src поверх dst (src alpha в байте AA).
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, src: Color) {
        let a = src >> 24;
        if a == 0 {
            return;
        }
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let idx = (y * self.w + x) as usize;
        if a == 0xFF {
            self.px[idx] = src;
            return;
        }
        let dst = self.px[idx];
        let ia = 255 - a;
        let dr = (dst >> 16) & 0xFF;
        let dg = (dst >> 8) & 0xFF;
        let db = dst & 0xFF;
        let sr = (src >> 16) & 0xFF;
        let sg = (src >> 8) & 0xFF;
        let sb = src & 0xFF;
        let r = (sr * a + dr * ia) / 255;
        let g = (sg * a + dg * ia) / 255;
        let b = (sb * a + db * ia) / 255;
        self.px[idx] = 0xFF00_0000 | (r << 16) | (g << 8) | b;
    }

    pub fn fill(&mut self, c: Color) {
        self.px.fill(c);
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        let x0 = r.x.max(0);
        let y0 = r.y.max(0);
        let x1 = r.right().min(self.w);
        let y1 = r.bottom().min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            let row = (y * self.w) as usize;
            for x in x0..x1 {
                self.px[row + x as usize] = c;
            }
        }
    }

    /// Заливка с альфа-смешиванием.
    pub fn fill_rect_blend(&mut self, r: Rect, c: Color) {
        let x0 = r.x.max(0);
        let y0 = r.y.max(0);
        let x1 = r.right().min(self.w);
        let y1 = r.bottom().min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend(x, y, c);
            }
        }
    }

    pub fn stroke_rect(&mut self, r: Rect, c: Color) {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        for x in r.x..r.right() {
            self.put(x, r.y, c);
            self.put(x, r.bottom() - 1, c);
        }
        for y in r.y..r.bottom() {
            self.put(r.x, y, c);
            self.put(r.right() - 1, y, c);
        }
    }

    pub fn hline(&mut self, x0: i32, x1: i32, y: i32, c: Color) {
        for x in x0.min(x1)..=x0.max(x1) {
            self.put(x, y, c);
        }
    }

    pub fn vline(&mut self, x: i32, y0: i32, y1: i32, c: Color) {
        for y in y0.min(y1)..=y0.max(y1) {
            self.put(x, y, c);
        }
    }

    /// Текст с помощью шрифта (левый верхний угол задаёт базовую линию y).
    pub fn text(&mut self, x: i32, y: i32, s: &str, color: Color, font: &mut Font) {
        font.draw(self, x, y, s, color);
    }

    /// Ширина строки тем же шрифтом (для центрирования).
    pub fn text_width(&self, s: &str, font: &mut Font) -> i32 {
        font.measure(s)
    }

    /// Текст, обрезанный по ширине с многоточием.
    pub fn text_ellipsis(
        &mut self,
        x: i32,
        y: i32,
        s: &str,
        max_w: i32,
        color: Color,
        font: &mut Font,
    ) {
        if font.measure(s) <= max_w {
            self.text(x, y, s, color, font);
            return;
        }
        let mut out = String::new();
        for ch in s.chars() {
            let cand = format!("{out}{ch}…");
            if font.measure(&cand) > max_w {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        self.text(x, y, &out, color, font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_contains_and_inset() {
        let r = Rect::new(10, 10, 100, 50);
        assert!(r.contains(10, 10));
        assert!(r.contains(109, 59));
        assert!(!r.contains(110, 10));
        assert!(!r.contains(10, 60));
        let i = r.inset(5, 5);
        assert_eq!(i, Rect::new(15, 15, 90, 40));
    }

    #[test]
    fn fill_and_put_respect_bounds() {
        let mut fb = Framebuffer::new(20, 10);
        fb.fill_rect(Rect::new(-5, -5, 100, 100), 0xFF112233);
        assert_eq!(fb.get(0, 0), 0xFF112233);
        assert_eq!(fb.get(19, 9), 0xFF112233);
        fb.put(100, 100, 0xFFFF0000); // вне экрана — не паникует
        assert_eq!(fb.get(0, 0), 0xFF112233);
    }

    #[test]
    fn blend_overwrites_and_composites() {
        let mut fb = Framebuffer::new(4, 4);
        fb.fill(0xFF000000);
        fb.blend(1, 1, 0xFFFF0000); // непрозрачный
        assert_eq!(fb.get(1, 1), 0xFFFF0000);
        fb.fill(0xFF000000);
        fb.blend(1, 1, 0x80FFFFFF); // 50% белый поверх чёрного → серый
        let v = fb.get(1, 1);
        let r = (v >> 16) & 0xFF;
        let g = (v >> 8) & 0xFF;
        let b = v & 0xFF;
        assert!(
            (r as i32 - 128).abs() <= 1 && r == g && g == b,
            "{r} {g} {b}"
        );
        fb.blend(2, 2, 0x00FFFFFF); // alpha=0 — не трогает
        assert_eq!(fb.get(2, 2), 0xFF000000);
    }

    #[test]
    fn stroke_and_lines() {
        let mut fb = Framebuffer::new(10, 10);
        fb.stroke_rect(Rect::new(2, 2, 5, 5), 0xFFFFFFFF);
        assert_eq!(fb.get(2, 2), 0xFFFFFFFF);
        assert_eq!(fb.get(6, 6), 0xFFFFFFFF);
        assert_eq!(fb.get(3, 3), 0); // внутри пусто
        fb.vline(0, 0, 9, 0xFF00FF00);
        assert_eq!(fb.get(0, 9), 0xFF00FF00);
        fb.hline(0, 9, 5, 0xFF0000FF);
        assert_eq!(fb.get(9, 5), 0xFF0000FF);
    }
}
