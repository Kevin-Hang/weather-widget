//! Only the official stable Windows x64 release can replace this executable.
//! Network requests and download validation run on a worker thread.
use crate::{
    ffi::*,
    json::{self, Json},
    net, w,
};
use std::{
    cell::RefCell,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const CHECK: usize = 1009;
pub const AUTO: usize = 1010;
const API: &str = "https://api.github.com/repos/Kevin-Hang/weather-widget/releases/latest";
const REPO: &str = "https://github.com/Kevin-Hang/weather-widget/releases/download";
const MAX_SIZE: usize = 16 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_secs(6 * 3600);
const BAD: &str = "发布信息校验失败";
type Result<T> = std::result::Result<T, &'static str>;
type Version = [u16; 3];
fn version(s: &str) -> Option<Version> {
    let mut numbers = [0; 3];
    let mut fields = s.split('.');
    for n in &mut numbers {
        let p = fields.next()?;
        *n = p.parse().ok()?;
        if n.to_string() != p {
            return None;
        }
    }
    fields.next().is_none().then_some(numbers)
}
#[derive(Debug)]
struct Asset {
    version: Version,
    url: String,
    digest: String,
    size: usize,
}
impl Asset {
    fn parse(data: &str, current: &str) -> Result<Option<Self>> {
        let root = json::parse(data).ok_or(BAD)?;
        if !matches!(root.get("prerelease"), Some(Json::Bool(false)))
            || !matches!(root.get("draft"), Some(Json::Bool(false)))
        {
            return Ok(None);
        }
        let tag = root.get("tag_name").and_then(Json::str).ok_or(BAD)?;
        let v = tag.strip_prefix('v').and_then(version).ok_or(BAD)?;
        if v <= version(current).ok_or(BAD)? {
            return Ok(None);
        }
        let name = format!("weather-widget-{tag}-windows-x64.exe");
        let url = format!("{REPO}/{tag}/{name}");
        let asset = root
            .get("assets")
            .and_then(Json::arr)
            .ok_or(BAD)?
            .iter()
            .find(|a| a.get("name").and_then(Json::str) == Some(&name))
            .ok_or("新版安装包尚未就绪")?;
        let size = asset.get("size").and_then(Json::f64).ok_or(BAD)?;
        if asset.get("state").and_then(Json::str) != Some("uploaded")
            || asset.get("browser_download_url").and_then(Json::str) != Some(&url)
            || !(1024.0..=MAX_SIZE as f64).contains(&size)
            || size.fract() != 0.0
        {
            return Err(BAD);
        }
        let digest = asset
            .get("digest")
            .and_then(Json::str)
            .and_then(|s| s.strip_prefix("sha256:"))
            .ok_or(BAD)?;
        if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(BAD);
        }
        Ok(Some(Self {
            version: v,
            url,
            digest: digest.to_ascii_lowercase(),
            size: size as usize,
        }))
    }
    fn verify(&self, b: &[u8]) -> bool {
        b.len() == self.size
            && b.starts_with(b"MZ")
            && net::sha256(b).as_deref() == Some(&self.digest)
    }
}
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(s: LPCWSTR, file: HANDLE, flags: DWORD) -> HANDLE;
    fn FreeLibrary(lib: HANDLE) -> BOOL;
}
struct Library(HANDLE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
fn file_version(path: &Path) -> Option<Version> {
    let path = wide(path);
    unsafe {
        let lib = LoadLibraryExW(w("version.dll").as_ptr(), NULL, 0x800);
        if lib.is_null() {
            return None;
        }
        let lib = Library(lib);
        macro_rules! export {
            ($name:literal, $ty:ty) => {{
                let ptr = GetProcAddress(lib.0, concat!($name, "\0").as_ptr());
                if ptr.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut std::ffi::c_void, $ty>(ptr)
            }};
        }
        let info_size = export!(
            "GetFileVersionInfoSizeW",
            unsafe extern "system" fn(LPCWSTR, *mut u32) -> u32
        );
        let get_info = export!(
            "GetFileVersionInfoW",
            unsafe extern "system" fn(LPCWSTR, u32, u32, *mut u8) -> BOOL
        );
        let query = export!(
            "VerQueryValueW",
            unsafe extern "system" fn(*const u8, LPCWSTR, *mut *const u32, *mut u32) -> BOOL
        );
        let n = info_size(path.as_ptr(), std::ptr::null_mut());
        if !(1..=1024 * 1024).contains(&n) {
            return None;
        }
        let mut data = vec![0u32; n.div_ceil(4) as usize];
        let (mut ptr, mut size) = (std::ptr::null(), 0);
        if get_info(path.as_ptr(), 0, n, data.as_mut_ptr().cast()) == 0
            || query(data.as_ptr().cast(), w("\\").as_ptr(), &mut ptr, &mut size) == 0
            || size < 52
            || ptr.is_null()
        {
            return None;
        }
        let fields = std::slice::from_raw_parts(ptr, 13);
        if fields[0] != 0xfeef04bd || fields[2..4] != fields[4..6] || fields[3] & 65535 != 0 {
            return None;
        }
        Some([
            (fields[2] >> 16) as u16,
            fields[2] as u16,
            (fields[3] >> 16) as u16,
        ])
    }
}
fn check() -> Result<Option<Pending>> {
    let body = net::http_get(API).map_err(|_| "暂时无法访问 GitHub")?;
    let Some(asset) = Asset::parse(&body, VERSION)? else {
        return Ok(None);
    };
    let data = net::download(&asset.url, asset.size, Some(&|_| {})).map_err(|_| "新版下载失败")?;
    if !asset.verify(&data) {
        return Err("新版文件校验失败");
    }
    Ok(Some(Pending { asset, data }))
}
struct Pending {
    asset: Asset,
    data: Vec<u8>,
}
fn digest(p: &Path) -> Option<String> {
    if fs::metadata(p).ok()?.len() > MAX_SIZE as u64 {
        return None;
    }
    net::sha256(&fs::read(p).ok()?)
}
fn backup_path(exe: &Path, hash: &str) -> PathBuf {
    exe.with_file_name(format!(".weather-widget-{hash}.previous"))
}
#[link(name = "kernel32")]
extern "system" {
    fn MoveFileW(old: LPCWSTR, new: LPCWSTR) -> BOOL;
}
fn move_new(src: &Path, dst: &Path) -> bool {
    unsafe { MoveFileW(wide(src).as_ptr(), wide(dst).as_ptr()) != 0 }
}
struct Switch {
    exe: PathBuf,
    old: PathBuf,
    old_hash: String,
    new_hash: String,
}
impl Switch {
    fn restore(&self) -> bool {
        if digest(&self.old).as_ref() != Some(&self.old_hash) {
            return false;
        }
        if self.exe.exists() && digest(&self.exe).as_ref() != Some(&self.new_hash) {
            return false;
        }
        fs::rename(&self.old, &self.exe).is_ok()
    }
    fn launch(&self, smoke: bool) -> std::io::Result<Child> {
        let mut cmd = Command::new(&self.exe);
        cmd.arg("--after-update")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if smoke {
            cmd.arg("--smoke-test");
        }
        cmd.spawn()
    }
}
struct Staged(PathBuf);
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
impl Pending {
    fn replace(self, exe: &Path, smoke: bool) -> Result<Restart> {
        let old_hash = digest(exe).ok_or("无法读取当前程序")?;
        let old = backup_path(exe, &old_hash);
        let path = exe.with_file_name(format!(
            ".weather-widget-{}-{}.exe",
            std::process::id(),
            self.asset.digest
        ));
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| "更新失败，请检查目录写入权限")?;
        let staged = Staged(path);
        let saved = out.write_all(&self.data).and_then(|_| out.sync_all());
        drop(out);
        saved.map_err(|_| "更新文件写入失败")?;
        // Lock the staged executable against writes through verification
        // and process creation. Allow renaming it within its own directory.
        let _guard = OpenOptions::new()
            .read(true)
            .share_mode(1 | 4)
            .open(&staged.0)
            .map_err(|_| BAD)?;
        if digest(&staged.0).as_ref() != Some(&self.asset.digest)
            || file_version(&staged.0) != Some(self.asset.version)
        {
            return Err("新版程序版本或校验值不符");
        }
        let swap = Switch {
            exe: exe.to_owned(),
            old,
            old_hash,
            new_hash: self.asset.digest,
        };
        if !move_new(exe, &swap.old) {
            return Err("更新失败，当前程序无法改名");
        }
        if !move_new(&staged.0, exe) {
            move_new(&swap.old, exe);
            return Err("无法替换当前程序");
        }
        match swap.launch(smoke) {
            Ok(child) => Ok(Restart { child, swap }),
            Err(_) => {
                drop(_guard);
                if !swap.restore() {
                    return Err("更新失败，原程序已备份");
                }
                Err("无法启动新版，已还原")
            }
        }
    }
}

// The new process waits for the old window, hotkeys and tray icon to be
// released. It acknowledges readiness only after entering the message loop.
struct Restart {
    child: Child,
    swap: Switch,
}
impl Restart {
    fn confirm(mut self, smoke: bool) -> bool {
        let mut output = self.child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = thread::Builder::new()
            .name("update-ready".into())
            .spawn(move || {
                let mut buf = [0; 5];
                if output.read_exact(&mut buf).is_ok() && &buf == b"ready" {
                    let _ = tx.send(());
                }
            });
        let sent = self
            .child
            .stdin
            .take()
            .unwrap()
            .write_all(self.swap.old_hash.as_bytes())
            .is_ok();
        if sent && rx.recv_timeout(Duration::from_secs(20)).is_ok() {
            return true;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.swap.restore() && !smoke {
            let _ = Command::new(&self.swap.exe).arg("--rolled-back").spawn();
        }
        false
    }
}
pub fn receive() -> Option<String> {
    let mut buf = [0; 64];
    std::io::stdin().read_exact(&mut buf).ok()?;
    if !buf.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    String::from_utf8(buf.to_vec()).ok()
}
pub fn ready(hash: String) {
    let mut out = std::io::stdout().lock();
    if out.write_all(b"ready").and_then(|_| out.flush()).is_err() {
        return;
    }
    let _ = thread::Builder::new()
        .name("update-cleanup".into())
        .spawn(move || {
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let old = backup_path(&exe, &hash);
            if digest(&old) != Some(hash) {
                return;
            }
            for _ in 0..40 {
                thread::sleep(Duration::from_millis(250));
                if fs::remove_file(&old).is_ok() || !old.exists() {
                    break;
                }
            }
        });
}
fn disabled_file() -> PathBuf {
    PathBuf::from(crate::config::path()).with_file_name("auto-update.off")
}
struct State {
    enabled: bool,
    next: Instant,
    worker: Option<JoinHandle<Result<Option<Pending>>>>,
    pending: Option<Pending>,
    manual: bool,
    status: &'static str,
    restart: Option<Restart>,
    menu: bool,
}
impl State {
    fn new() -> Self {
        Self {
            enabled: !disabled_file().exists(),
            next: Instant::now() + Duration::from_secs(25),
            worker: None,
            pending: None,
            manual: false,
            status: "",
            restart: None,
            menu: false,
        }
    }
    fn start(&mut self, manual: bool) {
        if self.worker.is_some() || self.pending.is_some() {
            return;
        }
        self.manual = manual;
        self.next = Instant::now() + INTERVAL;
        self.worker = thread::Builder::new()
            .name("update-check".into())
            .spawn(check)
            .ok();
        self.status = if self.worker.is_some() {
            "正在检查更新…"
        } else {
            "无法启动更新检查"
        };
        if manual {
            notice(self.status);
        }
    }
}
thread_local! {static STATE:RefCell<State>=RefCell::new(State::new());}
fn notice(s: &str) {
    crate::with_app(|a| a.set_notice(s));
    crate::redraw();
}
pub unsafe fn append(menu: HMENU) {
    STATE.with_borrow_mut(|s| {
        s.menu = true;
        let sub = CreatePopupMenu();
        AppendMenuW(
            sub,
            if s.enabled { MF_CHECKED } else { 0 },
            AUTO,
            w("自动下载并重启").as_ptr(),
        );
        let busy = s.pending.is_some() || s.worker.is_some();
        AppendMenuW(
            sub,
            if busy { MF_GRAYED } else { 0 },
            CHECK,
            w("立即检查并更新").as_ptr(),
        );
        if !s.status.is_empty() {
            AppendMenuW(sub, MF_GRAYED, 0, w(s.status).as_ptr());
        }
        AppendMenuW(
            menu,
            MF_POPUP,
            sub as usize,
            w(&format!("自动更新\tv{VERSION}")).as_ptr(),
        );
    });
}
pub fn dismiss() {
    STATE.with_borrow_mut(|s| s.menu = false);
}
pub fn command(id: usize) {
    STATE.with_borrow_mut(|s| {
        if id == CHECK {
            s.start(true);
            return;
        }
        let cfg = disabled_file();
        let changed = if s.enabled {
            fs::write(cfg, b"off")
        } else {
            fs::remove_file(cfg)
        };
        if changed.is_err() {
            notice("更新设置保存失败");
            return;
        }
        s.enabled = !s.enabled;
        if !s.enabled {
            s.pending = None;
            s.manual = false;
            s.status = "";
            notice("已关闭自动更新");
        } else {
            notice("已开启自动更新");
            s.next = Instant::now();
        }
    });
}
pub unsafe fn tick(hwnd: HWND, idle: bool) {
    let close = STATE.with_borrow_mut(|s| {
        if s.menu || s.restart.is_some() {
            return false;
        }
        if s.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = s
                .worker
                .take()
                .unwrap()
                .join()
                .unwrap_or(Err("更新检查失败"));
            if !s.enabled && !s.manual {
                return false;
            }
            s.status = match result {
                Ok(Some(v)) => {
                    s.pending = Some(v);
                    "更新就绪，空闲后重启"
                }
                Ok(None) => "已是最新正式版",
                Err(e) => {
                    s.next = Instant::now() + Duration::from_secs(3600);
                    e
                }
            };
            if s.manual || s.pending.is_some() {
                notice(s.status);
            }
        }
        if s.pending.is_some() && idle && !crate::capture::update_blocked() {
            let pending = s.pending.take().unwrap();
            match std::env::current_exe()
                .map_err(|_| "无法获取安装路径")
                .and_then(|exe| pending.replace(&exe, false))
            {
                Ok(restart) => {
                    s.restart = Some(restart);
                    return true;
                }
                Err(e) => {
                    s.status = e;
                    notice(e);
                }
            }
        }
        if s.enabled && Instant::now() >= s.next {
            s.start(false);
        }
        false
    });
    if close {
        DestroyWindow(hwnd);
    }
}
pub fn finish() {
    if let Some(r) = STATE.with_borrow_mut(|s| s.restart.take()) {
        r.confirm(false);
    }
}

pub fn rollback_notice() {
    STATE.with_borrow_mut(|s| {
        s.next = Instant::now() + INTERVAL;
        s.status = "更新失败，已恢复旧版";
        notice(s.status);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn metadata() -> String {
        r#"{"prerelease":false,"draft":false,"tag_name":"v1.10.0","assets":[{"name":"weather-widget-v1.10.0-windows-x64.exe","size":2048,"state":"uploaded","digest":"sha256:HASH","browser_download_url":"https://github.com/Kevin-Hang/weather-widget/releases/download/v1.10.0/weather-widget-v1.10.0-windows-x64.exe"}]}"#.replace("HASH",&"a".repeat(64))
    }
    #[test]
    fn official_release_only() {
        let data = metadata();
        assert!(Asset::parse(&data, "1.9.9").unwrap().is_some());
        for current in ["1.10.0", "2.0.0"] {
            assert!(Asset::parse(&data, current).unwrap().is_none());
        }
        for flag in ["draft", "prerelease"] {
            let other = data.replace(&format!("\"{flag}\":false"), &format!("\"{flag}\":true"));
            assert!(Asset::parse(&other, "1.1.0").unwrap().is_none());
        }
        for (from, to) in [
            ("github.com", "example.org"),
            ("Kevin-Hang", "someone"),
            ("uploaded", "new"),
            ("sha256:", "md5:"),
            ("2048", "99999999"),
            ("1.10.0", "2.0.0-beta"),
            ("x64", "x86"),
        ] {
            assert!(Asset::parse(&data.replace(from, to), "1.1.0").is_err());
        }
        for invalid in ["01.1.2", "1.0", "1.2.3.4", "-1.2.3", "65536.1.0"] {
            assert!(version(invalid).is_none());
        }
    }
    #[test]
    fn version_and_checksum() {
        let mut a = Asset::parse(&metadata(), "1.0.0").unwrap().unwrap();
        let mut data = vec![0; 2048];
        data[..2].copy_from_slice(b"MZ");
        a.digest = net::sha256(&data).unwrap();
        assert!(a.verify(&data));
        data[80] = 1;
        assert!(!a.verify(&data));
        assert!(!a.verify(&data[..2000]));
        assert_eq!(
            file_version(&std::env::current_exe().unwrap()),
            version(VERSION)
        );
    }
    #[test]
    #[ignore = "live GitHub API"]
    fn live_release() {
        let body = net::http_get(API).unwrap();
        let item = Asset::parse(&body, "0.0.0").unwrap().unwrap();
        let bytes = net::download(&item.url, item.size, Some(&|_| {})).unwrap();
        assert!(item.verify(&bytes));
        println!("verified {} bytes, {:?}", bytes.len(), item.version);
    }
    #[test]
    #[ignore = "only run on an isolated disposable test executable"]
    fn handoff() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(exe.file_name().unwrap(), "更新测试 widget.exe");
        let path = exe.with_file_name("next.exe");
        let bytes = fs::read(&path).unwrap();
        let old = digest(&exe).unwrap();
        let sha = net::sha256(&bytes).unwrap();
        let pending = || Pending {
            data: bytes.clone(),
            asset: Asset {
                version: version(VERSION).unwrap(),
                size: bytes.len(),
                digest: sha.clone(),
                url: String::new(),
            },
        };
        let mut bad = pending();
        bad.asset.version = [3, 3, 3];
        assert!(bad.replace(&exe, true).is_err());
        assert_eq!(digest(&exe).unwrap(), old);
        let mut start = pending().replace(&exe, true).expect("install");
        start.child.kill().unwrap();
        assert!(!start.confirm(true));
        assert_eq!(digest(&exe).unwrap(), old);
        println!("rollback passed");
        let start = pending().replace(&exe, true).expect("retry");
        assert!(start.confirm(true));
        assert_eq!(digest(&exe).unwrap(), sha);
        println!("restart confirmed");
    }
}
