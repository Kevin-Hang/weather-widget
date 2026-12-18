use super::*;
use std::collections::HashMap;
pub(super) const CLASS: &str = "WeatherWidget_Pin";
struct Pin {
    image: Rc<Canvas>,
    zoom: f32,
}
thread_local! {
    static PINS:RefCell<HashMap<HWND,Pin>>=RefCell::new(HashMap::new());
}
pub(super) fn any() -> bool {
    PINS.with_borrow(|m| !m.is_empty())
}
pub(super) unsafe fn close_all() {
    let list = PINS.with_borrow(|m| m.keys().copied().collect::<Vec<_>>());
    for h in list {
        DestroyWindow(h);
    }
}
pub(super) unsafe fn open(image: Canvas, Pt(x, y): Pt) -> bool {
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w(CLASS).as_ptr(),
        w("贴图 · 右键菜单").as_ptr(),
        WS_POPUP,
        x,
        y,
        image.w,
        image.h,
        NULL,
        NULL,
        GetModuleHandleW(std::ptr::null()),
        NULL,
    );
    if h.is_null() {
        return false;
    }
    PINS.with_borrow_mut(|m| {
        m.insert(
            h,
            Pin {
                image: Rc::new(image),
                zoom: 1.,
            },
        )
    });
    #[cfg(not(test))]
    {
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
    }
    invalidate(h);
    true
}
unsafe fn zoom(h: HWND, factor: f32) {
    let mut r = RECT::default();
    GetWindowRect(h, &mut r);
    let mut p = POINT::default();
    GetCursorPos(&mut p);
    let Some((x, y, w, hgt)) = PINS.with_borrow_mut(|m| {
        let pin = m.get_mut(&h)?;
        let scale = if factor == 0. {
            1.
        } else {
            (pin.zoom * factor).clamp(0.1, 8.)
        };
        let width = (pin.image.w as f32 * scale).round().max(1.) as i32;
        let height = (pin.image.h as f32 * scale).round().max(1.) as i32;
        if width > 32767 || height > 32767 {
            return None;
        }
        let ratio = scale / pin.zoom;
        pin.zoom = scale;
        let x = p.x - ((p.x - r.left) as f32 * ratio).round() as i32;
        let y = p.y - ((p.y - r.top) as f32 * ratio).round() as i32;
        Some((x, y, width, height))
    }) else {
        return;
    };
    SetWindowPos(h, HWND_TOPMOST, x, y, w, hgt, SWP_NOACTIVATE);
    invalidate(h);
}
unsafe fn command(h: HWND, id: usize) {
    let Some(image) = PINS.with_borrow(|m| m.get(&h).map(|p| p.image.clone())) else {
        return;
    };
    match id {
        1 => {
            if !io::copy(h, &image) {
                alert(h, "剪贴板暂时不可用。");
            }
        }
        2 => match io::dialog(h) {
            Ok(Some(path)) => {
                if !io::save(&image, &path, true) {
                    alert(h, "保存失败，请更换目录。");
                }
            }
            Err(err) => alert(h, err),
            _ => {}
        },
        3 => zoom(h, 0.),
        4 => {
            DestroyWindow(h);
        }
        _ => {}
    }
}
pub(super) unsafe extern "system" fn proc(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut r = RECT::default();
            GetClientRect(h, &mut r);
            PINS.with_borrow(|m| {
                if let Some(pin) = m.get(&h) {
                    let img = &pin.image;
                    SetStretchBltMode(dc, 4);
                    StretchBlt(
                        dc, 0, 0, r.right, r.bottom, img.hdc, 0, 0, img.w, img.h, SRCCOPY,
                    );
                }
            });
            EndPaint(h, &ps);
        }
        20 => return 1,
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            let coords = (pt.y as u16 as isize) << 16 | pt.x as u16 as isize;
            SendMessageW(h, 0xa1, 2, coords);
        }
        WM_MOUSEWHEEL => zoom(
            h,
            if (wp >> 16) as i16 > 0 {
                1.12
            } else {
                1. / 1.12
            },
        ),
        WM_RBUTTONUP => {
            let menu = CreatePopupMenu();
            for (i, s) in [
                "复制原图\tCtrl+C",
                "另存为…\tS",
                "恢复 100%\t0",
                "关闭贴图\tEsc",
            ]
            .iter()
            .enumerate()
            {
                AppendMenuW(menu, 0, i + 1, w(s).as_ptr());
            }
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            SetForegroundWindow(h);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                0,
                h,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            command(h, id as usize);
        }
        WM_KEYDOWN => match wp {
            27 => command(h, 4),
            67 if GetKeyState(17) < 0 => command(h, 1),
            83 => command(h, 2),
            48 => command(h, 3),
            _ => {}
        },
        WM_DESTROY => {
            PINS.with_borrow_mut(|m| m.remove(&h));
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

#[test]
fn multi_pin_lifetime_zoom_and_restore() {
    unsafe {
        register_class(CLASS, Some(proc), 32646);
        let gp = Rc::new(Gp::load().unwrap());
        for _ in 0..2 {
            assert!(open(Canvas::new(&gp, 300, 150).unwrap(), Pt(0, 0)));
        }
        let h = PINS.with_borrow(|m| {
            assert_eq!(m.len(), 2);
            *m.keys().next().unwrap()
        });
        assert_ne!(GetWindowLongPtrW(h, -20) as u32 & WS_EX_TOPMOST, 0);
        let mut r = RECT::default();
        SendMessageW(h, WM_MOUSEWHEEL, 120 << 16, 0);
        GetWindowRect(h, &mut r);
        assert_eq!(r.right - r.left, 336);
        SendMessageW(h, WM_KEYDOWN, 48, 0);
        GetWindowRect(h, &mut r);
        assert_eq!(r.right - r.left, 300);
        SendMessageW(h, WM_KEYDOWN, 27, 0);
        assert!(any());
        close_all();
        assert!(!any());
    }
}
