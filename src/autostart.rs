// 开机自启：HKCU\Software\Microsoft\Windows\CurrentVersion\Run 下的 REG_SZ 值。
// 只写当前用户，不需要管理员权限。
use crate::ffi::*;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "WeatherWidget";

fn w16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 注册表里写入的命令行：带引号，路径含空格也能正常启动
fn current_cmd() -> Option<String> {
    let p = std::env::current_exe().ok()?;
    let s = p.to_str()?.to_string();
    Some(format!("\"{s}\""))
}

unsafe fn open(sam: DWORD) -> Option<HANDLE> {
    let sub = w16(RUN_KEY);
    let mut hk: HANDLE = NULL;
    if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, sam, &mut hk) != ERROR_SUCCESS {
        return None;
    }
    Some(hk)
}

/// 读取当前登记的命令行（不存在返回 None）
fn stored_cmd() -> Option<String> {
    unsafe {
        let hk = open(KEY_READ)?;
        let name = w16(VALUE_NAME);
        let mut ty: DWORD = 0;
        let mut cb: DWORD = 0;
        let probe = RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut cb);
        if probe != ERROR_SUCCESS || cb == 0 {
            RegCloseKey(hk);
            return None;
        }
        let mut buf = vec![0u16; (cb as usize / 2) + 1];
        let mut cb2 = cb;
        let rc = RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr() as *mut u8, &mut cb2);
        RegCloseKey(hk);
        if rc != ERROR_SUCCESS {
            return None;
        }
        let n = (cb2 as usize / 2).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
    }
}

/// 是否已设置开机自启（只看值是否存在，不比对路径）
pub fn is_enabled() -> bool {
    stored_cmd().is_some()
}

fn write_cmd(cmd: &str) -> bool {
    unsafe {
        let hk = match open(KEY_SET_VALUE) {
            Some(h) => h,
            None => return false,
        };
        let name = w16(VALUE_NAME);
        let data = w16(cmd);
        let ok = RegSetValueExW(
            hk,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr() as *const u8,
            (data.len() * 2) as DWORD,
        ) == ERROR_SUCCESS;
        RegCloseKey(hk);
        ok
    }
}

fn remove_cmd() -> bool {
    unsafe {
        let hk = match open(KEY_SET_VALUE) {
            Some(h) => h,
            None => return false,
        };
        let name = w16(VALUE_NAME);
        let rc = RegDeleteValueW(hk, name.as_ptr());
        RegCloseKey(hk);
        // 值本来就不存在也算成功
        rc == ERROR_SUCCESS || !is_enabled()
    }
}

/// 开关开机自启，返回是否操作成功
pub fn set_enabled(on: bool) -> bool {
    if on {
        match current_cmd() {
            Some(cmd) => write_cmd(&cmd),
            None => false,
        }
    } else {
        remove_cmd()
    }
}

/// 启动时调用：已开启自启但 exe 被挪过位置时，把路径修正到当前位置。
/// 只会更新已存在的项，不会替用户偷偷打开自启。
pub fn sync_path() {
    if let Some(stored) = stored_cmd() {
        if let Some(now) = current_cmd() {
            if !stored.eq_ignore_ascii_case(&now) {
                let _ = write_cmd(&now);
                crate::dbg(&format!("autostart path fixed: {stored} -> {now}"));
            }
        }
    }
}
