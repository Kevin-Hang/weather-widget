//! Minimal WinRT ABI for Windows.Media.Ocr. Every object stays on the MTA
//! worker where it was created. No image files, subprocesses or network calls.
use super::*;
use std::time::{Duration, Instant};
type Result<T> = std::result::Result<T, &'static str>;
const MISSING: &str = "系统 OCR 不可用";
const LANG: &str = "缺少 OCR 语言包";
const FAILED: &str = "系统文字识别失败";
const OCR: u128 = 0x5bffa85a_3384_3540_9940_699120d428a8;
const LANG_FACTORY: u128 = 0x9b0252ac_0c27_44f8_b792_9793fb66c63e;
const BUFFER: u128 = 0x320b7e22_3cb0_4cdf_8663_1d28910065eb;
const BITMAP: u128 = 0xdf0385db_672f_4a9d_806e_c2442f343e86;
const ASYNC_INFO: u128 = 0x00000036_0000_0000_c000_000000000046;
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
fn guid(id: u128) -> Guid {
    Guid(
        (id >> 96) as u32,
        (id >> 80) as u16,
        (id >> 64) as u16,
        (id as u64).to_be_bytes(),
    )
}
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(s: LPCWSTR, file: HANDLE, flags: DWORD) -> HANDLE;
    fn FreeLibrary(lib: HANDLE) -> BOOL;
}
struct Lib(HANDLE);
impl Drop for Lib {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
struct Api {
    _lib: Lib,
    uninit: unsafe extern "system" fn(),
    string: unsafe extern "system" fn(LPCWSTR, u32, *mut HANDLE) -> i32,
    delete: unsafe extern "system" fn(HANDLE) -> i32,
    raw: unsafe extern "system" fn(HANDLE, *mut u32) -> LPCWSTR,
    factory: unsafe extern "system" fn(HANDLE, *const Guid, *mut HANDLE) -> i32,
}
impl Drop for Api {
    fn drop(&mut self) {
        unsafe { (self.uninit)() }
    }
}
struct Obj(HANDLE);
impl Drop for Obj {
    fn drop(&mut self) {
        unsafe {
            let release: unsafe extern "system" fn(HANDLE) -> u32 = self.slot(2);
            release(self.0);
        }
    }
}
fn check(hr: i32) -> Result<()> {
    if hr >= 0 {
        Ok(())
    } else {
        Err(FAILED)
    }
}
fn object(f: impl FnOnce(*mut HANDLE) -> i32) -> Result<Obj> {
    let mut ptr = NULL;
    check(f(&mut ptr))?;
    if ptr.is_null() {
        Err(FAILED)
    } else {
        Ok(Obj(ptr))
    }
}
impl Obj {
    // Slots 0..2 are IUnknown, 3..5 IInspectable. Slots below follow the
    // respective Windows SDK .winmd interface declarations, not class layouts.
    unsafe fn slot<T: Copy>(&self, n: usize) -> T {
        let table = *self.0.cast::<*const HANDLE>();
        std::mem::transmute_copy(&*table.add(n))
    }
    unsafe fn get(&self, n: usize) -> Result<Obj> {
        let f: unsafe extern "system" fn(HANDLE, *mut HANDLE) -> i32 = self.slot(n);
        object(|p| f(self.0, p))
    }
    unsafe fn with(&self, n: usize, arg: HANDLE) -> Result<Obj> {
        let f: unsafe extern "system" fn(HANDLE, HANDLE, *mut HANDLE) -> i32 = self.slot(n);
        object(|p| f(self.0, arg, p))
    }
    unsafe fn number(&self, n: usize) -> Result<u32> {
        let f: unsafe extern "system" fn(HANDLE, *mut u32) -> i32 = self.slot(n);
        let mut v = 0;
        check(f(self.0, &mut v))?;
        Ok(v)
    }
    unsafe fn at(&self, i: u32) -> Result<Obj> {
        let f: unsafe extern "system" fn(HANDLE, u32, *mut HANDLE) -> i32 = self.slot(6);
        object(|p| f(self.0, i, p))
    }
}
impl Api {
    unsafe fn load() -> Result<Self> {
        let module = LoadLibraryExW(w("combase.dll").as_ptr(), NULL, 0x800);
        if module.is_null() {
            return Err(MISSING);
        }
        let lib = Lib(module);
        macro_rules! proc {
            ($name:literal) => {{
                let ptr = GetProcAddress(lib.0, concat!($name, "\0").as_ptr());
                if ptr.is_null() {
                    return Err(MISSING);
                }
                std::mem::transmute_copy(&ptr)
            }};
        }
        let init: unsafe extern "system" fn(u32) -> i32 = proc!("RoInitialize");
        let uninit = proc!("RoUninitialize");
        let string = proc!("WindowsCreateString");
        let delete = proc!("WindowsDeleteString");
        let raw = proc!("WindowsGetStringRawBuffer");
        let factory = proc!("RoGetActivationFactory");
        if init(1) < 0 {
            return Err(MISSING);
        }
        Ok(Self {
            _lib: lib,
            uninit,
            string,
            delete,
            raw,
            factory,
        })
    }
    unsafe fn using(&self, name: &str, f: impl FnOnce(HANDLE) -> Result<Obj>) -> Result<Obj> {
        let mut key = NULL;
        let s = w(name);
        check((self.string)(s.as_ptr(), (s.len() - 1) as u32, &mut key))?;
        let obj = f(key);
        (self.delete)(key);
        obj
    }
    unsafe fn class(&self, name: &str, id: u128) -> Result<Obj> {
        self.using(name, |k| object(|p| (self.factory)(k, &guid(id), p)))
            .map_err(|_| MISSING)
    }
    unsafe fn line(&self, line: &Obj) -> Result<String> {
        let f: unsafe extern "system" fn(HANDLE, *mut HANDLE) -> i32 = line.slot(7);
        let mut text = NULL;
        check(f(line.0, &mut text))?;
        let mut len = 0;
        let p = (self.raw)(text, &mut len);
        let s = if len == 0 || p.is_null() {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len as usize))
        };
        (self.delete)(text);
        Ok(s)
    }
    unsafe fn engine(&self, stat: &Obj) -> Result<Obj> {
        if let Ok(factory) = self.class("Windows.Globalization.Language", LANG_FACTORY) {
            for tag in ["zh-Hans-CN", "zh-Hant-TW"] {
                if let Ok(lang) = self.using(tag, |s| factory.with(6, s)) {
                    if let Ok(engine) = stat.with(9, lang.0) {
                        return Ok(engine);
                    }
                }
            }
        }
        stat.get(10)
            .or_else(|_| {
                stat.get(7)
                    .and_then(|v| v.at(0))
                    .and_then(|lang| stat.with(9, lang.0))
            })
            .map_err(|_| LANG)
    }
    unsafe fn bitmap(&self, img: &Gray) -> Result<Obj> {
        let factory = self.class("Windows.Security.Cryptography.CryptographicBuffer", BUFFER)?;
        let make: unsafe extern "system" fn(HANDLE, u32, *const u8, *mut HANDLE) -> i32 =
            factory.slot(9);
        let buf = object(|p| make(factory.0, img.data.len() as u32, img.data.as_ptr(), p))?;
        let stat = self.class("Windows.Graphics.Imaging.SoftwareBitmap", BITMAP)?;
        let convert: unsafe extern "system" fn(HANDLE, HANDLE, i32, i32, i32, *mut HANDLE) -> i32 =
            stat.slot(9);
        object(|p| convert(stat.0, buf.0, 62, img.width, img.height, p)) // Gray8
    }
}
pub(super) fn probe() -> Result<u32> {
    unsafe {
        let api = Api::load()?;
        let stat = api.class("Windows.Media.Ocr.OcrEngine", OCR)?;
        if stat.get(7)?.number(7)? == 0 {
            return Err(LANG);
        }
        stat.number(6)
    }
}
pub(super) struct Gray {
    width: i32,
    height: i32,
    data: Vec<u8>,
}
impl Gray {
    pub(super) fn from_rgb(width: i32, height: i32, rgb: &[u8]) -> Result<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact(rgb.len() / 3)
            .map_err(|_| "OCR 内存不足")?;
        data.extend(
            rgb.chunks_exact(3)
                .map(|p| ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32) >> 8) as u8),
        );
        Ok(Self {
            width,
            height,
            data,
        })
    }
    pub(super) fn new(c: &Canvas) -> Result<Self> {
        let mut data = Vec::new();
        data.try_reserve_exact((c.w * c.h) as usize)
            .map_err(|_| "OCR 内存不足")?;
        let bytes = unsafe { std::slice::from_raw_parts(c.bits, (c.w * c.h * 4) as usize) };
        data.extend(
            bytes
                .chunks_exact(4)
                .map(|p| ((29 * p[0] as u32 + 150 * p[1] as u32 + 77 * p[2] as u32) >> 8) as u8),
        );
        Ok(Self {
            width: c.w,
            height: c.h,
            data,
        })
    }
}
// Remove spacing inserted between adjacent Han characters only.
fn tidy(s: &str) -> String {
    let han = |c: char| ('\u{3400}'..='\u{9fff}').contains(&c);
    let mut it = s.chars().peekable();
    let mut out = String::new();
    let mut prev = false;
    while let Some(c) = it.next() {
        if c == ' ' && prev && it.peek().is_some_and(|v| han(*v)) {
            continue;
        }
        out.push(c);
        prev = han(c);
    }
    out
}
pub(super) fn recognize(img: Gray) -> Result<String> {
    unsafe {
        let api = Api::load()?;
        let stat = api.class("Windows.Media.Ocr.OcrEngine", OCR)?;
        let engine = api.engine(&stat)?;
        let bmp = api.bitmap(&img)?;
        drop(img);
        let task = engine.with(6, bmp.0)?;
        let query: unsafe extern "system" fn(HANDLE, *const Guid, *mut HANDLE) -> i32 =
            task.slot(0);
        let info = object(|p| query(task.0, &guid(ASYNC_INFO), p))?;
        let start = Instant::now();
        loop {
            match info.number(7)? {
                1 => break,
                0 if start.elapsed() < Duration::from_secs(15) => {
                    std::thread::sleep(Duration::from_millis(8))
                }
                0 => {
                    let cancel: unsafe extern "system" fn(HANDLE) -> i32 = info.slot(9);
                    cancel(info.0);
                    return Err("识别超时，请缩小选区重试");
                }
                _ => return Err(FAILED),
            }
        }
        let result = task.get(8)?;
        let lines = result.get(6)?;
        let mut text = Vec::new();
        for i in 0..lines.number(7)? {
            text.push(tidy(&api.line(&lines.at(i)?)?));
        }
        Ok(text.join("\r\n"))
    }
}
#[test]
fn chinese_spaces() {
    assert_eq!(tidy("天 气 A B 预 报"), "天气 A B 预报");
}
#[test]
#[ignore = "requires a Windows OCR language pack"]
fn native_ocr() {
    println!("limit {:?}", probe().unwrap());
    let gp = Rc::new(Gp::load().unwrap());
    let c = Canvas::new(&gp, 720, 220).unwrap();
    unsafe {
        (gp.graphics_clear)(c.graphics, 0xffffffff);
    }
    let f = gp.font(&["Microsoft YaHei UI", "Arial"], 48., false);
    let b = gp.solid(0xff111111);
    gp.draw_text(
        c.graphics,
        "天气预报 Weather 2026",
        crate::gdiplus::RectF {
            X: 5.,
            Y: 10.,
            Width: 710.,
            Height: 200.,
        },
        &f,
        &b,
        1,
        1,
    );
    crate::gdiplus::free_brush(&gp, b);
    let gray = Gray::new(&c).unwrap();
    let text = std::thread::spawn(move || recognize(gray))
        .join()
        .unwrap()
        .unwrap();
    println!("OCR result {text}");
    assert!(text.contains("2026"));
}
