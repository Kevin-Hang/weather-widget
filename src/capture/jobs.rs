//! A bounded set of short-lived tasks. Poll only while there is work.
//! No WinRT, GDI+ or HWND objects are passed between threads.
use super::*;
use std::{
    path::PathBuf,
    thread::{Builder, JoinHandle},
};

pub(super) const TIMER: usize = 21;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Capability {
    Unknown,
    Checking,
    Ready(u32),
    Off(&'static str),
}
enum Done {
    Installed(Result<(), String>),
    Tiny(u64, Option<tiny::Session>, Result<String, &'static str>),
    Probe(Result<u32, &'static str>),
    Ocr(u64, Result<String, &'static str>),
    Saved(Option<io::Pixels>),
}
thread_local! {
    static INSTALLING:RefCell<Option<JoinHandle<Done>>>=const{RefCell::new(None)};
    static LAST_PROGRESS:Cell<usize>=const{Cell::new(0)};
    static WORK:RefCell<Vec<JoinHandle<Done>>>=const{RefCell::new(Vec::new())};
    static STATUS:Cell<Capability>=const{Cell::new(Capability::Unknown)};
    static WRITERS:Cell<usize>=const{Cell::new(0)};
    static TOKEN:Cell<u64>=const{Cell::new(0)};
    static READING:Cell<bool>=const{Cell::new(false)};
}
pub(super) fn state() -> Capability {
    if SETTINGS.get().tiny {
        Capability::Ready(10000)
    } else {
        STATUS.get()
    }
}
pub(super) fn pending() -> bool {
    installing() || READING.get() || WRITERS.get() > 0
}
pub(super) fn installing() -> bool {
    INSTALLING.with_borrow(Option::is_some)
}
pub(super) fn install(h: HWND) {
    if SETTINGS.get().tiny || installing() {
        return;
    }
    if !tiny::installed()
        && unsafe {
            MessageBoxW(h,w("将从 GitHub 下载 Tiny 识别引擎、模型和字典（约 10.3 MiB）。识别在本机完成，空闲 60 秒后自动释放。是否继续？").as_ptr(),w("天气组件 · 启用 Tiny").as_ptr(),0x40024)
        } != 6
    {
        return;
    }
    if unsafe { SetTimer(h, TIMER, 65, NULL) } == 0 {
        alert(h, "无法启动进度检查。");
        return;
    }
    if let Ok(task) = Builder::new()
        .name("tiny-download".into())
        .spawn(|| Done::Installed(tiny::install()))
    {
        LAST_PROGRESS.set(0);
        INSTALLING.replace(Some(task));
        crate::with_app(|a| a.set_notice("正在准备 Tiny…"));
        crate::redraw();
    } else {
        alert(h, "无法启动 Tiny 下载任务。");
    }
}
pub(super) fn reading() -> bool {
    READING.get()
}
fn submit(job: impl FnOnce() -> Done + Send + 'static) -> bool {
    let owner = OWNER.get();
    if owner.is_null() || unsafe { SetTimer(owner, TIMER, 65, NULL) } == 0 {
        return false;
    }
    let Ok(handle) = Builder::new().name("capture".into()).spawn(job) else {
        return false;
    };
    WORK.with_borrow_mut(|v| v.push(handle));
    true
}
pub(super) fn probe(retry: bool) {
    if SETTINGS.get().tiny
        || READING.get()
        || state() == Capability::Checking
        || (!retry && state() != Capability::Unknown)
    {
        return;
    }
    STATUS.set(if submit(|| Done::Probe(ocr::probe())) {
        Capability::Checking
    } else {
        Capability::Off("无法启动检测")
    });
}
pub(super) fn reason(area: Option<Area>) -> Option<&'static str> {
    if reading() {
        return Some("正在识别");
    }
    match state() {
        Capability::Checking | Capability::Unknown => Some("正在检测"),
        Capability::Off(s) => Some(s),
        Capability::Ready(limit) => match area {
            Some(Area(_, _, w, h)) if w < 12 || h < 12 => Some("选区太小"),
            Some(Area(_, _, w, h)) if SETTINGS.get().tiny && w as i64 * h as i64 > 12_000_000 => {
                Some("请缩小选区")
            }
            Some(Area(_, _, w, h)) if w.max(h) as u32 > limit => Some("超出识别尺寸"),
            _ => None,
        },
    }
}
pub(super) fn cancel() {
    TOKEN.set(TOKEN.get().wrapping_add(1));
}
pub(super) unsafe fn recognize(h: HWND) {
    if reading() {
        return;
    }
    let Some(image) = read(Editor::result).flatten() else {
        alert(h, "无法生成识别图像，请缩小选区。");
        return;
    };
    check_tiny();
    cancel();
    let id = TOKEN.get();
    let submitted = if SETTINGS.get().tiny {
        let Some(rgb) = tiny::Image::new(&image) else {
            alert(h, "请缩小选区后重试。");
            return;
        };
        let rgb = std::sync::Arc::new(rgb);
        let previous = tiny::take();
        submit(move || match tiny::recognize(previous, rgb.clone()) {
            Some((session, text)) if tiny::installed() => Done::Tiny(id, Some(session), Ok(text)),
            _ => Done::Tiny(id, None, rgb.fallback()),
        })
    } else {
        let gray = match ocr::Gray::new(&image) {
            Ok(v) => v,
            Err(e) => {
                alert(h, e);
                return;
            }
        };
        submit(move || Done::Ocr(id, ocr::recognize(gray)))
    };
    if submitted {
        READING.set(true);
        modify(|e| e.locked = true);
        invalidate(h);
    } else {
        STATUS.set(Capability::Off("无法启动识别"));
        invalidate(h);
        alert(h, "OCR 不可用，请从托盘重新检测。");
    }
}
pub(super) fn save(h: HWND, image: &Canvas, path: Option<PathBuf>) -> bool {
    if WRITERS.get() >= 2 {
        alert(h, "正在保存其他截图，请稍后再试。");
        return false;
    }
    let Some(mut pixels) = io::Pixels::new(image) else {
        alert(h, "保存所需内存不足，请缩小选区。");
        return false;
    };
    let overwrite = path.is_some();
    if !submit(move || {
        let ok = path
            .or_else(io::auto_path)
            .is_some_and(|p| pixels.write(&p, overwrite));
        Done::Saved((!ok).then_some(pixels))
    }) {
        alert(h, "无法启动后台保存，请重试。");
        return false;
    }
    WRITERS.set(WRITERS.get() + 1);
    true
}
unsafe fn complete(done: Done, exiting: bool) {
    let hwnd = ACTIVE.get();
    match done {
        Done::Installed(result) => {
            if !exiting {
                match result {
                    Ok(()) => {
                        set_tiny(true);
                        crate::with_app(|a| a.set_notice("Tiny 已启用"));
                        if !active() {
                            alert(
                                OWNER.get(),
                                "Tiny 已启用。下次提取文字时加载，空闲 60 秒自动释放。",
                            );
                        }
                    }
                    Err(e) => {
                        crate::with_app(|a| a.set_notice("Tiny 准备失败"));
                        if !active() {
                            alert(
                                OWNER.get(),
                                &format!("未启用 Tiny，{e}。可在截图设置重试。"),
                            );
                        }
                    }
                }
                crate::redraw();
                invalidate(hwnd);
            }
        }
        Done::Tiny(id, session, result) => {
            let failed = session.is_none();
            if !exiting {
                if failed {
                    set_tiny(false);
                    if result.is_ok() {
                        STATUS.set(Capability::Unknown);
                    }
                } else if SETTINGS.get().tiny && tiny::installed() {
                    if let Some(session) = session {
                        tiny::store(session);
                    }
                } else {
                    check_tiny();
                }
            }
            let copied = failed
                && result.as_ref().is_ok_and(|text| !text.trim().is_empty())
                && id == TOKEN.get();
            complete(Done::Ocr(id, result), exiting);
            if failed && !exiting {
                probe(true);
                if copied && ACTIVE.get().is_null() {
                    crate::with_app(|a| a.set_notice("Tiny 不可用，已用系统识别"));
                    crate::redraw();
                }
            }
        }
        Done::Probe(status) => {
            STATUS.set(match status {
                Ok(n) if n > 0 => Capability::Ready(n),
                Ok(_) => Capability::Off("无可用识别引擎"),
                Err(s) => Capability::Off(s),
            });
            if !exiting && !SETTINGS.get().tiny {
                refresh_ocr_key();
                features::update_menu();
                if !hwnd.is_null() {
                    if matches!(state(), Capability::Off(_))
                        && read(|e| e.mode == OCR && e.model.area.is_none()) == Some(true)
                    {
                        modify(|e| e.mode = 0);
                        alert(
                            hwnd,
                            &format!(
                                "文字识别不可用，{}。可从截图设置重新检测。",
                                reason(None).unwrap_or("系统不支持")
                            ),
                        );
                    }
                    invalidate(hwnd);
                    if read(|e| e.mode == OCR && e.model.area.is_some() && e.model.drag.is_none())
                        == Some(true)
                    {
                        action(hwnd, OCR);
                    }
                }
            }
        }
        Done::Ocr(id, res) => {
            READING.set(false);
            if exiting || id != TOKEN.get() || hwnd.is_null() {
                if !hwnd.is_null() {
                    invalidate(hwnd);
                }
                return;
            }
            modify(|e| {
                e.locked = false;
                e.mode = 0;
            });
            match res {
                Ok(text) if text.trim().is_empty() => alert(hwnd, "没有识别到文字，请调整选区。"),
                Ok(text) => {
                    if io::copy_text(hwnd, &text) {
                        finish(hwnd, true);
                        crate::with_app(|a| a.set_notice("识别文字已复制"));
                        crate::redraw();
                        return;
                    } else {
                        alert(hwnd, "识别成功，但剪贴板忙，请按 T 重试。");
                    }
                }
                Err(e) => {
                    if !e.contains("超时") {
                        STATUS.set(Capability::Off(e));
                        refresh_ocr_key();
                    }
                    alert(hwnd, &format!("OCR 暂不可用，{e}。可从截图设置重新检测。"));
                }
            }
            invalidate(hwnd);
        }
        Done::Saved(data) => {
            WRITERS.set(WRITERS.get().saturating_sub(1));
            if let Some(mut pixels) = data {
                let parent = if exiting { NULL } else { OWNER.get() };
                loop {
                    alert(
                        parent,
                        "PNG 保存失败。请选择其他位置重试，取消将放弃本次文件保存。",
                    );
                    let Ok(Some(path)) = io::dialog(parent) else {
                        break;
                    };
                    if pixels.write(&path, true) {
                        break;
                    }
                }
            }
        }
    }
}
pub(super) unsafe fn poll(exiting: bool) {
    // Never wait on a network request at shutdown. Only verified complete
    // files are published, and an interrupted install leaves Tiny off.
    if exiting {
        INSTALLING.take();
    } else if INSTALLING.with_borrow(|t| t.as_ref().is_some_and(JoinHandle::is_finished)) {
        if let Some(task) = INSTALLING.take() {
            complete(
                task.join()
                    .unwrap_or_else(|_| Done::Installed(Err("准备失败".into()))),
                false,
            );
        }
    } else if installing() && !active() {
        let n = tiny::progress();
        if n != LAST_PROGRESS.replace(n) {
            crate::with_app(|a| a.set_notice(format!("Tiny 下载进度 {n}%")));
            crate::redraw();
        }
    }
    let finished = WORK.with_borrow_mut(|tasks| {
        let mut done = vec![];
        for i in (0..tasks.len()).rev() {
            if exiting || tasks[i].is_finished() {
                done.push(tasks.swap_remove(i));
            }
        }
        if tasks.is_empty() && !installing() {
            KillTimer(OWNER.get(), TIMER);
        }
        done
    });
    for task in finished {
        if let Ok(result) = task.join() {
            complete(result, exiting);
        }
    }
}

#[cfg(test)]
pub(super) fn mock_status(s: Capability) {
    STATUS.set(s);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_states_and_size_checks() {
        mock_status(Capability::Off("缺少 OCR 语言包"));
        assert_eq!(reason(None), Some("缺少 OCR 语言包"));
        mock_status(Capability::Ready(4096));
        assert_eq!(reason(Some(Area(0, 0, 4097, 500))), Some("超出识别尺寸"));
        assert_eq!(reason(Some(Area(0, 0, 100, 5))), Some("选区太小"));
        assert!(reason(Some(Area(0, 0, 1080, 720))).is_none());
        mock_status(Capability::Unknown);
    }
    #[test]
    fn async_save_drains_before_shutdown() {
        unsafe {
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w("STATIC").as_ptr(),
                w("save test").as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                NULL,
                NULL,
                GetModuleHandleW(std::ptr::null()),
                NULL,
            );
            assert!(!h.is_null());
            OWNER.set(h);
            let gp = Rc::new(Gp::load().unwrap());
            let image = Canvas::new(&gp, 480, 260).unwrap();
            (gp.graphics_clear)(image.graphics, 0xff14527b);
            let file =
                PathBuf::from("target").join(format!("background-{}.png", std::process::id()));
            assert!(save(h, &image, Some(file.clone())));
            drop(image);
            assert_eq!(WRITERS.get(), 1);
            poll(true);
            assert_eq!(WRITERS.get(), 0);
            assert!(WORK.with_borrow(|v| v.is_empty()));
            let buf = std::fs::read(file).unwrap();
            assert_eq!(&buf[16..20], &480u32.to_be_bytes());
            DestroyWindow(h);
            OWNER.set(NULL);
        }
    }
}
