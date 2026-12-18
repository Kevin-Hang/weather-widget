use super::*;
use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, n: usize) -> HANDLE;
    fn GlobalFree(p: HANDLE) -> HANDLE;
    fn GlobalLock(p: HANDLE) -> HANDLE;
    fn GlobalUnlock(p: HANDLE) -> BOOL;
}
#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: HWND) -> BOOL;
    fn CloseClipboard() -> BOOL;
    fn EmptyClipboard() -> BOOL;
    fn SetClipboardData(fmt: UINT, data: HANDLE) -> HANDLE;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: HWND,
        verb: LPCWSTR,
        path: LPCWSTR,
        args: LPCWSTR,
        dir: LPCWSTR,
        show: i32,
    ) -> isize;
    fn SHGetFolderPathW(hwnd: HWND, csidl: i32, token: HANDLE, flags: u32, out: LPWSTR) -> i32;
}

#[repr(C)]
struct FileDialog {
    size: u32,
    owner: HWND,
    instance: HANDLE,
    filter: LPCWSTR,
    custom: LPWSTR,
    max_custom: u32,
    index: u32,
    file: LPWSTR,
    max_file: u32,
    short: LPWSTR,
    max_short: u32,
    dir: LPCWSTR,
    title: LPCWSTR,
    flags: u32,
    offset: u16,
    ext_offset: u16,
    ext: LPCWSTR,
    data: isize,
    hook: HANDLE,
    template: LPCWSTR,
    reserved: HANDLE,
    reserved_size: u32,
    flags_ex: u32,
}
#[link(name = "comdlg32")]
extern "system" {
    fn GetSaveFileNameW(dlg: *mut FileDialog) -> BOOL;
    fn CommDlgExtendedError() -> u32;
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
pub(super) fn folder() -> PathBuf {
    let mut buf = [0u16; 260];
    let base = if unsafe { SHGetFolderPathW(NULL, 39, NULL, 0, buf.as_mut_ptr()) } == 0 {
        PathBuf::from(OsString::from_wide(
            &buf[..buf.iter().position(|c| *c == 0).unwrap_or(260)],
        ))
    } else {
        PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Pictures")
    };
    base.join("WeatherWidget")
}
pub(super) fn open_file(owner: HWND, path: &Path) {
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
        && path.is_file()
        && unsafe {
            ShellExecuteW(
                owner,
                w("open").as_ptr(),
                wide(path).as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOW,
            )
        } > 32
    {
        return;
    }
    alert(owner, "文件已移动或无法打开。");
}
pub(super) fn open_folder(owner: HWND) {
    let path = folder();
    if fs::create_dir_all(&path).is_err()
        || unsafe {
            ShellExecuteW(
                owner,
                w("open").as_ptr(),
                wide(&path).as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOW,
            )
        } <= 32
    {
        alert(owner, "无法打开图片目录，请检查目录权限。");
    }
}
fn filename() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut t);
    }
    format!(
        "截图-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}.png",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}
pub(super) fn dialog(owner: HWND) -> Result<Option<PathBuf>, &'static str> {
    let mut buf = vec![0u16; 32768];
    let name = w(&filename());
    buf[..name.len()].copy_from_slice(&name);
    let dir = wide(&folder());
    let filter = w("PNG 图片 (*.png)\0*.png\0");
    let ext = w("png");
    unsafe {
        let mut d: FileDialog = std::mem::zeroed();
        d.size = std::mem::size_of::<FileDialog>() as u32;
        d.owner = owner;
        d.filter = filter.as_ptr();
        d.file = buf.as_mut_ptr();
        d.max_file = buf.len() as u32;
        d.index = 1;
        d.dir = dir.as_ptr();
        d.ext = ext.as_ptr();
        d.flags = 0x80000 | 0x800 | 8 | 2; // Explorer, path must exist, no chdir, overwrite prompt
        if GetSaveFileNameW(&mut d) == 0 {
            return if CommDlgExtendedError() == 0 {
                Ok(None)
            } else {
                Err("无法打开保存对话框。")
            };
        }
    }
    let path = PathBuf::from(OsString::from_wide(
        &buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())],
    ));
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return Err("请使用 .png 扩展名。");
    }
    Ok(Some(path))
}
pub(super) fn auto_path() -> Option<PathBuf> {
    let dir = folder();
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join(filename()))
}
#[cfg(test)]
pub(super) fn save(image: &Canvas, path: &Path, overwrite: bool) -> bool {
    write_png(image.bitmap, path, overwrite)
}
fn png_temp_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    // Parallel encoders can start in the same Windows clock tick.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let tick = unsafe { GetTickCount() };
    path.with_file_name(format!(".ww-{}-{tick}-{sequence}.tmp", std::process::id()))
}
fn write_png(bitmap: HANDLE, path: &Path, overwrite: bool) -> bool {
    // Encode next to the destination. Never truncate an existing image on failure.
    let tmp = png_temp_path(path);
    if fs::File::create_new(&tmp).is_err() {
        return false;
    }
    let ok = encode(bitmap, &tmp)
        && if overwrite {
            fs::rename(&tmp, path).is_ok()
        } else {
            // MoveFileW fails if another capture already created the target.
            unsafe { MoveFileW(wide(&tmp).as_ptr(), wide(path).as_ptr()) != 0 }
        };
    if !ok {
        let _ = fs::remove_file(tmp);
    }
    ok
}
#[link(name = "kernel32")]
extern "system" {
    fn MoveFileW(a: LPCWSTR, b: LPCWSTR) -> BOOL;
}
fn encode(bitmap: HANDLE, path: &Path) -> bool {
    type Save = unsafe extern "system" fn(HANDLE, LPCWSTR, *const u128, *const c_void) -> i32;
    let png = u128::from_le_bytes([
        6, 244, 124, 85, 4, 26, 211, 17, 154, 115, 0, 0, 248, 30, 243, 46,
    ]);
    unsafe {
        let lib = GetModuleHandleW(w("gdiplus.dll").as_ptr());
        if lib.is_null() {
            return false;
        }
        let p = GetProcAddress(lib, c"GdipSaveImageToFile".as_ptr().cast());
        if p.is_null() {
            return false;
        }
        let save: Save = std::mem::transmute(p);
        save(bitmap, wide(path).as_ptr(), &png, std::ptr::null()) == 0
    }
}
// GDI+ is started by main and kept alive until all writers have joined.
// Wrap worker-owned pixels in a bitmap on that same worker. No HWND, DC,
// or UI-thread GDI+ object crosses the thread boundary.
pub(super) struct Pixels {
    width: i32,
    height: i32,
    data: Vec<u8>,
}
impl Pixels {
    pub(super) fn new(c: &Canvas) -> Option<Self> {
        let n = (c.w * c.h * 4) as usize;
        let mut data = Vec::new();
        data.try_reserve_exact(n).ok()?;
        data.extend_from_slice(unsafe { std::slice::from_raw_parts(c.bits, n) });
        Some(Self {
            width: c.w,
            height: c.h,
            data,
        })
    }
    pub(super) fn write(&mut self, path: &Path, overwrite: bool) -> bool {
        unsafe {
            let lib = GetModuleHandleW(w("gdiplus.dll").as_ptr());
            if lib.is_null() {
                return false;
            }
            let make = GetProcAddress(lib, c"GdipCreateBitmapFromScan0".as_ptr().cast());
            let dispose = GetProcAddress(lib, c"GdipDisposeImage".as_ptr().cast());
            if make.is_null() || dispose.is_null() {
                return false;
            }
            let make: crate::gdiplus::FCreateBitmapFromScan0 = std::mem::transmute(make);
            let dispose: crate::gdiplus::FDisposeImage = std::mem::transmute(dispose);
            let mut bitmap = NULL;
            if make(
                self.width,
                self.height,
                self.width * 4,
                crate::gdiplus::PIXEL_FORMAT_32BPP_ARGB,
                self.data.as_mut_ptr(),
                &mut bitmap,
            ) != 0
                || bitmap.is_null()
            {
                return false;
            }
            let ok = write_png(bitmap, path, overwrite);
            dispose(bitmap);
            ok
        }
    }
}
pub(super) fn copy_text(owner: HWND, text: &str) -> bool {
    let s = w(text);
    unsafe {
        clipboard(owner, 13, s.len() * 2, |p| {
            std::ptr::copy_nonoverlapping(s.as_ptr(), p.cast(), s.len())
        })
    }
}
pub(super) fn copy(owner: HWND, image: &Canvas) -> bool {
    let bytes = (image.w * image.h * 4) as usize;
    unsafe {
        clipboard(owner, 8, 40 + bytes, |out| {
            write_dib(image, out);
        })
    }
}
pub(super) fn copy_color(owner: HWND, color: u32) -> bool {
    let s = w(&format!("#{:06X}", color & 0xffffff));
    unsafe {
        clipboard(owner, 13, s.len() * 2, |p| {
            std::ptr::copy_nonoverlapping(s.as_ptr(), p.cast(), s.len())
        })
    }
}
unsafe fn clipboard(owner: HWND, fmt: u32, n: usize, fill: impl FnOnce(*mut u8)) -> bool {
    let h = GlobalAlloc(2, n);
    if h.is_null() {
        return false;
    }
    let ptr = GlobalLock(h);
    if ptr.is_null() {
        GlobalFree(h);
        return false;
    }
    fill(ptr.cast());
    GlobalUnlock(h);
    for _ in 0..6 {
        if OpenClipboard(owner) != 0 {
            let ok = EmptyClipboard() != 0 && !SetClipboardData(fmt, h).is_null();
            CloseClipboard();
            if ok {
                return true;
            }
            break;
        }
        Sleep(12);
    }
    GlobalFree(h);
    false
}

unsafe fn write_dib(image: &Canvas, out: *mut u8) {
    let bytes = (image.w * image.h * 4) as usize;
    let mut header: BITMAPINFOHEADER = std::mem::zeroed();
    header.biSize = 40;
    header.biWidth = image.w;
    header.biHeight = image.h;
    header.biPlanes = 1;
    header.biBitCount = 32;
    header.biSizeImage = bytes as u32;
    out.cast::<BITMAPINFOHEADER>().write(header);
    // CF_DIB positive height: bottom-up BGRA, no file header.
    let stride = image.w as usize * 4;
    for y in 0..image.h as usize {
        std::ptr::copy_nonoverlapping(
            image.bits.add(y * stride),
            out.add(40 + bytes - (y + 1) * stride),
            stride,
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parallel_png_paths_are_unique() {
        let paths = std::thread::scope(|scope| {
            let batch = || {
                (0..128).map(|_| png_temp_path(Path::new("shots/image.png"))).collect::<Vec<_>>()
            };
            let other = scope.spawn(batch);
            let mut paths = batch();
            paths.extend(other.join().unwrap());
            paths
        });
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), 256);
        assert!(paths.iter().all(|p| p.parent() == Some(Path::new("shots"))));
    }

    #[test]
    fn clipboard_rows_and_dialog_layout() {
        assert_eq!(std::mem::size_of::<FileDialog>(), 152);
        assert_eq!(std::mem::size_of::<BITMAPINFOHEADER>(), 40);
        let gp = Rc::new(Gp::load().unwrap());
        let image = Canvas::new(&gp, 1, 2).unwrap();
        let mut out = [0u32; 12];
        unsafe {
            image.bits.cast::<u32>().write(0xffff0000);
            image.bits.cast::<u32>().add(1).write(0xff0000ff);
            write_dib(&image, out.as_mut_ptr().cast());
        }
        assert_eq!(&out[..4], &[40, 1, 2, 0x200001]);
        assert_eq!(&out[10..], &[0xff0000ff, 0xffff0000]);
    }
}
