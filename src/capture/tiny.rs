//! PP-OCRv6 Tiny runs in a disposable copy of this executable. Native code
//! never enters the widget process. All image and result I/O is via pipes.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
static PROGRESS: AtomicUsize = AtomicUsize::new(0);
pub(super) fn progress() -> usize {
    PROGRESS.load(Ordering::Relaxed)
}
const MAX_PIXELS: usize = 12_000_000;
const MAX_REPLY: usize = 1024 * 1024;
const MODEL_URL:&str="https://raw.githubusercontent.com/zibo-chen/ocr-rs/664a945953e46186b37203fa4902a20d60a32809/models/";
const DLL_URL:&str="https://github.com/zibo-chen/paddle-ocr-capi/releases/download/v0.0.3/ocr_capi-windows-x64.dll";
struct Asset(&'static str, usize, &'static str);
const FILES: [Asset; 4] = [
    Asset(
        "ocr_capi.dll",
        7638016,
        "b842a19d8e1b92158821d49384a01a8709a03aa531825f46d76959c9ad844bda",
    ),
    Asset(
        "PP-OCRv6_tiny_det.mnn",
        901896,
        "7fab7b858f136bc93a760bdca66aaf25f0ff10accabb31e6ef853a897fb9cfec",
    ),
    Asset(
        "PP-OCRv6_tiny_rec.mnn",
        2251616,
        "0a43c3c979a98b905f5e84913209998f510189419b5a5d4152bbb01ce8d17a93",
    ),
    Asset(
        "ppocr_keys_v6_tiny.txt",
        27156,
        "c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd",
    ),
];
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(s: LPCWSTR, file: HANDLE, flags: DWORD) -> HANDLE;
}
fn dir() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    root.is_absolute()
        .then(|| root.join("WeatherWidget").join("Tiny-v1"))
}
impl Asset {
    fn valid(&self, bytes: &[u8]) -> bool {
        bytes.len() == self.1 && crate::net::sha256(bytes).as_deref() == Some(self.2)
    }
    // Deny writes and replacement between validation and native loading.
    fn verified(&self, root: &Path) -> Option<File> {
        let mut f = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(root.join(self.0))
            .ok()?;
        if f.metadata().ok()?.len() != self.1 as u64 {
            return None;
        }
        let mut buf = vec![0; self.1];
        f.read_exact(&mut buf).ok()?;
        self.valid(&buf).then_some(f)
    }
}
fn present(root: &Path) -> bool {
    FILES
        .iter()
        .all(|a| fs::metadata(root.join(a.0)).is_ok_and(|m| m.is_file() && m.len() == a.1 as u64))
}
pub(super) fn installed() -> bool {
    dir().is_some_and(|root| present(&root))
}
pub(super) fn install() -> Result<(), String> {
    let root = dir().ok_or("找不到本地应用目录")?;
    fs::create_dir_all(&root).map_err(|_| "无法创建 Tiny 目录")?;
    let total = FILES.iter().map(|a| a.1).sum::<usize>();
    let mut offset = 0;
    PROGRESS.store(0, Ordering::Relaxed);
    for (i, a) in FILES.iter().enumerate() {
        if a.verified(&root).is_some() {
            offset += a.1;
            continue;
        }
        let url = if i == 0 {
            DLL_URL.to_owned()
        } else {
            format!("{MODEL_URL}{}", a.0)
        };
        let bytes = crate::net::download(
            &url,
            a.1,
            Some(&|n| {
                PROGRESS.store(((offset + n) * 100 / total).min(99), Ordering::Relaxed);
            }),
        )
        .map_err(|e| format!("{} 下载失败，{e}", a.0))?;
        if !a.valid(&bytes) {
            return Err(format!("{} 校验失败", a.0));
        }
        offset += a.1;
        let temp = root.join(format!("{}.{}.part", a.0, std::process::id()));
        let mut out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|_| "无法创建临时文件")?;
        let saved = out.write_all(&bytes);
        drop(out);
        if saved
            .and_then(|_| fs::rename(&temp, root.join(a.0)))
            .is_err()
        {
            let _ = fs::remove_file(temp);
            return Err("无法更新 Tiny 文件，请检查目录权限".into());
        }
    }
    if !present(&root) {
        return Err("Tiny 文件不完整".into());
    }
    PROGRESS.store(100, Ordering::Relaxed);
    Ok(())
}

pub(super) struct Image {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}
impl Image {
    pub fn fallback(&self) -> Result<String, &'static str> {
        ocr::recognize(ocr::Gray::from_rgb(
            self.width as i32,
            self.height as i32,
            &self.rgb,
        )?)
    }
    pub fn new(c: &Canvas) -> Option<Self> {
        let len = checked_size(c.w as u32, c.h as u32)?;
        let mut rgb = Vec::new();
        rgb.try_reserve_exact(len).ok()?;
        let src = unsafe { std::slice::from_raw_parts(c.bits, len / 3 * 4) };
        for p in src.chunks_exact(4) {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        Some(Self {
            width: c.w as u32,
            height: c.h as u32,
            rgb,
        })
    }
}
fn checked_size(width: u32, height: u32) -> Option<usize> {
    let pixels = width as usize * height as usize;
    (width >= 12 && height >= 12 && width.max(height) <= 10000 && pixels <= MAX_PIXELS)
        .then(|| pixels * 3)
}
pub(super) struct Session {
    child: Child,
    last: Instant,
}
impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
thread_local! {static SESSION:RefCell<Option<Session>>=const{RefCell::new(None)};}
pub(super) fn take() -> Option<Session> {
    unsafe {
        if !OWNER.get().is_null() {
            KillTimer(OWNER.get(), TINY_TIMER);
        }
    }
    SESSION.take()
}
pub(super) fn store(session: Session) {
    if unsafe { SetTimer(OWNER.get(), TINY_TIMER, 2000, NULL) } != 0 {
        SESSION.replace(Some(session));
    }
}
pub(super) fn expired() -> bool {
    SESSION.with_borrow(|s| {
        s.as_ref()
            .is_none_or(|s| s.last.elapsed() >= Duration::from_secs(60))
    })
}
impl Session {
    fn start() -> Option<Self> {
        #[cfg(not(test))]
        let path = std::env::current_exe().ok()?;
        #[cfg(test)]
        let path = std::env::var_os("WEATHER_TEST_TINY_EXE")?;
        let child = Command::new(path)
            .arg("--tiny-ocr-worker")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        Some(Self {
            child,
            last: Instant::now(),
        })
    }
}
pub(super) fn recognize(
    session: Option<Session>,
    image: std::sync::Arc<Image>,
) -> Option<(Session, String)> {
    if !installed() {
        return None;
    }
    let mut s = session.or_else(Session::start)?;
    let mut input = s.child.stdin.take()?;
    let mut reply = s.child.stderr.take()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    // The supervisor can tear down a hung native inference even if a pipe
    // blocks. Reserve stdout for third-party diagnostics (sent to NUL).
    std::thread::Builder::new()
        .name("tiny-ipc".into())
        .spawn(move || {
            let exchange = || -> Option<_> {
                input.write_all(&image.width.to_le_bytes()).ok()?;
                input.write_all(&image.height.to_le_bytes()).ok()?;
                input.write_all(&image.rgb).ok()?;
                drop(image);
                let mut size = [0; 4];
                reply.read_exact(&mut size).ok()?;
                let size = u32::from_le_bytes(size) as usize;
                if size > MAX_REPLY {
                    return None;
                }
                let mut bytes = vec![0; size];
                reply.read_exact(&mut bytes).ok()?;
                Some((input, reply, String::from_utf8(bytes).ok()?))
            };
            let _ = tx.send(exchange());
        })
        .ok()?;
    let (input, reply, text) = rx.recv_timeout(Duration::from_secs(30)).ok()??;
    s.child.stdin = Some(input);
    s.child.stderr = Some(reply);
    s.last = Instant::now();
    Some((s, text))
}

// paddle-ocr-capi v0.0.3, x86_64 Windows. The digest above pins this ABI.
#[repr(C)]
struct Config {
    backend: i32,
    threads: i32,
    precision: i32,
    max_side: u32,
    thresholds: [f32; 4],
    parallel: i32,
}
#[repr(C)]
struct Item {
    text: *const std::ffi::c_char,
    confidence: f32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}
#[repr(C)]
struct List {
    items: *const Item,
    count: usize,
}
struct Engine {
    handle: HANDLE,
    run: unsafe extern "C" fn(HANDLE, *const u8, u32, u32) -> List,
    free: unsafe extern "C" fn(*mut List),
    destroy: unsafe extern "C" fn(HANDLE),
    error: unsafe extern "C" fn() -> *mut c_void,
    free_error: unsafe extern "C" fn(*mut c_void),
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            (self.destroy)(self.handle);
        }
    }
}
impl Engine {
    unsafe fn load(root: &Path) -> Option<Self> {
        let locks: Vec<_> = FILES
            .iter()
            .map(|a| a.verified(root))
            .collect::<Option<_>>()?;
        let dll = LoadLibraryExW(w(root.join(FILES[0].0).to_str()?).as_ptr(), NULL, 0x800);
        if dll.is_null() {
            return None;
        }
        macro_rules! export {
            ($name:literal,$ty:ty) => {{
                let addr = GetProcAddress(dll, concat!($name, "\0").as_ptr());
                if addr.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, $ty>(addr)
            }};
        }
        let defaults = export!("ocr_config_default", unsafe extern "C" fn() -> Config);
        let create = export!(
            "ocr_engine_create",
            unsafe extern "C" fn(*const u8, *const u8, *const u8, *const Config) -> HANDLE
        );
        let path = |i: usize| std::ffi::CString::new(root.join(FILES[i].0).to_str()?).ok();
        let mut cfg = defaults();
        cfg.threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4)) as i32;
        cfg.max_side = 1536;
        let handle = create(
            path(1)?.as_ptr().cast(),
            path(2)?.as_ptr().cast(),
            path(3)?.as_ptr().cast(),
            &cfg,
        );
        drop(locks);
        if handle.is_null() {
            return None;
        }
        Some(Self {
            handle,
            run: export!(
                "ocr_engine_recognize_rgb",
                unsafe extern "C" fn(HANDLE, *const u8, u32, u32) -> List
            ),
            free: export!("ocr_result_list_free", unsafe extern "C" fn(*mut List)),
            destroy: export!("ocr_engine_destroy", unsafe extern "C" fn(HANDLE)),
            error: export!("ocr_get_last_error", unsafe extern "C" fn() -> *mut c_void),
            free_error: export!("ocr_free_string", unsafe extern "C" fn(*mut c_void)),
        })
    }
    fn run(&self, img: Image) -> Option<String> {
        unsafe {
            let mut list = (self.run)(self.handle, img.rgb.as_ptr(), img.width, img.height);
            let result = (|| {
                let err = (self.error)();
                if !err.is_null() {
                    (self.free_error)(err);
                    return None;
                }
                if list.count == 0 {
                    return Some(String::new());
                }
                if list.items.is_null() || list.count > 32768 {
                    return None;
                }
                let mut text = String::new();
                let mut prev: Option<&Item> = None;
                for item in std::slice::from_raw_parts(list.items, list.count) {
                    if item.text.is_null() {
                        continue;
                    }
                    let line = std::ffi::CStr::from_ptr(item.text).to_str().ok()?.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if let Some(a) = prev {
                        let center = |b: &Item| 2 * b.y as i64 + b.height as i64;
                        let same_line =
                            (center(a) - center(item)).abs() < a.height.min(item.height) as i64;
                        text.push_str(if same_line && item.x >= a.x {
                            " "
                        } else {
                            "\r\n"
                        });
                    }
                    text.push_str(line);
                    if text.len() > MAX_REPLY {
                        return None;
                    }
                    prev = Some(item);
                }
                Some(text)
            })();
            (self.free)(&mut list);
            result
        }
    }
}
pub(super) fn worker() -> Option<()> {
    let root = dir()?;
    let mut engine = None;
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stderr().lock();
    loop {
        let mut buf = [0; 8];
        input.read_exact(&mut buf).ok()?;
        let width = u32::from_le_bytes(buf[..4].try_into().ok()?);
        let height = u32::from_le_bytes(buf[4..].try_into().ok()?);
        let n = checked_size(width, height)?;
        if engine.is_none() {
            engine = Some(unsafe { Engine::load(&root)? });
        }
        let mut rgb = vec![0; n];
        input.read_exact(&mut rgb).ok()?;
        let text = engine.as_ref()?.run(Image { width, height, rgb })?;
        out.write_all(&(text.len() as u32).to_le_bytes()).ok()?;
        out.write_all(text.as_bytes()).ok()?;
        out.flush().ok()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_and_checksums() {
        assert_eq!(checked_size(4096, 2160), Some(4096 * 2160 * 3));
        assert_eq!(checked_size(8000, 2500), None);
        assert_eq!(checked_size(0, 400), None);
        assert_eq!(checked_size(u32::MAX, u32::MAX), None);
        let a = Asset(
            "test",
            3,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        );
        assert!(a.valid(b"abc") && !a.valid(b"bad") && !a.valid(b"abcd"));
    }
    #[test]
    #[ignore = "requires opt-in network and isolated test data directories"]
    fn download_and_use() {
        if std::env::var_os("WEATHER_TEST_TINY_EXE").is_none() {
            return;
        }
        // Only exercise deletion on a fresh copy inside the build directory.
        let fixture = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("tiny-test-{}", std::process::id()));
        assert_eq!(std::env::var_os("WEATHER_TEST_TINY").unwrap(), "1");
        fs::create_dir(&fixture).unwrap();
        let original = (
            std::env::var_os("LOCALAPPDATA"),
            std::env::var_os("APPDATA"),
        );
        std::env::set_var("LOCALAPPDATA", &fixture);
        std::env::set_var("APPDATA", &fixture);
        let root = dir().unwrap();
        assert!(root.starts_with(&fixture));
        assert!(!installed());
        install().unwrap();
        assert!(installed());
        assert!(SESSION.with_borrow(|s| s.is_none()));
        let gp = Rc::new(Gp::load().unwrap());
        let c = Canvas::new(&gp, 650, 128).unwrap();
        unsafe {
            (gp.graphics_clear)(c.graphics, 0xffffffff);
        }
        let p = paint::Painter(&gp, &c);
        p.label(
            Area(0, 0, 650, 60),
            "本地文字识别测试",
            30.,
            0xff102132,
            true,
        );
        p.label(
            Area(0, 60, 650, 60),
            "Weather Widget 2026",
            28.,
            0xff102132,
            true,
        );
        let image = std::sync::Arc::new(Image::new(&c).unwrap());
        let (s, text) = recognize(None, image.clone()).expect("first run");
        println!("Tiny output {text:?}");
        assert!(text.contains("文字识别") && text.contains("2026"));
        let pid = s.child.id();
        let (mut s, text2) = recognize(Some(s), image.clone()).expect("second run");
        assert_eq!(s.child.id(), pid);
        assert_eq!(text, text2);
        // Exercise the actual UI cleanup callback with an expired worker.
        s.last -= Duration::from_secs(61);
        SESSION.replace(Some(s));
        assert!(expired());
        unsafe {
            tiny_idle();
        }
        assert!(SESSION.with_borrow(|s| s.is_none()));
        let (s, _) = recognize(None, image.clone()).unwrap();
        assert_ne!(s.child.id(), pid);
        SESSION.replace(Some(s));
        set_tiny(true);
        assert!(Settings::load().tiny);
        let removed = root.join(FILES[2].0);
        let backup = fs::read(&removed).unwrap();
        fs::remove_file(&removed).unwrap();
        unsafe {
            tiny_idle();
        }
        assert!(!SETTINGS.get().tiny && !Settings::load().tiny);
        assert!(!installed() && SESSION.with_borrow(|s| s.is_none()));
        assert!(recognize(None, image.clone()).is_none());
        fs::write(&removed, vec![0u8; backup.len()]).unwrap();
        assert!(recognize(None, image.clone()).is_none());
        fs::write(&removed, backup).unwrap();
        assert!(installed() && !Settings::load().tiny);
        assert!(recognize(None, image).is_some());
        println!("verified download, reuse, idle expiry, restart, removal, corruption and restore");
        for (k, v) in [("LOCALAPPDATA", original.0), ("APPDATA", original.1)] {
            if let Some(v) = v {
                std::env::set_var(k, v);
            } else {
                std::env::remove_var(k);
            }
        }
    }
}
