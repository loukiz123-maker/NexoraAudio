//! Растеризация шрифтов через FreeType (dlopen, без заголовков системы).
//!
//! Раскладки структур сверены с заголовками freetype 2.13
//! (`FT_FaceRec.glyph` → смещение 152, `FT_GlyphSlotRec.bitmap` → 152..200,
//! `advance.x` → 128) — поля описаны явно, компилятор считает смещения.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// dlopen
// ---------------------------------------------------------------------------

const RTLD_NOW: i32 = 2;
const RTLD_GLOBAL: i32 = 0x100;

extern "C" {
    fn dlopen(filename: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

fn sym(handle: *mut c_void, name: &str) -> *mut c_void {
    let c = CString::new(name).unwrap();
    unsafe { dlsym(handle, c.as_ptr()) }
}

// ---------------------------------------------------------------------------
// FreeType ABI
// ---------------------------------------------------------------------------

/// См. FT_Bitmap (ftimage.h): rows, width, pitch, buffer, num_grays(u16),
/// pixel_mode, palette_mode, palette.
#[repr(C)]
struct SlotPrefix {
    library: *mut c_void,        // 0
    face: *mut c_void,           // 8
    next: *mut c_void,           // 16
    glyph_index: u32,            // 24
    _pad0: u32,                  // 28
    generic: [u64; 2],           // 32 (FT_Generic)
    metrics: [u64; 8],           // 48 (FT_Glyph_Metrics: 8 × FT_Pos)
    linear_hori: i64,            // 112
    linear_vert: i64,            // 120
    advance: [i64; 2],           // 128 (FT_Vector)
    format: i32,                 // 144 (enum → int)
    _pad1: u32,                  // 148
    bitmap_rows: u32,            // 152
    bitmap_width: u32,           // 156
    bitmap_pitch: i32,           // 160
    _pad2: u32,                  // 164
    bitmap_buffer: *mut u8,      // 168
    bitmap_num_grays: u16,       // 176
    bitmap_pixel_mode: u8,       // 178
    bitmap_palette_mode: u8,     // 179
    _pad3: u32,                  // 180
    bitmap_palette: *mut c_void, // 184
    bitmap_left: i32,            // 192
    bitmap_top: i32,             // 196
}

/// См. FT_FaceRec: достаточно поле до `glyph` (смещение 152).
#[repr(C)]
struct FacePrefix {
    num_faces: i64,               // 0
    face_index: i64,              // 8
    face_flags: i64,              // 16
    style_flags: i64,             // 24
    num_glyphs: i64,              // 32
    family_name: *mut c_char,     // 40
    style_name: *mut c_char,      // 48
    num_fixed_sizes: i32,         // 56
    _pad0: u32,                   // 60
    available_sizes: *mut c_void, // 64
    num_charmaps: i32,            // 72
    _pad1: u32,                   // 76
    charmaps: *mut c_void,        // 80
    generic: [u64; 2],            // 88
    bbox: [i64; 4],               // 104 (FT_BBox)
    units_per_em: u16,            // 136
    ascender: i16,                // 138
    descender: i16,               // 140
    height: i16,                  // 142
    max_advance_width: i16,       // 144
    max_advance_height: i16,      // 146
    underline_position: i16,      // 148
    underline_thickness: i16,     // 150
    glyph: *mut SlotPrefix,       // 152
}

type FtInitFn = extern "C" fn(*mut *mut c_void) -> i32;
type FtNewFaceFn = extern "C" fn(*mut c_void, *const c_char, i64, *mut *mut c_void) -> i32;
type FtDoneFaceFn = extern "C" fn(*mut c_void) -> i32;
type FtSetPixelSizesFn = extern "C" fn(*mut c_void, u32, u32) -> i32;
type FtLoadCharFn = extern "C" fn(*mut c_void, u64, i32) -> i32;

const FT_LOAD_RENDER: i32 = 1 << 2;
const FT_PIXEL_MODE_GRAY: u8 = 2;

struct FtApi {
    new_face: FtNewFaceFn,
    done_face: FtDoneFaceFn,
    set_pixel_sizes: FtSetPixelSizesFn,
    load_char: FtLoadCharFn,
    lib: *mut c_void,
}

// Один глобальный FT_Library; шрифты используются только UI-потоком.
unsafe impl Send for FtApi {}
unsafe impl Sync for FtApi {}

static FT: OnceLock<Result<FtApi, String>> = OnceLock::new();

fn ft() -> Result<&'static FtApi, String> {
    FT.get_or_init(|| unsafe {
        let mut handle: *mut c_void = ptr::null_mut();
        for name in ["libfreetype.so.6", "libfreetype.so"] {
            let c = CString::new(name).unwrap();
            handle = dlopen(c.as_ptr(), RTLD_NOW | RTLD_GLOBAL);
            if !handle.is_null() {
                break;
            }
        }
        if handle.is_null() {
            let err = dlerror();
            let detail = if err.is_null() {
                String::new()
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            };
            return Err(format!(
                "Не удалось загрузить FreeType (libfreetype.so.6): {detail}"
            ));
        }
        macro_rules! fsym {
            ($t:ty, $n:expr) => {{
                let p = sym(handle, $n);
                if p.is_null() {
                    return Err(format!("Не найдена функция FreeType {}", $n));
                }
                std::mem::transmute::<*mut c_void, $t>(p)
            }};
        }
        let init: FtInitFn = fsym!(FtInitFn, "FT_Init_FreeType");
        let new_face: FtNewFaceFn = fsym!(FtNewFaceFn, "FT_New_Face");
        let done_face: FtDoneFaceFn = fsym!(FtDoneFaceFn, "FT_Done_Face");
        let set_pixel_sizes: FtSetPixelSizesFn = fsym!(FtSetPixelSizesFn, "FT_Set_Pixel_Sizes");
        let load_char: FtLoadCharFn = fsym!(FtLoadCharFn, "FT_Load_Char");

        let mut lib: *mut c_void = ptr::null_mut();
        let err = init(&mut lib);
        if err != 0 || lib.is_null() {
            return Err(format!("FT_Init_FreeType вернул код {err}"));
        }
        Ok(FtApi {
            new_face,
            done_face,
            set_pixel_sizes,
            load_char,
            lib,
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

// ---------------------------------------------------------------------------
// Glyph cache
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Glyph {
    w: i32,
    h: i32,
    left: i32,
    top: i32,
    advance: i32,
    /// Покрытие 0..255, row-major (w × h).
    gray: Vec<u8>,
}

/// Шрифт фиксированного кегля с кэшем глифов.
pub struct Font {
    face: *mut c_void,
    api: &'static FtApi,
    pub px: i32,
    ascent: i32,
    cache: HashMap<char, Glyph>,
}

unsafe impl Send for Font {}

impl Font {
    pub fn open(path: &str, px: i32) -> Result<Font, String> {
        let api = ft()?;
        let cpath = CString::new(path).map_err(|_| format!("Некорректный путь шрифта: {path}"))?;
        let mut face: *mut c_void = ptr::null_mut();
        let err = (api.new_face)(api.lib, cpath.as_ptr(), 0, &mut face);
        if err != 0 || face.is_null() {
            return Err(format!("Не удалось открыть шрифт {path} (код {err})"));
        }
        let err = (api.set_pixel_sizes)(face, 0, px as u32);
        if err != 0 {
            (api.done_face)(face);
            return Err(format!("FT_Set_Pixel_Sizes({px}) → код {err}"));
        }
        // Ассент для базовой линии: ascender в пунктах (26.6) → пиксели.
        let prefix = unsafe { &*(face as *const FacePrefix) };
        let upem = prefix.units_per_em.max(1) as i32;
        let asc = prefix.ascender as i32;
        let ascent = (asc * px + upem / 2) / upem;
        Ok(Font {
            face,
            api,
            px,
            ascent: ascent.max(px * 6 / 10),
            cache: HashMap::new(),
        })
    }

    fn glyph(&mut self, ch: char) -> &Glyph {
        if !self.cache.contains_key(&ch) {
            let api = self.api;
            let err = (api.load_char)(self.face, ch as u64, FT_LOAD_RENDER);
            let g = if err != 0 {
                Glyph {
                    w: 0,
                    h: 0,
                    left: 0,
                    top: 0,
                    advance: self.px / 2,
                    gray: Vec::new(),
                }
            } else {
                let slot = unsafe { &*(*(self.face as *const FacePrefix)).glyph };
                let w = slot.bitmap_width as i32;
                let h = slot.bitmap_rows as i32;
                let pitch = slot.bitmap_pitch;
                let mut gray = vec![0u8; (w * h).max(0) as usize];
                if w > 0
                    && h > 0
                    && !slot.bitmap_buffer.is_null()
                    && slot.bitmap_pixel_mode == FT_PIXEL_MODE_GRAY
                {
                    let stride = pitch.unsigned_abs() as usize;
                    for r in 0..h as usize {
                        // FreeType при FT_LOAD_RENDER отдаёт положительный pitch;
                        // при отрицательном — строка r адресуется со сдвигом r*pitch.
                        let off = if pitch >= 0 {
                            r * stride
                        } else {
                            let signed = r as i32 * pitch;
                            (signed.max(0)) as usize
                        };
                        let src = unsafe {
                            std::slice::from_raw_parts(slot.bitmap_buffer.add(off), w as usize)
                        };
                        gray[r * w as usize..(r + 1) * w as usize].copy_from_slice(src);
                    }
                }
                Glyph {
                    w,
                    h,
                    left: slot.bitmap_left,
                    top: slot.bitmap_top,
                    advance: (slot.advance[0] / 64) as i32,
                    gray,
                }
            };
            self.cache.insert(ch, g);
        }
        self.cache.get(&ch).expect("глиф добавлен выше")
    }

    /// Рисует строку; `y` — верхняя граница строки (не базовая линия).
    pub fn draw(
        &mut self,
        fb: &mut crate::gui::draw::Framebuffer,
        x: i32,
        y: i32,
        s: &str,
        color: u32,
    ) {
        let base_y = y + self.ascent;
        let (cr, cg, cb) = ((color >> 16) & 0xFF, (color >> 8) & 0xFF, color & 0xFF);
        let mut pen = x;
        for ch in s.chars() {
            let g = self.glyph(ch).clone();
            if g.w > 0 && g.h > 0 {
                for row in 0..g.h {
                    for col in 0..g.w {
                        let a = g.gray[(row * g.w + col) as usize];
                        if a == 0 {
                            continue;
                        }
                        let px = pen + g.left + col;
                        let py = base_y - g.top + row;
                        fb.blend(px, py, ((a as u32) << 24) | (cr << 16) | (cg << 8) | cb);
                    }
                }
            }
            pen += g.advance;
        }
    }

    /// Ширина строки в пикселях.
    pub fn measure(&mut self, s: &str) -> i32 {
        let mut w = 0;
        for ch in s.chars() {
            w += self.glyph(ch).advance;
        }
        w
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        (self.api.done_face)(self.face);
    }
}

/// Стандартные пути шрифтов на Linux (кириллица).
pub fn default_font_paths() -> (String, String) {
    let regular = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];
    let bold = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    ];
    let pick = |list: [&str; 4]| {
        list.iter()
            .find(|p| std::path::Path::new(p).exists())
            .map(|s| s.to_string())
            .unwrap_or_else(|| list[0].to_string())
    };
    (pick(regular), pick(bold))
}
