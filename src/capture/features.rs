use super::*;
use std::path::PathBuf;
thread_local! {
    static RECENT:RefCell<Vec<PathBuf>>=const{RefCell::new(Vec::new())};
    static ROOT:Cell<HMENU>=const{Cell::new(NULL)};
    static POPUP:Cell<HMENU>=const{Cell::new(NULL)};
    static OCR_KEY:Cell<bool>=const{Cell::new(false)};
    static LONG_KEY:Cell<bool>=const{Cell::new(false)};
}
pub(super) unsafe fn refresh_ocr_key() {
    let h = OWNER.get();
    if h.is_null() {
        return;
    }
    if matches!(jobs::state(), jobs::Capability::Off(_)) || !SETTINGS.get().ocr {
        if OCR_KEY.replace(false) {
            UnregisterHotKey(h, OCR as i32);
        }
    } else if !OCR_KEY.get() {
        OCR_KEY.set(RegisterHotKey(h, OCR as i32, 0x4006, 84) != 0);
    }
}
pub(super) unsafe fn keys() {
    refresh_ocr_key();
    let h = OWNER.get();
    if !SETTINGS.get().long || scroll::disabled().is_some() {
        if LONG_KEY.replace(false) {
            UnregisterHotKey(h, LONG as i32);
        }
    } else if !LONG_KEY.get() {
        LONG_KEY.set(RegisterHotKey(h, LONG as i32, 0x4001, 67) != 0);
    }
}
pub(super) unsafe fn release(h: HWND) {
    if OCR_KEY.replace(false) {
        UnregisterHotKey(h, OCR as i32);
    }
    if LONG_KEY.replace(false) {
        UnregisterHotKey(h, LONG as i32);
    }
}
pub(super) unsafe fn append(menu: HMENU, sub: HMENU) {
    ROOT.set(menu);
    jobs::probe(false);
    let cfg = SETTINGS.get();
    for (n, name, key, on, bound, why) in [
        (
            0,
            "滚动长截图",
            "Alt+C",
            cfg.long,
            LONG_KEY.get(),
            scroll::disabled(),
        ),
        (
            1,
            if cfg.tiny {
                "提取文字 · Tiny"
            } else {
                "提取文字"
            },
            "Ctrl+Shift+T",
            cfg.ocr,
            OCR_KEY.get(),
            jobs::reason(None),
        ),
    ] {
        let suffix = if !on {
            "快捷键已关闭"
        } else if !bound {
            "快捷键占用"
        } else {
            key
        };
        let label = match why {
            Some(r) => format!("{name}（{r}）"),
            None => format!("{name}\t{suffix}"),
        };
        AppendMenuW(
            menu,
            if why.is_some() { MF_GRAYED } else { 0 },
            3105 + n,
            w(&label).as_ptr(),
        );
        AppendMenuW(
            sub,
            if on { MF_CHECKED } else { 0 },
            3107 + n,
            w(&format!("启用{name}快捷键  {key}")).as_ptr(),
        );
    }
    AppendMenuW(sub, MF_SEPARATOR, 0, std::ptr::null());
    let blocked = if jobs::reading() || jobs::installing() {
        MF_GRAYED
    } else {
        0
    };
    AppendMenuW(
        sub,
        blocked | if !cfg.tiny { MF_CHECKED } else { 0 },
        3115,
        w("OCR · Windows 系统识别").as_ptr(),
    );
    let progress = format!("OCR · 正在准备 Tiny  {}%", tiny::progress());
    let label = if jobs::installing() {
        &progress
    } else if cfg.tiny {
        "OCR · Tiny 离线识别"
    } else if tiny::installed() {
        "OCR · 启用 Tiny 离线识别"
    } else {
        "OCR · 下载并启用 Tiny（10.3 MiB）"
    };
    AppendMenuW(
        sub,
        blocked | if cfg.tiny { MF_CHECKED } else { 0 },
        3116,
        w(label).as_ptr(),
    );
    AppendMenuW(sub, 0, 3109, w("重新检测功能与快捷键").as_ptr());
    AppendMenuW(sub, MF_SEPARATOR, 0, std::ptr::null());
    let recent = CreatePopupMenu();
    POPUP.set(recent);
    AppendMenuW(recent, MF_GRAYED, 0, w("读取中…").as_ptr());
    AppendMenuW(menu, MF_POPUP, recent as usize, w("最近截图").as_ptr());
}
#[link(name = "user32")]
extern "system" {
    fn ModifyMenuW(menu: HMENU, which: u32, flags: u32, new_id: usize, name: LPCWSTR) -> BOOL;
    fn DeleteMenu(menu: HMENU, pos: u32, flags: u32) -> BOOL;
}
pub(super) unsafe fn update_menu() {
    let menu = ROOT.get();
    if menu.is_null() {
        return;
    }
    let suffix = if !SETTINGS.get().ocr {
        "快捷键已关闭"
    } else if !OCR_KEY.get() {
        "快捷键占用"
    } else {
        "Ctrl+Shift+T"
    };
    let why = jobs::reason(None);
    let label = match why {
        Some(r) => format!("提取文字（{r}）"),
        None if SETTINGS.get().tiny => format!("提取文字 · Tiny\t{suffix}"),
        None => format!("提取文字\t{suffix}"),
    };
    ModifyMenuW(
        menu,
        3106,
        if why.is_some() { MF_GRAYED } else { 0 },
        3106,
        w(&label).as_ptr(),
    );
}
pub(super) fn dismiss() {
    ROOT.set(NULL);
    POPUP.set(NULL);
}
pub(super) unsafe fn populate(m: HMENU) {
    if m.is_null() || POPUP.get() != m {
        return;
    }
    while DeleteMenu(m, 0, 0x400) != 0 {}
    let files = recent(&io::folder());
    if files.is_empty() {
        AppendMenuW(m, MF_GRAYED, 0, w("暂无自动保存的截图").as_ptr());
    }
    for (i, p) in files.iter().enumerate() {
        let name = p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .replace('&', "&&");
        AppendMenuW(m, 0, 3120 + i, w(&name).as_ptr());
    }
    RECENT.replace(files);
}
fn recent(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut top = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("截图-")
                || !name.ends_with(".png")
                || !e.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            top.insert(e.path());
            if top.len() > 10 {
                top.pop_first();
            }
        }
    }
    top.into_iter().rev().collect()
}
pub(super) fn open(h: HWND, id: usize) {
    let path = RECENT.with_borrow(|v| v.get(id - 3120).cloned());
    if let Some(path) = path {
        io::open_file(h, &path);
    }
}
pub(super) fn forget() {
    dismiss();
    RECENT.replace(vec![]);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "user32")]
    extern "system" {
        fn GetMenuState(m: HMENU, which: u32, flags: u32) -> UINT;
    }
    #[test]
    fn menu_disabled_then_available() {
        unsafe {
            let root = CreatePopupMenu();
            let sub = CreatePopupMenu();
            jobs::mock_status(jobs::Capability::Off("缺少 OCR 语言包"));
            append(root, sub);
            assert_ne!(GetMenuState(root, 3106, 0) & MF_GRAYED, 0);
            assert_eq!(GetMenuState(root, 3105, 0) & MF_GRAYED, 0);
            jobs::mock_status(jobs::Capability::Ready(10000));
            update_menu();
            assert_eq!(GetMenuState(root, 3106, 0) & MF_GRAYED, 0);
            forget();
            DestroyMenu(root);
            DestroyMenu(sub);
            jobs::mock_status(jobs::Capability::Unknown);
        }
    }
    #[test]
    fn history_is_local_filtered_and_bounded() {
        let dir = PathBuf::from("target").join(format!("history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 1..=15 {
            std::fs::write(dir.join(format!("截图-{i:02}.png")), b"").unwrap();
        }
        std::fs::write(dir.join("unrelated.png"), b"").unwrap();
        std::fs::write(dir.join("截图-999.png.exe"), b"").unwrap();
        let paths = recent(&dir);
        assert_eq!(paths.len(), 10);
        assert_eq!(paths[0], dir.join("截图-15.png"));
        assert_eq!(paths[9], dir.join("截图-06.png"));
    }
}
