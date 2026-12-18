use super::*;

fn fixture() -> Editor {
    let gp = Rc::new(Gp::load().unwrap());
    let src = Canvas::new(&gp, 960, 540).unwrap();
    unsafe {
        let pixels =
            std::slice::from_raw_parts_mut(src.bits.cast::<u32>(), (src.w * src.h) as usize);
        for (i, c) in pixels.iter_mut().enumerate() {
            let (x, y) = (i % 960, i / 960);
            *c = if (x / 8 + y / 8) % 2 == 0 {
                0x00f1f6f9
            } else {
                0x00e3edf3
            };
        }
    }
    Editor::from_image(gp, src, Pt(-960, 0)).unwrap()
}
fn draw(m: &mut Model, id: usize, start: Pt, end: Pt) {
    m.tool = id;
    m.down(start, 1.);
    m.update(end);
    m.up(end);
}
#[test]
fn reverse_drag_and_move_at_edge() {
    let mut m = Model::new(1920, 1080);
    draw(&mut m, 0, Pt(630, 300), Pt(-100, 100));
    assert_eq!(m.area, Some(Area(0, 100, 630, 200)));
    draw(&mut m, 0, Pt(50, 150), Pt(2500, 1500));
    assert_eq!(m.area, Some(Area(1290, 880, 630, 200)));
    draw(&mut m, 0, Pt(1290, 880), Pt(1000, 450));
    assert_eq!(m.area, Some(Area(1000, 450, 920, 630)));
    m.undo();
    draw(&mut m, 0, Pt(13, 55), Pt(13, 77));
    assert_eq!(m.area, None);
}
#[test]
fn all_eight_handles_stay_valid() {
    let mut m = Model::new(640, 480);
    let a = Area(60, 40, 500, 345);
    for p in a.handles() {
        for q in [Pt(-2, -3), Pt(900, 900)] {
            m.area = Some(a);
            draw(&mut m, 0, p, q);
            let b = m.area.unwrap();
            assert!(
                b.0 >= 0
                    && b.1 >= 0
                    && b.2 >= 1
                    && b.3 >= 1
                    && b.right() <= 640
                    && b.bottom() <= 480
            );
        }
    }
}
#[test]
fn tool_render_undo_and_color() {
    let mut e = fixture();
    draw(&mut e.model, 0, Pt(180, 120), Pt(500, 280));
    let original = e.result().unwrap().snapshot_argb();
    for tool in 1..=8 {
        if tool == 6 {
            e.model.tool = 6;
            let mut m = e.model.marker(Pt(220, 155), 1.);
            m.text = "天气 26°C".to_string();
            e.model.marks.push(m);
        } else {
            draw(&mut e.model, tool, Pt(211, 153), Pt(421, 196));
        }
        e.paint();
        assert_ne!(
            e.result().unwrap().snapshot_argb() == original,
            true,
            "tool {tool}"
        );
        e.model.undo();
        assert!(e.result().unwrap().snapshot_argb() == original);
    }
    e.model.cursor = Pt(0, 0);
    assert_eq!(e.rgb(), 0xfff1f6f9);
    e.model.cursor = Pt(8, 0);
    assert_eq!(e.rgb(), 0xffe3edf3);
}
#[test]
fn ui_never_appears_in_fullscreen_output() {
    let mut e = fixture();
    e.model.area = Some(e.model.bounds);
    for scale in [1., 1.25, 1.45] {
        e.scale = scale;
        e.paint();
        for (a, id) in &e.buttons {
            assert_eq!(e.hit(Pt(a.0 + a.2 / 2, a.1 + a.3 / 2)), Some(*id));
            assert!(a.0 >= 0 && a.right() <= e.src.w && a.bottom() <= e.src.h);
        }
        assert!(e.result().unwrap().snapshot_argb() == e.src.snapshot_argb());
    }
}
#[test]
fn png_save_without_overwriting_and_editor_preview() {
    let mut e = fixture();
    draw(&mut e.model, 0, Pt(143, 97), Pt(817, 366));
    draw(&mut e.model, 1, Pt(180, 131), Pt(469, 212));
    draw(&mut e.model, 3, Pt(580, 231), Pt(485, 197));
    draw(&mut e.model, 7, Pt(216, 164), Pt(431, 188));
    e.model.tool = 6;
    let mut m = e.model.marker(Pt(227, 154), 1.5);
    m.text = "天气预报   26°C".to_string();
    e.model.marks.push(m);
    draw(&mut e.model, 8, Pt(608, 242), Pt(608, 242));
    draw(&mut e.model, 5, Pt(199, 260), Pt(430, 310));
    e.model.tool = 3;
    e.paint();
    let dir = std::path::PathBuf::from("target").join(format!("shot-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("选区.png");
    let out = e.result().unwrap();
    assert!(io::save(&out, &file, true));
    assert!(!io::save(&e.frame, &file, false));
    let data = std::fs::read(&file).unwrap();
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&data[16..20], &674i32.to_be_bytes());
    assert_eq!(&data[20..24], &269i32.to_be_bytes());
    assert!(io::save(&out, &file, true));
    e.paint();
    assert!(io::save(&e.frame, &dir.join("preview.png"), true));
    println!("synthetic preview {}", dir.display());
}

#[test]
fn native_window_selection_text_and_cancel() {
    unsafe {
        register_class(CLASS, Some(proc), 32515);
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w(CLASS).as_ptr(),
            w("test").as_ptr(),
            WS_POPUP,
            0,
            0,
            960,
            540,
            NULL,
            NULL,
            GetModuleHandleW(std::ptr::null()),
            NULL,
        );
        assert!(!h.is_null());
        INFO.replace(Some(fixture()));
        ACTIVE.set(h);
        let at = |x: isize, y: isize| x | (y << 16);
        SendMessageW(h, WM_LBUTTONDOWN, 1, at(120, 110));
        SendMessageW(h, WM_MOUSEMOVE, 1, at(610, 320));
        SendMessageW(h, WM_LBUTTONUP, 0, at(610, 320));
        assert_eq!(read(|e| e.model.area), Some(Some(Area(120, 110, 490, 210))));
        SendMessageW(h, WM_KEYDOWN, 54, 0);
        SendMessageW(h, WM_LBUTTONDOWN, 1, at(150, 150));
        assert!(!EDIT.get().is_null());
        SetWindowTextW(EDIT.get(), w("中文输入").as_ptr());
        let mut key: MSG = std::mem::zeroed();
        key.hwnd = EDIT.get();
        key.message = WM_KEYDOWN;
        key.wParam = 13;
        assert!(filter(&key));
        assert_eq!(read(|e| e.model.marks[0].text.clone()).unwrap(), "中文输入");
        SendMessageW(h, WM_KEYDOWN, 27, 0);
        assert!(!active() && IsWindow(h) == 0 && read(|_| ()).is_none());
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop; does not write any desktop pixels"]
fn real_desktop_memory_only() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let gp = Rc::new(Gp::load().unwrap());
        let start = std::time::Instant::now();
        let mut editor = Editor::screen(gp).expect("screen capture");
        println!(
            "screen {} x {}, ready in {:?}",
            editor.src.w,
            editor.src.h,
            start.elapsed()
        );
        let sz = editor.model.bounds;
        assert_eq!(sz.2, GetSystemMetrics(SM_CXVIRTUALSCREEN));
        assert_eq!(sz.3, GetSystemMetrics(SM_CYVIRTUALSCREEN));
        draw(&mut editor.model, 0, Pt(0, 0), Pt(360, 160));
        draw(&mut editor.model, 1, Pt(34, 32), Pt(178, 121));
        editor.paint();
        let image = editor.result().unwrap();
        assert_eq!((image.w, image.h), (360, 160));
        let start = std::time::Instant::now();
        for _ in 0..10 {
            editor.paint();
        }
        println!("editor repaint {:?}", start.elapsed() / 10);
    }
}

#[test]
#[ignore = "checks supported shortcut registration then immediately releases it"]
fn hotkey_probe() {
    unsafe {
        for (i, (label, _, _)) in SHORTCUTS.iter().enumerate() {
            let mut cfg = Settings {
                tiny: false,
                key: i,
                auto: false,
                long: false,
                ocr: false,
                bound: false,
            };
            cfg.register(NULL);
            println!("{label} available = {}", cfg.bound);
            if cfg.bound {
                assert_ne!(UnregisterHotKey(NULL, HOT_ID as i32), 0);
                break;
            }
        }
    }
}

#[test]
fn incremental_matches_full_render() {
    let mut e = fixture();
    e.model.tool = 9;
    e.paint();
    for pt in [Pt(500, 400), Pt(916, 532), Pt(100, 45), Pt(650, 125)] {
        let old = e.model.cursor;
        e.model.update(pt);
        e.motion_damage(old, None, e.viewport);
        e.paint();
        let actual = e.frame.snapshot_argb();
        e.paint();
        assert!(actual == e.frame.snapshot_argb(), "picker {pt:?}");
    }
    e.model.tool = 0;
    e.model.down(Pt(170, 125), 1.);
    e.paint();
    for pt in [Pt(440, 270), Pt(500, 480), Pt(105, 52)] {
        let old = e.model.cursor;
        let area = e.model.area;
        e.model.update(pt);
        e.motion_damage(old, area, e.viewport);
        e.paint();
        let actual = e.frame.snapshot_argb();
        e.paint();
        assert!(actual == e.frame.snapshot_argb(), "select {pt:?}");
    }
}
#[test]
fn toolbar_capabilities() {
    let mut e = fixture();
    draw(&mut e.model, 0, Pt(110, 64), Pt(840, 355));
    let dir = std::path::PathBuf::from("target").join(format!("shot-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    jobs::mock_status(jobs::Capability::Ready(10000));
    e.paint();
    assert!(scroll::reason(&e).is_none());
    assert!(io::save(&e.frame, &dir.join("available.png"), true));
    e.model.area = Some(e.model.bounds);
    jobs::mock_status(jobs::Capability::Off("缺少 OCR 语言包"));
    e.paint();
    assert!(scroll::reason(&e).is_some());
    assert!(io::save(&e.frame, &dir.join("disabled.png"), true));
    jobs::mock_status(jobs::Capability::Unknown);
}
#[test]
fn rendered_document_incremental_assembly() {
    let gp = Rc::new(Gp::load().unwrap());
    let c = Canvas::new(&gp, 720, 1600).unwrap();
    let font = gp.font(&["Microsoft YaHei UI", "Segoe UI"], 19., false);
    let brush = gp.solid(0xff182434);
    unsafe {
        (gp.graphics_clear)(c.graphics, 0xffffffff);
    }
    let labels = [
        "Local OCR and image tools",
        "WeatherWidget · 键盘快捷键和颜色设置",
        "信息摘要及天气预报",
        "Capture a scrolling document and compare rows",
        "Next steps",
        "Automatic file naming and clipboard",
    ];
    for i in 0..40 {
        let rect = crate::gdiplus::RectF {
            X: 20.,
            Y: (12 + i * 39) as f32,
            Width: 675.,
            Height: 32.,
        };
        let s = format!(
            "{:02}   {}   {:.4}",
            i,
            labels[i % labels.len()],
            (i as f32 + 0.4).sin()
        );
        gp.draw_text(c.graphics, &s, rect, &font, &brush, 0, 0);
    }
    crate::gdiplus::free_brush(&gp, brush);
    let pixels = unsafe { std::slice::from_raw_parts(c.bits.cast::<u32>(), 720 * 1600) };
    let view = |y: usize| &pixels[y * 720..(y + 600) * 720];
    let mut strip = stitch::Strip::new(720, view(0).to_vec());
    let mut y = 0;
    for d in [70, 124, 240, 136, 280, 150] {
        y += d;
        assert_eq!(strip.push(view(y)), stitch::Step::Added(d));
    }
    assert!(strip.pixels == pixels);
}
#[test]
#[ignore = "local performance probe"]
fn picker_4k() {
    let gp = Rc::new(Gp::load().unwrap());
    let src = Canvas::new(&gp, 3840, 2160).unwrap();
    let mut e = Editor::from_image(gp, src, Pt(0, 0)).unwrap();
    e.model.tool = 9;
    e.paint();
    let mut times = vec![];
    for i in 1..=90 {
        let old = e.model.cursor;
        let t = std::time::Instant::now();
        e.model.cursor = Pt(200 + i * 32, 210 + i * 7);
        e.motion_damage(old, None, e.viewport);
        e.paint();
        times.push(t.elapsed().as_micros());
    }
    times.sort();
    println!("4K picker median {} us, p95 {} us", times[45], times[85]);
}
