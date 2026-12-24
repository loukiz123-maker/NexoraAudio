//! Окно X11: dlopen libX11.so.6, свой кадровый буфер → XPutImage.
//!
//! Заголовки X11 в системе не нужны: типы и константы взяты из
//! `libX11/include/X11/{Xlib.h,Xutil.h}` и `xorgproto/include/X11/{X.h,keysymdef.h}`
//! (сверены с ABI x86_64). Без дисплея `Window::open` возвращает ошибку
//! на русском — приложение не падает.

use crate::gui::draw::{Framebuffer, Rect};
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
    fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x001;

// ---------------------------------------------------------------------------
// Константы X11 (X.h / keysymdef.h)
// ---------------------------------------------------------------------------

pub const KEY_PRESS: i32 = 2;
pub const MOTION_NOTIFY: i32 = 6;
pub const BUTTON_PRESS: i32 = 4;
pub const BUTTON_RELEASE: i32 = 5;
pub const EXPOSE: i32 = 12;
pub const DESTROY_NOTIFY: i32 = 17;
pub const CONFIGURE_NOTIFY: i32 = 22;
pub const CLIENT_MESSAGE: i32 = 33;

pub const KEY_PRESS_MASK: i64 = 1 << 0;
pub const BUTTON_PRESS_MASK: i64 = 1 << 2;
pub const BUTTON_RELEASE_MASK: i64 = 1 << 3;
pub const POINTER_MOTION_MASK: i64 = 1 << 6;
pub const EXPOSURE_MASK: i64 = 1 << 15;
pub const STRUCTURE_NOTIFY_MASK: i64 = 1 << 17;

pub const SHIFT_MASK: u32 = 1 << 0;
pub const CONTROL_MASK: u32 = 1 << 2;

pub const Z_PIXMAP: i32 = 2;
pub const LSB_FIRST: i32 = 0;

pub const XK_BACK_SPACE: u64 = 0xff08;
pub const XK_TAB: u64 = 0xff09;
pub const XK_RETURN: u64 = 0xff0d;
pub const XK_ESCAPE: u64 = 0xff1b;
pub const XK_DELETE: u64 = 0xffff;
pub const XK_HOME: u64 = 0xff50;
pub const XK_LEFT: u64 = 0xff51;
pub const XK_UP: u64 = 0xff52;
pub const XK_RIGHT: u64 = 0xff53;
pub const XK_DOWN: u64 = 0xff54;
pub const XK_PAGE_UP: u64 = 0xff55;
pub const XK_PAGE_DOWN: u64 = 0xff56;
pub const XK_END: u64 = 0xff57;

/// Коды клавиш (абстрагированы от X11 для тестируемого App).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Return,
    Escape,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
}

/// Преобразует KeySym в удобный код клавиши.
pub fn keysym_to_key(ks: u64) -> Option<Key> {
    Some(match ks {
        XK_BACK_SPACE => Key::Backspace,
        XK_TAB => Key::Tab,
        XK_RETURN => Key::Return,
        XK_ESCAPE => Key::Escape,
        XK_DELETE => Key::Delete,
        XK_HOME => Key::Home,
        XK_LEFT => Key::Left,
        XK_RIGHT => Key::Right,
        XK_UP => Key::Up,
        XK_DOWN => Key::Down,
        XK_PAGE_UP => Key::PageUp,
        XK_PAGE_DOWN => Key::PageDown,
        XK_END => Key::End,
        0x0020 => Key::Space,
        // Печатные: ASCII и Latin-1 (keysym == код Unicode).
        0x20..=0x7e | 0xa0..=0xff => Key::Char(ks as u8 as char),
        // Кириллица: XK_Cyrillic_* совпадает с U+04xx.
        0x400..=0x4ff => Key::Char(char::from_u32(ks as u32)?),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Структуры ABI
// ---------------------------------------------------------------------------

/// XImage (Xlib.h) — поля, которые мы читаем после XCreateImage.
#[repr(C)]
struct XImage {
    width: i32,
    height: i32,
    xoffset: i32,
    format: i32,
    data: *mut c_char,
    byte_order: i32,
    bitmap_unit: i32,
    bitmap_bit_order: i32,
    bitmap_pad: i32,
    depth: i32,
    bytes_per_line: i32,
    bits_per_pixel: i32,
    red_mask: u64,
    green_mask: u64,
    blue_mask: u64,
    obdata: *mut c_void,
    funcs: [usize; 6],
}

/// XKeyEvent / XButtonEvent (одинаковая раскладка до поля detail).
#[repr(C)]
#[derive(Clone, Copy)]
struct XKeyEventRaw {
    typ: i32,
    _pad0: u32,
    serial: u64,
    send_event: i32,
    _pad1: u32,
    display: *mut c_void,
    window: u64,
    root: u64,
    subwindow: u64,
    time: u64,
    x: i32,
    y: i32,
    x_root: i32,
    y_root: i32,
    state: u32,
    detail: u32, // keycode либо button
    same_screen: i32,
}

/// XExposeEvent.
#[repr(C)]
#[derive(Clone, Copy)]
struct XExposeRaw {
    typ: i32,
    _pad0: u32,
    serial: u64,
    send_event: i32,
    _pad1: u32,
    display: *mut c_void,
    window: u64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    count: i32,
}

/// XConfigureEvent.
#[repr(C)]
#[derive(Clone, Copy)]
struct XConfigureRaw {
    typ: i32,
    _pad0: u32,
    serial: u64,
    send_event: i32,
    _pad1: u32,
    display: *mut c_void,
    event: u64,
    window: u64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    border_width: i32,
    above: u64,
    override_redirect: i32,
}

/// XClientMessageEvent (для WM_DELETE_WINDOW).
#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageRaw {
    typ: i32,
    _pad0: u32,
    serial: u64,
    send_event: i32,
    _pad1: u32,
    display: *mut c_void,
    window: u64,
    message_type: u64,
    format: i32,
    _pad2: u32,
    data: [u64; 5],
}

/// Событие в абстрактной форме для App.
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    Key { key: Key, ctrl: bool, shift: bool },
    MouseDown { x: i32, y: i32, button: u8 },
    MouseUp { x: i32, y: i32, button: u8 },
    MouseMove { x: i32, y: i32 },
    Resize { w: i32, h: i32 },
    Expose,
    CloseRequested,
}

// ---------------------------------------------------------------------------
// Таблица функций Xlib
// ---------------------------------------------------------------------------

struct XApi {
    open_display: extern "C" fn(*const c_char) -> *mut c_void,
    close_display: extern "C" fn(*mut c_void) -> i32,
    default_screen: extern "C" fn(*mut c_void) -> i32,
    root_window: extern "C" fn(*mut c_void, i32) -> u64,
    default_visual: extern "C" fn(*mut c_void, i32) -> *mut c_void,
    default_depth: extern "C" fn(*mut c_void, i32) -> i32,
    create_simple_window: extern "C" fn(*mut c_void, u64, i32, i32, u32, u32, u32, u64, u64) -> u64,
    select_input: extern "C" fn(*mut c_void, u64, i64) -> i32,
    store_name: extern "C" fn(*mut c_void, u64, *const c_char) -> i32,
    map_window: extern "C" fn(*mut c_void, u64) -> i32,
    intern_atom: extern "C" fn(*const c_char, i32) -> u64,
    set_wm_protocols: extern "C" fn(*mut c_void, u64, *mut u64, i32) -> i32,
    create_gc: extern "C" fn(*mut c_void, u64, u64, *mut c_void) -> *mut c_void,
    free_gc: extern "C" fn(*mut c_void, *mut c_void) -> i32,
    create_image: extern "C" fn(
        *mut c_void,
        *mut c_void,
        u32,
        i32,
        i32,
        *mut c_char,
        u32,
        u32,
        i32,
        i32,
    ) -> *mut XImage,
    put_image: extern "C" fn(
        *mut c_void,
        u64,
        *mut c_void,
        *mut XImage,
        i32,
        i32,
        i32,
        i32,
        u32,
        u32,
    ) -> i32,
    sync: extern "C" fn(*mut c_void, i32) -> i32,
    flush: extern "C" fn(*mut c_void) -> i32,
    pending: extern "C" fn(*mut c_void) -> i32,
    next_event: extern "C" fn(*mut c_void, *mut XEventBuf) -> i32,
    lookup_keysym: extern "C" fn(*mut c_void, *mut XKeyEventRaw, i32) -> u64,
    connection_number: extern "C" fn(*mut c_void) -> i32,
    destroy_window: extern "C" fn(*mut c_void, u64) -> i32,
}

static XLIB: OnceLock<Result<XApi, String>> = OnceLock::new();

fn xapi() -> Result<&'static XApi, String> {
    XLIB.get_or_init(|| unsafe {
        let mut handle: *mut c_void = ptr::null_mut();
        for name in ["libX11.so.6", "libX11.so"] {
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
            return Err(format!("Не удалось загрузить libX11.so.6: {detail}"));
        }
        macro_rules! xsym {
            ($t:ty, $n:expr) => {{
                let c = CString::new($n).unwrap();
                let p = dlsym(handle, c.as_ptr());
                if p.is_null() {
                    return Err(format!("Не найдена функция X11: {}", $n));
                }
                std::mem::transmute::<*mut c_void, $t>(p)
            }};
        }
        Ok(XApi {
            open_display: xsym!(extern "C" fn(*const c_char) -> *mut c_void, "XOpenDisplay"),
            close_display: xsym!(extern "C" fn(*mut c_void) -> i32, "XCloseDisplay"),
            default_screen: xsym!(extern "C" fn(*mut c_void) -> i32, "XDefaultScreen"),
            root_window: xsym!(extern "C" fn(*mut c_void, i32) -> u64, "XRootWindow"),
            default_visual: xsym!(
                extern "C" fn(*mut c_void, i32) -> *mut c_void,
                "XDefaultVisual"
            ),
            default_depth: xsym!(extern "C" fn(*mut c_void, i32) -> i32, "XDefaultDepth"),
            create_simple_window: xsym!(
                extern "C" fn(*mut c_void, u64, i32, i32, u32, u32, u32, u64, u64) -> u64,
                "XCreateSimpleWindow"
            ),
            select_input: xsym!(extern "C" fn(*mut c_void, u64, i64) -> i32, "XSelectInput"),
            store_name: xsym!(
                extern "C" fn(*mut c_void, u64, *const c_char) -> i32,
                "XStoreName"
            ),
            map_window: xsym!(extern "C" fn(*mut c_void, u64) -> i32, "XMapWindow"),
            intern_atom: xsym!(extern "C" fn(*const c_char, i32) -> u64, "XInternAtom"),
            set_wm_protocols: xsym!(
                extern "C" fn(*mut c_void, u64, *mut u64, i32) -> i32,
                "XSetWMProtocols"
            ),
            create_gc: xsym!(
                extern "C" fn(*mut c_void, u64, u64, *mut c_void) -> *mut c_void,
                "XCreateGC"
            ),
            free_gc: xsym!(extern "C" fn(*mut c_void, *mut c_void) -> i32, "XFreeGC"),
            create_image: xsym!(
                extern "C" fn(
                    *mut c_void,
                    *mut c_void,
                    u32,
                    i32,
                    i32,
                    *mut c_char,
                    u32,
                    u32,
                    i32,
                    i32,
                ) -> *mut XImage,
                "XCreateImage"
            ),
            put_image: xsym!(
                extern "C" fn(
                    *mut c_void,
                    u64,
                    *mut c_void,
                    *mut XImage,
                    i32,
                    i32,
                    i32,
                    i32,
                    u32,
                    u32,
                ) -> i32,
                "XPutImage"
            ),
            sync: xsym!(extern "C" fn(*mut c_void, i32) -> i32, "XSync"),
            flush: xsym!(extern "C" fn(*mut c_void) -> i32, "XFlush"),
            pending: xsym!(extern "C" fn(*mut c_void) -> i32, "XPending"),
            next_event: xsym!(
                extern "C" fn(*mut c_void, *mut XEventBuf) -> i32,
                "XNextEvent"
            ),
            lookup_keysym: xsym!(
                extern "C" fn(*mut c_void, *mut XKeyEventRaw, i32) -> u64,
                "XLookupKeysym"
            ),
            connection_number: xsym!(extern "C" fn(*mut c_void) -> i32, "XConnectionNumber"),
            destroy_window: xsym!(extern "C" fn(*mut c_void, u64) -> i32, "XDestroyWindow"),
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// Буфер XEvent (union, 192 байта).
#[repr(C, align(8))]
struct XEventBuf {
    raw: [u64; 24],
}

impl XEventBuf {
    fn zeroed() -> XEventBuf {
        XEventBuf { raw: [0; 24] }
    }
    fn typ(&self) -> i32 {
        self.raw[0] as i32
    }
}

// ---------------------------------------------------------------------------
// Окно
// ---------------------------------------------------------------------------

pub struct Window {
    api: &'static XApi,
    display: *mut c_void,
    win: u64,
    gc: *mut c_void,
    visual: *mut c_void,
    depth: u32,
    wm_delete: u64,
    image: *mut XImage,
    pub width: i32,
    pub height: i32,
    fd: i32,
}

unsafe impl Send for Window {}

impl Window {
    pub fn open(title: &str, width: i32, height: i32) -> Result<Window, String> {
        let api = xapi()?;
        {
            let display = (api.open_display)(ptr::null());
            if display.is_null() {
                return Err(
                    "Не удалось подключиться к X11: DISPLAY не задан или сервер недоступен".into(),
                );
            }
            let screen = (api.default_screen)(display);
            let root = (api.root_window)(display, screen);
            let visual = (api.default_visual)(display, screen);
            let depth = (api.default_depth)(display, screen) as u32;
            let win = (api.create_simple_window)(
                display,
                root,
                0,
                0,
                width as u32,
                height as u32,
                1,
                0xFF3A3F4A,
                0xFF14161A,
            );
            if win == 0 {
                (api.close_display)(display);
                return Err("XCreateSimpleWindow не создал окно".into());
            }
            let mask = EXPOSURE_MASK
                | KEY_PRESS_MASK
                | BUTTON_PRESS_MASK
                | BUTTON_RELEASE_MASK
                | POINTER_MOTION_MASK
                | STRUCTURE_NOTIFY_MASK;
            (api.select_input)(display, win, mask);
            let ctitle =
                CString::new(title).map_err(|_| "Недопустимое название окна".to_string())?;
            (api.store_name)(display, win, ctitle.as_ptr());

            // Кнопка закрытия → ClientMessage.
            let atom_name = CString::new("WM_DELETE_WINDOW").unwrap();
            let mut wm_delete = (api.intern_atom)(atom_name.as_ptr(), 0);
            (api.set_wm_protocols)(display, win, &mut wm_delete, 1);

            (api.map_window)(display, win);
            let gc = (api.create_gc)(display, win, 0, ptr::null_mut());
            (api.sync)(display, 0);

            let fd = (api.connection_number)(display);
            Ok(Window {
                api,
                display,
                win,
                gc,
                visual,
                depth,
                wm_delete,
                image: ptr::null_mut(),
                width,
                height,
                fd,
            })
        }
    }

    /// Ждёт событие до `timeout_ms` (−1 — вечно); true, если есть событие.
    pub fn wait_event(&self, timeout_ms: i32) -> bool {
        let mut pfd = PollFd {
            fd: self.fd,
            events: POLLIN,
            revents: 0,
        };
        unsafe { poll(&mut pfd, 1, timeout_ms) > 0 }
    }

    /// Извлекает все доступные события.
    pub fn pump_events(&self) -> Vec<UiEvent> {
        let mut out = Vec::new();
        while (self.api.pending)(self.display) > 0 {
            let mut ev = XEventBuf::zeroed();
            (self.api.next_event)(self.display, &mut ev);
            if let Some(e) = self.decode(&ev) {
                out.push(e);
            }
        }
        out
    }

    fn decode(&self, ev: &XEventBuf) -> Option<UiEvent> {
        let base = ev.raw.as_ptr();
        unsafe {
            match ev.typ() {
                KEY_PRESS => {
                    let k = &*(base as *const XKeyEventRaw);
                    let ks = (self.api.lookup_keysym)(self.display, k as *const _ as *mut _, 0);
                    let key = keysym_to_key(ks)?;
                    Some(UiEvent::Key {
                        key,
                        ctrl: k.state & CONTROL_MASK != 0,
                        shift: k.state & SHIFT_MASK != 0,
                    })
                }
                BUTTON_PRESS => {
                    let k = &*(base as *const XKeyEventRaw);
                    Some(UiEvent::MouseDown {
                        x: k.x,
                        y: k.y,
                        button: k.detail as u8,
                    })
                }
                BUTTON_RELEASE => {
                    let k = &*(base as *const XKeyEventRaw);
                    Some(UiEvent::MouseUp {
                        x: k.x,
                        y: k.y,
                        button: k.detail as u8,
                    })
                }
                MOTION_NOTIFY => {
                    let k = &*(base as *const XKeyEventRaw);
                    Some(UiEvent::MouseMove { x: k.x, y: k.y })
                }
                EXPOSE => {
                    let e = &*(base as *const XExposeRaw);
                    if e.count == 0 {
                        Some(UiEvent::Expose)
                    } else {
                        None
                    }
                }
                CONFIGURE_NOTIFY => {
                    let e = &*(base as *const XConfigureRaw);
                    Some(UiEvent::Resize {
                        w: e.width,
                        h: e.height,
                    })
                }
                CLIENT_MESSAGE => {
                    let e = &*(base as *const XClientMessageRaw);
                    if e.data[0] == self.wm_delete {
                        Some(UiEvent::CloseRequested)
                    } else {
                        None
                    }
                }
                DESTROY_NOTIFY => Some(UiEvent::CloseRequested),
                _ => None,
            }
        }
    }

    /// Выводит кадровый буфер в окно (создание/пересоздание XImage по мере роста).
    pub fn present(&mut self, fb: &Framebuffer) -> Result<(), String> {
        unsafe {
            if fb.w <= 0 || fb.h <= 0 {
                return Ok(());
            }
            let need_new =
                self.image.is_null() || (*self.image).width != fb.w || (*self.image).height != fb.h;
            if need_new {
                self.destroy_image();
                let img = (self.api.create_image)(
                    self.display,
                    self.visual,
                    self.depth,
                    Z_PIXMAP,
                    0,
                    ptr::null_mut(),
                    fb.w as u32,
                    fb.h as u32,
                    32,
                    0,
                );
                if img.is_null() {
                    return Err("XCreateImage вернул NULL".into());
                }
                let stride = (*img).bytes_per_line as usize;
                let len = stride * fb.h as usize;
                let data = libc_malloc(len);
                if data.is_null() {
                    return Err("Не удалось выделить память под XImage".into());
                }
                (*img).data = data as *mut c_char;
                self.image = img;
            }
            let img = self.image;
            let stride = (*img).bytes_per_line as usize;
            let len = stride * fb.h as usize;
            let dst = std::slice::from_raw_parts_mut((*img).data as *mut u8, len);
            convert_to_ximage(fb, &*img, dst);
            (self.api.put_image)(
                self.display,
                self.win,
                self.gc,
                img,
                0,
                0,
                0,
                0,
                fb.w as u32,
                fb.h as u32,
            );
            (self.api.flush)(self.display);
        }
        Ok(())
    }

    fn destroy_image(&mut self) {
        if self.image.is_null() {
            return;
        }
        unsafe {
            let img = self.image;
            if !(*img).data.is_null() {
                libc_free((*img).data as *mut u8);
                (*img).data = ptr::null_mut();
            }
            // XDestroyImage — макрос: (*img->f.destroy_image)(img) (vtable[1]).
            let destroy: extern "C" fn(*mut XImage) -> i32 = std::mem::transmute((*img).funcs[1]);
            let _ = destroy(img);
            self.image = ptr::null_mut();
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.destroy_image();
        if !self.gc.is_null() {
            (self.api.free_gc)(self.display, self.gc);
        }
        if self.win != 0 {
            (self.api.destroy_window)(self.display, self.win);
        }
        (self.api.close_display)(self.display);
    }
}

// malloc/free через libc (libdl уже связан).
extern "C" {
    fn malloc(size: usize) -> *mut u8;
    fn free(p: *mut u8);
}

fn libc_malloc(size: usize) -> *mut u8 {
    unsafe { malloc(size) }
}
fn libc_free(p: *mut u8) {
    unsafe { free(p) }
}

// ---------------------------------------------------------------------------
// Конвертация пикселей (чистая функция — тестируется без дисплея)
// ---------------------------------------------------------------------------

#[inline]
fn pack_channel(c8: u32, mask: u64) -> u64 {
    if mask == 0 {
        return 0;
    }
    let sh = mask.trailing_zeros();
    let w = mask.count_ones();
    let scaled = if w >= 8 {
        c8 as u64
    } else {
        (c8 as u64) >> (8 - w)
    };
    (scaled << sh) & mask
}

/// Пишет ARGB-пиксели fb в буфер XImage (учитывает bpp, маски, порядок байтов).
fn convert_to_ximage(fb: &Framebuffer, img: &XImage, dst: &mut [u8]) {
    let bpp = img.bits_per_pixel;
    let stride = img.bytes_per_line as usize;
    let standard_masks = img.red_mask == 0x00FF_0000
        && img.green_mask == 0x0000_FF00
        && img.blue_mask == 0x0000_00FF;
    let fast =
        bpp == 32 && standard_masks && img.byte_order == LSB_FIRST && stride == fb.w as usize * 4;
    if fast {
        // x86_64 little-endian: ARGB u32 → байты B,G,R,A — совпадает с X11.
        unsafe {
            std::ptr::copy_nonoverlapping(
                fb.px.as_ptr() as *const u8,
                dst.as_mut_ptr(),
                fb.px.len() * 4,
            );
        }
        return;
    }
    for y in 0..fb.h as usize {
        let row = &mut dst[y * stride..];
        for x in 0..fb.w as usize {
            let p = fb.px[y * fb.w as usize + x];
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            let v = pack_channel(r, img.red_mask)
                | pack_channel(g, img.green_mask)
                | pack_channel(b, img.blue_mask);
            let off = x * (bpp as usize / 8);
            if off + (bpp as usize / 8) > row.len() {
                break;
            }
            match bpp {
                32 => {
                    if img.byte_order == LSB_FIRST {
                        row[off..off + 4].copy_from_slice(&(v as u32).to_le_bytes());
                    } else {
                        row[off..off + 4].copy_from_slice(&(v as u32).to_be_bytes());
                    }
                }
                24 => {
                    let bytes = (v as u32).to_le_bytes();
                    if img.byte_order == LSB_FIRST {
                        row[off..off + 3].copy_from_slice(&bytes[..3]);
                    } else {
                        let be = (v as u32).to_be_bytes();
                        row[off..off + 3].copy_from_slice(&be[1..4]);
                    }
                }
                16 => {
                    let bytes = (v as u16).to_le_bytes();
                    if img.byte_order == LSB_FIRST {
                        row[off..off + 2].copy_from_slice(&bytes);
                    } else {
                        row[off..off + 2].copy_from_slice(&(v as u16).to_be_bytes());
                    }
                }
                _ => {}
            }
        }
    }
}

/// Прямоугольник клиентской области (для хит-теста границ окна).
pub fn client_rect(w: &Window) -> Rect {
    Rect::new(0, 0, w.width, w.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_ascii_and_cyrillic() {
        assert_eq!(keysym_to_key(0x61), Some(Key::Char('a')));
        assert_eq!(keysym_to_key(0x41), Some(Key::Char('A')));
        assert_eq!(keysym_to_key(0x430), Some(Key::Char('а'))); // Cyrillic а
        assert_eq!(keysym_to_key(0x424), Some(Key::Char('Ф')));
        assert_eq!(keysym_to_key(XK_RETURN), Some(Key::Return));
        assert_eq!(keysym_to_key(XK_BACK_SPACE), Some(Key::Backspace));
        assert_eq!(keysym_to_key(0xFF51), Some(Key::Left));
        assert_eq!(keysym_to_key(0x09), None); // необычный keysym
    }

    #[test]
    fn pack_channel_scales_bits() {
        // 8 бит → 8 бит: без изменений.
        assert_eq!(pack_channel(0xFF, 0xFF0000), 0xFF0000);
        // 8 бит → 5 бит (RGB565): 0xFF >> 3 = 31.
        assert_eq!(pack_channel(0xFF, 0xF800), 31 << 11);
        assert_eq!(pack_channel(0x00, 0xF800), 0);
    }

    #[test]
    fn convert_fast_path_copies_argb() {
        let fb = Framebuffer::new(2, 1);
        // Собираем вручную
        let mut fb = fb;
        fb.px[0] = 0xFFFF0000;
        fb.px[1] = 0xFF00FF00;
        let img = XImage {
            width: 2,
            height: 1,
            xoffset: 0,
            format: Z_PIXMAP,
            data: ptr::null_mut(),
            byte_order: LSB_FIRST,
            bitmap_unit: 32,
            bitmap_bit_order: LSB_FIRST,
            bitmap_pad: 32,
            depth: 24,
            bytes_per_line: 8,
            bits_per_pixel: 32,
            red_mask: 0xFF0000,
            green_mask: 0xFF00,
            blue_mask: 0xFF,
            obdata: ptr::null_mut(),
            funcs: [0; 6],
        };
        let mut dst = vec![0u8; 8];
        convert_to_ximage(&fb, &img, &mut dst);
        assert_eq!(&dst[0..4], &[0, 0, 255, 255]); // LE: B,G,R,A
        assert_eq!(&dst[4..8], &[0, 255, 0, 255]);
    }

    #[test]
    fn convert_16bpp_packs_masks() {
        let mut fb = Framebuffer::new(1, 1);
        fb.px[0] = 0xFFFFFFFF; // белый
        let img = XImage {
            width: 1,
            height: 1,
            xoffset: 0,
            format: Z_PIXMAP,
            data: ptr::null_mut(),
            byte_order: LSB_FIRST,
            bitmap_unit: 16,
            bitmap_bit_order: LSB_FIRST,
            bitmap_pad: 16,
            depth: 16,
            bytes_per_line: 4, // выравнивание
            bits_per_pixel: 16,
            red_mask: 0xF800,
            green_mask: 0x07E0,
            blue_mask: 0x001F,
            obdata: ptr::null_mut(),
            funcs: [0; 6],
        };
        let mut dst = vec![0u8; 4];
        convert_to_ximage(&fb, &img, &mut dst);
        assert_eq!(&dst[0..2], &[0xFF, 0xFF]); // 0xFFFF LE
        assert_eq!(&dst[2..4], &[0, 0]); // padding ноль
    }

    #[test]
    fn open_without_display_is_russian_error() {
        // В песочнице DISPLAY пуст — окно не откроется, но и не упадёт.
        if std::env::var("DISPLAY")
            .map(|d| d.is_empty())
            .unwrap_or(true)
        {
            if let Err(msg) = Window::open("тест", 100, 100) {
                assert!(
                    msg.contains("X11") || msg.contains("DISPLAY"),
                    "сообщение: {msg}"
                );
            }
        }
    }
}
