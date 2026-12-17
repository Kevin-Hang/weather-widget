// GDI+ 动态加载封装：gdiplus.dll 是系统组件，用 GetProcAddress 加载，不生成导入库。
#![allow(non_snake_case, dead_code)]

use crate::ffi::*;
use std::ffi::c_void;

pub type GpStatus = i32;
pub type ARGB = u32;
pub type REAL = f32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RectF {
    pub X: REAL,
    pub Y: REAL,
    pub Width: REAL,
    pub Height: REAL,
}

#[repr(C)]
struct GdiplusStartupInput {
    GdiplusVersion: u32,
    DebugEventCallback: *mut c_void,
    SuppressBackgroundThread: BOOL,
    SuppressExternalCodecs: BOOL,
}

#[repr(C)]
struct GdiplusStartupOutput {
    NotificationHook: *mut c_void,
    NotificationUnhook: *mut c_void,
}

// 枚举常量
pub const UNIT_PIXEL: i32 = 2;
pub const FILL_MODE_WINDING: i32 = 1;
pub const SMOOTHING_ANTIALIAS: i32 = 4;
pub const TEXT_HINT_ANTIALIAS_GRIDFIT: i32 = 3;
pub const PIXEL_OFFSET_HALF: i32 = 4;
pub const COMPOSITING_QUALITY_HIGH: i32 = 2;
pub const ALIGN_NEAR: i32 = 0;
pub const ALIGN_CENTER: i32 = 1;
pub const ALIGN_FAR: i32 = 2;
pub const GRADIENT_HORIZONTAL: i32 = 0;
pub const GRADIENT_VERTICAL: i32 = 1;
pub const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
pub const FONT_STYLE_REGULAR: i32 = 0;
pub const FONT_STYLE_BOLD: i32 = 1;
pub const STRING_FORMAT_NO_WRAP: i32 = 0x1000;
pub const STRING_FORMAT_NO_CLIP: i32 = 0x4000;
pub const LINE_CAP_ROUND: i32 = 2;

macro_rules! fnptr {
    ($name:ident, ($($arg:ty),*) -> $ret:ty) => {
        pub type $name = unsafe extern "system" fn($($arg),*) -> $ret;
    };
}

type FStartup = unsafe extern "system" fn(*mut usize, *const GdiplusStartupInput, *mut GdiplusStartupOutput) -> GpStatus;
fnptr!(FShutdown, (usize) -> ());
fnptr!(FCreateBitmapFromScan0, (i32, i32, i32, i32, *mut u8, *mut *mut c_void) -> GpStatus);
fnptr!(FGetImageGraphicsContext, (*mut c_void, *mut *mut c_void) -> GpStatus);
fnptr!(FDeleteGraphics, (*mut c_void) -> GpStatus);
fnptr!(FDisposeImage, (*mut c_void) -> GpStatus);
fnptr!(FGraphicsClear, (*mut c_void, ARGB) -> GpStatus);
fnptr!(FSetInt, (*mut c_void, i32) -> GpStatus);
fnptr!(FCreateSolidFill, (ARGB, *mut *mut c_void) -> GpStatus);
fnptr!(FSetSolidFillColor, (*mut c_void, ARGB) -> GpStatus);
fnptr!(FDeleteBrush, (*mut c_void) -> GpStatus);
fnptr!(FCreateLineBrushFromRect, (*const RectF, ARGB, ARGB, i32, i32, *mut *mut c_void) -> GpStatus);
fnptr!(FCreatePath, (i32, *mut *mut c_void) -> GpStatus);
fnptr!(FDeletePath, (*mut c_void) -> GpStatus);
fnptr!(FPathNoArg, (*mut c_void) -> GpStatus);
fnptr!(FPathRect, (*mut c_void, REAL, REAL, REAL, REAL) -> GpStatus);
fnptr!(FPathArc, (*mut c_void, REAL, REAL, REAL, REAL, REAL, REAL) -> GpStatus);
fnptr!(FGfxFillPath, (*mut c_void, *mut c_void, *mut c_void) -> GpStatus);
fnptr!(FGfxDrawPath, (*mut c_void, *mut c_void, *mut c_void) -> GpStatus);
fnptr!(FGfxShape, (*mut c_void, *mut c_void, REAL, REAL, REAL, REAL) -> GpStatus);
fnptr!(FGfxLine, (*mut c_void, *mut c_void, REAL, REAL, REAL, REAL) -> GpStatus);
fnptr!(FCreatePen1, (ARGB, REAL, i32, *mut *mut c_void) -> GpStatus);
fnptr!(FSetPenLineCap, (*mut c_void, i32, i32, i32) -> GpStatus);
fnptr!(FSetPenWidth, (*mut c_void, REAL) -> GpStatus);
fnptr!(FDeletePen, (*mut c_void) -> GpStatus);
fnptr!(FCreateFontFamily, (*const u16, *mut c_void, *mut *mut c_void) -> GpStatus);
fnptr!(FDeleteFontFamily, (*mut c_void) -> GpStatus);
fnptr!(FCreateFont, (*mut c_void, REAL, i32, i32, *mut *mut c_void) -> GpStatus);
fnptr!(FDeleteFont, (*mut c_void) -> GpStatus);
fnptr!(FCreateStringFormat, (i32, u16, *mut *mut c_void) -> GpStatus);
fnptr!(FDeleteStringFormat, (*mut c_void) -> GpStatus);
fnptr!(FSetStringAlign, (*mut c_void, i32) -> GpStatus);
fnptr!(FDrawString, (*mut c_void, *const u16, i32, *mut c_void, *const RectF, *mut c_void, *mut c_void) -> GpStatus);
fnptr!(FMeasureString, (*mut c_void, *const u16, i32, *mut c_void, *const RectF, *mut c_void, *mut RectF, *mut i32, *mut i32) -> GpStatus);
fnptr!(FLoadImageFromFile, (*const u16, *mut *mut c_void) -> GpStatus);
fnptr!(FGetImageWH, (*mut c_void, *mut i32) -> GpStatus);
fnptr!(FDrawImageRectI, (*mut c_void, *mut c_void, i32, i32, i32, i32) -> GpStatus);
fnptr!(FSetClipRect, (*mut c_void, REAL, REAL, REAL, REAL, i32) -> GpStatus);
fnptr!(FResetClip, (*mut c_void) -> GpStatus);

pub struct Gp {
    token: usize,
    pub shutdown: FShutdown,
    pub create_bitmap_from_scan0: FCreateBitmapFromScan0,
    pub get_image_graphics_context: FGetImageGraphicsContext,
    pub delete_graphics: FDeleteGraphics,
    pub dispose_image: FDisposeImage,
    pub graphics_clear: FGraphicsClear,
    pub set_smoothing_mode: FSetInt,
    pub set_text_rendering_hint: FSetInt,
    pub set_pixel_offset_mode: FSetInt,
    pub set_compositing_quality: FSetInt,
    pub create_solid_fill: FCreateSolidFill,
    pub set_solid_fill_color: FSetSolidFillColor,
    pub delete_brush: FDeleteBrush,
    pub create_line_brush: FCreateLineBrushFromRect,
    pub create_path: FCreatePath,
    pub delete_path: FDeletePath,
    pub start_path_figure: FPathNoArg,
    pub close_path_figure: FPathNoArg,
    pub add_path_arc: FPathArc,
    pub add_path_ellipse: FPathRect,
    pub add_path_rectangle: FPathRect,
    pub add_path_line: FPathRect,
    pub fill_path: FGfxFillPath,
    pub draw_path: FGfxDrawPath,
    pub fill_ellipse: FGfxShape,
    pub draw_ellipse: FGfxShape,
    pub fill_rectangle: FGfxShape,
    pub draw_rectangle: FGfxShape,
    pub draw_line: FGfxLine,
    pub create_pen: FCreatePen1,
    pub set_pen_width: FSetPenWidth,
    pub delete_pen: FDeletePen,
    pub set_pen_line_cap: Option<FSetPenLineCap>,
    pub create_font_family: FCreateFontFamily,
    pub delete_font_family: FDeleteFontFamily,
    pub create_font: FCreateFont,
    pub delete_font: FDeleteFont,
    pub create_string_format: FCreateStringFormat,
    pub delete_string_format: FDeleteStringFormat,
    pub set_string_align: FSetStringAlign,
    pub set_string_line_align: FSetStringAlign,
    pub set_string_flags: FSetInt,
    pub set_compositing_mode: Option<FSetInt>,
    pub draw_string: FDrawString,
    pub measure_string: FMeasureString,
    pub load_image_from_file: Option<FLoadImageFromFile>,
    pub get_image_width: Option<FGetImageWH>,
    pub get_image_height: Option<FGetImageWH>,
    pub draw_image_rect_i: Option<FDrawImageRectI>,
    pub set_clip_rect: Option<FSetClipRect>,
    pub reset_clip: Option<FResetClip>,
}

unsafe fn sym<T>(m: HINSTANCE, name: &str) -> Option<T> {
    let mut c = name.as_bytes().to_vec();
    c.push(0);
    let p = GetProcAddress(m, c.as_ptr());
    if p.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&p))
    }
}

unsafe fn req<T>(m: HINSTANCE, name: &str) -> Option<T> {
    match sym::<T>(m, name) {
        Some(f) => Some(f),
        None => {
            eprintln!("gdiplus: 缺少符号 {name}");
            None
        }
    }
}

impl Gp {
    pub fn load() -> Option<Gp> {
        unsafe {
            let name: Vec<u16> = "gdiplus.dll\0".encode_utf16().collect();
            let m = LoadLibraryW(name.as_ptr());
            if m.is_null() {
                return None;
            }
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: std::ptr::null_mut(),
                SuppressBackgroundThread: 0,
                SuppressExternalCodecs: 0,
            };
            let startup: FStartup = req(m, "GdiplusStartup")?;
            let mut token: usize = 0;
            let mut out = GdiplusStartupOutput {
                NotificationHook: std::ptr::null_mut(),
                NotificationUnhook: std::ptr::null_mut(),
            };
            if startup(&mut token, &input, &mut out) != 0 {
                return None;
            }
            Some(Gp {
                token,
                shutdown: req(m, "GdiplusShutdown")?,
                create_bitmap_from_scan0: req(m, "GdipCreateBitmapFromScan0")?,
                get_image_graphics_context: req(m, "GdipGetImageGraphicsContext")?,
                delete_graphics: req(m, "GdipDeleteGraphics")?,
                dispose_image: req(m, "GdipDisposeImage")?,
                graphics_clear: req(m, "GdipGraphicsClear")?,
                set_smoothing_mode: req(m, "GdipSetSmoothingMode")?,
                set_text_rendering_hint: req(m, "GdipSetTextRenderingHint")?,
                set_pixel_offset_mode: req(m, "GdipSetPixelOffsetMode")?,
                set_compositing_quality: req(m, "GdipSetCompositingQuality")?,
                create_solid_fill: req(m, "GdipCreateSolidFill")?,
                set_solid_fill_color: req(m, "GdipSetSolidFillColor")?,
                delete_brush: req(m, "GdipDeleteBrush")?,
                create_line_brush: req(m, "GdipCreateLineBrushFromRect")?,
                create_path: req(m, "GdipCreatePath")?,
                delete_path: req(m, "GdipDeletePath")?,
                start_path_figure: req(m, "GdipStartPathFigure")?,
                close_path_figure: req(m, "GdipClosePathFigure")?,
                add_path_arc: req(m, "GdipAddPathArc")?,
                add_path_ellipse: req(m, "GdipAddPathEllipse")?,
                add_path_rectangle: req(m, "GdipAddPathRectangle")?,
                add_path_line: req(m, "GdipAddPathLine")?,
                fill_path: req(m, "GdipFillPath")?,
                draw_path: req(m, "GdipDrawPath")?,
                fill_ellipse: req(m, "GdipFillEllipse")?,
                draw_ellipse: req(m, "GdipDrawEllipse")?,
                fill_rectangle: req(m, "GdipFillRectangle")?,
                draw_rectangle: req(m, "GdipDrawRectangle")?,
                draw_line: req(m, "GdipDrawLine")?,
                create_pen: req(m, "GdipCreatePen1")?,
                set_pen_width: req(m, "GdipSetPenWidth")?,
                delete_pen: req(m, "GdipDeletePen")?,
                set_pen_line_cap: sym(m, "GdipSetPenLineCap197819"),
                create_font_family: req(m, "GdipCreateFontFamilyFromName")?,
                delete_font_family: req(m, "GdipDeleteFontFamily")?,
                create_font: req(m, "GdipCreateFont")?,
                delete_font: req(m, "GdipDeleteFont")?,
                create_string_format: req(m, "GdipCreateStringFormat")?,
                delete_string_format: req(m, "GdipDeleteStringFormat")?,
                set_string_align: req(m, "GdipSetStringFormatAlign")?,
                set_string_line_align: req(m, "GdipSetStringFormatLineAlign")?,
                set_string_flags: req(m, "GdipSetStringFormatFlags")?,
                set_compositing_mode: sym(m, "GdipSetCompositingMode"),
                draw_string: req(m, "GdipDrawString")?,
                measure_string: req(m, "GdipMeasureString")?,
                load_image_from_file: sym(m, "GdipLoadImageFromFile"),
                get_image_width: sym(m, "GdipGetImageWidth"),
                get_image_height: sym(m, "GdipGetImageHeight"),
                draw_image_rect_i: sym(m, "GdipDrawImageRectI"),
                set_clip_rect: sym(m, "GdipSetClipRect"),
                reset_clip: sym(m, "GdipResetClip"),
            })
        }
    }

    pub fn solid(&self, argb: ARGB) -> Brush {
        let mut p: *mut c_void = std::ptr::null_mut();
        unsafe { (self.create_solid_fill)(argb, &mut p) };
        Brush { raw: p }
    }

    pub fn pen(&self, argb: ARGB, width: REAL) -> Pen {
        let mut p: *mut c_void = std::ptr::null_mut();
        unsafe { (self.create_pen)(argb, width, UNIT_PIXEL, &mut p) };
        if let Some(f) = self.set_pen_line_cap {
            unsafe { f(p, LINE_CAP_ROUND, LINE_CAP_ROUND, 0) };
        }
        Pen { raw: p }
    }

    pub fn line_brush(&self, rect: RectF, c1: ARGB, c2: ARGB, mode: i32) -> Brush {
        let mut p: *mut c_void = std::ptr::null_mut();
        // WrapModeTile = 0
        unsafe { (self.create_line_brush)(&rect, c1, c2, mode, 0, &mut p) };
        Brush { raw: p }
    }

    pub fn path(&self) -> Path<'_> {
        let mut p: *mut c_void = std::ptr::null_mut();
        unsafe { (self.create_path)(FILL_MODE_WINDING, &mut p) };
        Path { raw: p, gp: self }
    }

    pub fn font(&self, families: &[&str], size: REAL, bold: bool) -> Font<'_> {
        for fam in families {
            let w: Vec<u16> = fam.encode_utf16().chain(std::iter::once(0)).collect();
            let mut f: *mut c_void = std::ptr::null_mut();
            let st = unsafe { (self.create_font_family)(w.as_ptr(), std::ptr::null_mut(), &mut f) };
            if st == 0 && !f.is_null() {
                let mut font: *mut c_void = std::ptr::null_mut();
                let style = if bold { FONT_STYLE_BOLD } else { FONT_STYLE_REGULAR };
                let st2 = unsafe { (self.create_font)(f, size, style, UNIT_PIXEL, &mut font) };
                if st2 == 0 && !font.is_null() {
                    return Font { raw: font, family: f, gp: self };
                }
                unsafe { (self.delete_font_family)(f) };
            }
        }
        // 兜底：任意系统字体
        let w: Vec<u16> = "Arial\0".encode_utf16().collect();
        let mut f: *mut c_void = std::ptr::null_mut();
        unsafe { (self.create_font_family)(w.as_ptr(), std::ptr::null_mut(), &mut f) };
        let mut font: *mut c_void = std::ptr::null_mut();
        unsafe { (self.create_font)(f, size, FONT_STYLE_REGULAR, UNIT_PIXEL, &mut font) };
        Font { raw: font, family: f, gp: self }
    }

    pub fn format(&self, align: i32, line_align: i32) -> StringFormat<'_> {
        let mut p: *mut c_void = std::ptr::null_mut();
        unsafe {
            (self.create_string_format)(0, 0, &mut p);
            (self.set_string_align)(p, align);
            (self.set_string_line_align)(p, line_align);
            (self.set_string_flags)(p, STRING_FORMAT_NO_WRAP | STRING_FORMAT_NO_CLIP);
        }
        StringFormat { raw: p, gp: self }
    }

    pub fn measure(&self, g: *mut c_void, text: &str, font: &Font, w: REAL, h: REAL) -> (REAL, REAL) {
        let s: Vec<u16> = text.encode_utf16().collect();
        let layout = RectF { X: 0.0, Y: 0.0, Width: w, Height: h };
        let mut box_ = RectF::default();
        let mut fitted: i32 = 0;
        let mut lines: i32 = 0;
        let fmt = self.format(ALIGN_NEAR, ALIGN_NEAR);
        unsafe {
            (self.measure_string)(
                g,
                s.as_ptr(),
                s.len() as i32,
                font.raw,
                &layout,
                fmt.raw,
                &mut box_,
                &mut fitted,
                &mut lines,
            );
        }
        (box_.Width, box_.Height)
    }

    pub fn draw_text(
        &self,
        g: *mut c_void,
        text: &str,
        rect: RectF,
        font: &Font,
        brush: &Brush,
        align: i32,
        line_align: i32,
    ) {
        let s: Vec<u16> = text.encode_utf16().collect();
        let fmt = self.format(align, line_align);
        unsafe {
            (self.draw_string)(g, s.as_ptr(), s.len() as i32, font.raw, &rect, fmt.raw, brush.raw);
        }
    }

    pub fn set_clip_rect(&self, g: *mut c_void, x: REAL, y: REAL, w: REAL, h: REAL) {
        if let Some(f) = self.set_clip_rect {
            unsafe { f(g, x, y, w, h, 0) }; // CombineModeReplace = 0
        }
    }

    pub fn reset_clip(&self, g: *mut c_void) {
        if let Some(f) = self.reset_clip {
            unsafe { f(g) };
        }
    }
}

impl Drop for Gp {
    fn drop(&mut self) {
        unsafe { (self.shutdown)(self.token) };
    }
}

pub struct Brush {
    pub raw: *mut c_void,
}
pub struct Pen {
    pub raw: *mut c_void,
}
pub struct Font<'a> {
    pub raw: *mut c_void,
    family: *mut c_void,
    gp: &'a Gp,
}
impl<'a> Drop for Font<'a> {
    fn drop(&mut self) {
        unsafe {
            (self.gp.delete_font)(self.raw);
            (self.gp.delete_font_family)(self.family);
        }
    }
}
pub struct StringFormat<'a> {
    pub raw: *mut c_void,
    gp: &'a Gp,
}
impl<'a> Drop for StringFormat<'a> {
    fn drop(&mut self) {
        unsafe { (self.gp.delete_string_format)(self.raw) };
    }
}
pub struct Path<'a> {
    pub raw: *mut c_void,
    gp: &'a Gp,
}
impl<'a> Path<'a> {
    pub fn start(&self) -> &Self {
        unsafe { (self.gp.start_path_figure)(self.raw) };
        self
    }
    pub fn close(&self) -> &Self {
        unsafe { (self.gp.close_path_figure)(self.raw) };
        self
    }
    pub fn arc(&self, x: REAL, y: REAL, w: REAL, h: REAL, start: REAL, sweep: REAL) -> &Self {
        unsafe { (self.gp.add_path_arc)(self.raw, x, y, w, h, start, sweep) };
        self
    }
    pub fn ellipse(&self, x: REAL, y: REAL, w: REAL, h: REAL) -> &Self {
        unsafe { (self.gp.add_path_ellipse)(self.raw, x, y, w, h) };
        self
    }
    pub fn rect(&self, x: REAL, y: REAL, w: REAL, h: REAL) -> &Self {
        unsafe { (self.gp.add_path_rectangle)(self.raw, x, y, w, h) };
        self
    }
    pub fn line(&self, x1: REAL, y1: REAL, x2: REAL, y2: REAL) -> &Self {
        unsafe { (self.gp.add_path_line)(self.raw, x1, y1, x2, y2) };
        self
    }
    /// 折线（自动闭合），pts 为绝对坐标序列
    pub fn poly(&self, pts: &[(REAL, REAL)]) -> &Self {
        self.start();
        for i in 0..pts.len() {
            let (x1, y1) = pts[i];
            let (x2, y2) = pts[(i + 1) % pts.len()];
            self.line(x1, y1, x2, y2);
        }
        self.close();
        self
    }
}
impl<'a> Drop for Path<'a> {
    fn drop(&mut self) {
        unsafe { (self.gp.delete_path)(self.raw) };
    }
}
impl Drop for Brush {
    fn drop(&mut self) {}
}
impl Drop for Pen {
    fn drop(&mut self) {}
}

/// ARGB 打包：0xAARRGGBB
pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> ARGB {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// 释放 GDI+ 对象（Brush/Pen 的 Drop 为空，由调用方显式释放，避免生命周期复杂度）
pub fn free_brush(gp: &Gp, b: Brush) {
    if !b.raw.is_null() {
        unsafe { (gp.delete_brush)(b.raw) };
    }
}
pub fn free_pen(gp: &Gp, p: Pen) {
    if !p.raw.is_null() {
        unsafe { (gp.delete_pen)(p.raw) };
    }
}
