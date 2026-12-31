//! Draws the dashboard with Direct2D. Layout is in logical units, scaled to the window.
//! Each frame is first listed as shapes and compared with the last one, so only the
//! parts that changed are drawn. That is most of what keeps Vitals light.
use crate::sensors::*;
use crate::theme::Theme;
use std::collections::HashMap;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_numerics::{Matrix3x2, Vector2};


const PAD: f32 = 16.0;
const GAP: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Align {
    Left,
    Right,
}
use Align::*;

#[derive(Clone, Copy, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    fn inset(self, d: f32) -> Self {
        Rect::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    fn area(self) -> f32 {
        self.w * self.h
    }
    fn union(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        let (r, b) = ((self.x + self.w).max(o.x + o.w), (self.y + self.h).max(o.y + o.h));
        Rect::new(x, y, r - x, b - y)
    }
    fn touches(self, o: Self) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (rgb >> shift & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

/// One thing on screen.
#[derive(Clone, PartialEq)]
enum Shape {
    Fill { r: Rect, radius: f32, col: u32, a: f32 },
    /// Unchanged text keeps the same cached layout, so comparing these is cheap.
    Text { layout: IDWriteTextLayout, at: (f32, f32), area: Rect, col: u32 },
    Chart { points: Vec<(f32, f32)>, area: Rect, col: u32 },
}
impl Shape {
    fn area(&self) -> Rect {
        match self {
            Shape::Fill { r, .. } => r.inset(-1.0),
            Shape::Text { area, .. } => area.inset(-2.0),
            // The tips of sharp peaks reach up to ten times half the line's width further.
            Shape::Chart { area, .. } => area.inset(-9.0),
        }
    }
}

/// What a frame looks like apart from its shapes. Any change here redraws everything.
#[derive(Clone, Copy, PartialEq)]
pub struct Canvas {
    pub size: (i32, i32),
    pub theme: Theme,
    pub glass: bool,
    pub dim: bool,
}

pub struct Ui {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    /// What is on screen now.
    last: Option<(Canvas, Vec<Shape>)>,
    formats: HashMap<(u32, bool, Align), IDWriteTextFormat>,
    /// The layout, the space its text takes up, and the frame that last used it.
    layouts: HashMap<LayoutKey, (IDWriteTextLayout, Rect, u32)>,
    frame: u32,
    /// Whether the last frame had room for the app list.
    pub shows_apps: bool,
}
/// Text, size, weight, alignment, width and height.
type LayoutKey = (String, u32, bool, Align, i32, i32);

impl Ui {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Ui {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target: None,
                last: None,
                formats: HashMap::new(),
                layouts: HashMap::new(),
                frame: 0,
                shows_apps: true,
            })
        }
    }

    /// Draws what changed since the last call, or everything if `all`.
    pub fn draw(&mut self, st: &Stats, dc: HDC, canvas: Canvas, all: bool) -> Result<()> {
        let (w, h) = canvas.size;
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        let landscape = w as f32 > h as f32 * 1.15;
        let (base_w, base_h) = if landscape { (1000.0, 560.0) } else { (560.0, 500.0) };
        let scale = (w as f32 / base_w).min(h as f32 / base_h);
        let page = Rect::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);

        self.frame = self.frame.wrapping_add(1);
        self.shows_apps = false;
        let mut p = Painter { ui: self, shapes: Vec::with_capacity(160), c: canvas.theme, glass: canvas.glass };
        if landscape {
            p.landscape(st, page);
        } else {
            p.portrait(st, page);
        }
        if canvas.dim {
            p.fill(page, 0.0, 0, 0.6);
        }
        let shapes = p.shapes;
        let frame = self.frame;
        self.layouts.retain(|_, (_, _, used)| *used == frame);

        let last = self.last.take();
        if last.as_ref().is_none_or(|(c, _)| c.glass != canvas.glass) {
            self.target = None;
        }
        let parts = match &last {
            Some((c, old)) if !all && *c == canvas && old.len() == shapes.len() => changes(old, &shapes),
            _ => vec![page],
        };
        for part in parts {
            // Whole pixels, so a part lines up exactly with what is around it.
            let left = ((part.x * scale).floor() as i32).max(0);
            let top = ((part.y * scale).floor() as i32).max(0);
            let right = (((part.x + part.w) * scale).ceil() as i32).min(w);
            let bottom = (((part.y + part.h) * scale).ceil() as i32).min(h);
            if right > left && bottom > top {
                let px = RECT { left, top, right, bottom };
                if let Err(e) = unsafe { self.draw_part(&shapes, dc, px, scale, &canvas) } {
                    self.target = None;
                    return Err(e);
                }
            }
        }
        self.last = Some((canvas, shapes));
        Ok(())
    }

    unsafe fn draw_part(&mut self, shapes: &[Shape], dc: HDC, px: RECT, scale: f32, canvas: &Canvas) -> Result<()> {
        let (w, h) = (px.right - px.left, px.bottom - px.top);
        if !canvas.glass {
            return self.render(shapes, dc, px, (px.left, px.top), scale, canvas);
        }
        // Windows only sees transparency that is copied in from a bitmap with an alpha channel.
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let mem = CreateCompatibleDC(Some(dc));
        let old = SelectObject(mem, bmp.into());
        let whole = RECT { left: 0, top: 0, right: w, bottom: h };
        let r = self.render(shapes, mem, whole, (px.left, px.top), scale, canvas);
        let _ = BitBlt(dc, px.left, px.top, w, h, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteDC(mem);
        let _ = DeleteObject(bmp.into());
        r
    }

    /// Fills `to` on `dc` with the part of the page that starts at pixel `(left, top)`.
    unsafe fn render(
        &mut self,
        shapes: &[Shape],
        dc: HDC,
        to: RECT,
        (left, top): (i32, i32),
        scale: f32,
        canvas: &Canvas,
    ) -> Result<()> {
        let (c, glass) = (&canvas.theme, canvas.glass);
        if self.target.is_none() {
            // Drawn on the CPU straight to the window: one small frame per second is
            // cheaper than keeping a 3D device loaded, and it doesn't disturb GPU readings.
            let t = self.factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: if glass { D2D1_ALPHA_MODE_PREMULTIPLIED } else { D2D1_ALPHA_MODE_IGNORE },
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let b = t.CreateSolidColorBrush(&color(c.ink, 1.0), None)?;
            self.target = Some((t, b));
        }
        let (rt, brush) = self.target.clone().unwrap();
        rt.BindDC(dc, &to)?;
        // Dark text on light glass needs more behind it to stay readable.
        let page_alpha = if !glass { 1.0 } else if c.light { 0.75 } else { 0.55 };
        rt.BeginDraw();
        let (dx, dy) = (-left as f32, -top as f32);
        rt.SetTransform(&Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: scale, m31: dx, m32: dy });
        rt.Clear(Some(&color(c.page, page_alpha)));
        let (w, h) = ((to.right - to.left) as f32, (to.bottom - to.top) as f32);
        let part = Rect::new(-dx / scale, -dy / scale, w / scale, h / scale);
        for s in shapes.iter().filter(|s| s.area().touches(part)) {
            match s {
                Shape::Fill { r, radius, col, a } => {
                    brush.SetColor(&color(*col, *a));
                    if *radius > 0.0 {
                        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: *radius, radiusY: *radius };
                        rt.FillRoundedRectangle(&rr, &brush);
                    } else {
                        rt.FillRectangle(&r.d2d(), &brush);
                    }
                }
                Shape::Text { layout, at, col, .. } => {
                    brush.SetColor(&color(*col, 1.0));
                    let at = Vector2 { x: at.0, y: at.1 };
                    rt.DrawTextLayout(at, layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
                Shape::Chart { points, area, col } => {
                    let area_under = self.path(points, Some(area.y + area.h))?;
                    brush.SetColor(&color(*col, 0.14));
                    rt.FillGeometry(&area_under, &brush, None);
                    brush.SetColor(&color(*col, 1.0));
                    rt.DrawGeometry(&self.path(points, None)?, &brush, 1.75, None);
                }
            }
        }
        rt.EndDraw(None, None)
    }

    unsafe fn path(&self, points: &[(f32, f32)], floor: Option<f32>) -> Result<ID2D1PathGeometry> {
        let at = |&(x, y): &(f32, f32)| Vector2 { x, y };
        let g = self.factory.CreatePathGeometry()?;
        let s = g.Open()?;
        s.BeginFigure(at(&points[0]), if floor.is_some() { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
        for p in &points[1..] {
            s.AddLine(at(p));
        }
        if let Some(y) = floor {
            s.AddLine(Vector2 { x: points[points.len() - 1].0, y });
            s.AddLine(Vector2 { x: points[0].0, y });
        }
        s.EndFigure(if floor.is_some() { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        s.Close()?;
        Ok(g)
    }
}

/// The areas to redraw. Neighbours are joined, since each area has a small cost of its own.
fn changes(old: &[Shape], new: &[Shape]) -> Vec<Rect> {
    const JOIN: f32 = 3000.0;
    let mut parts: Vec<Rect> = Vec::new();
    for (a, b) in old.iter().zip(new).filter(|(a, b)| a != b) {
        let mut r = a.area().union(b.area());
        while let Some(i) = parts.iter().position(|p| p.touches(r) || p.union(r).area() < p.area() + r.area() + JOIN) {
            r = r.union(parts.swap_remove(i));
        }
        parts.push(r);
    }
    parts
}

struct Painter<'a> {
    ui: &'a mut Ui,
    shapes: Vec<Shape>,
    c: Theme,
    glass: bool,
}

impl Painter<'_> {
    // ------------------------------------------------------------ layouts

    fn portrait(&mut self, st: &Stats, page: Rect) {
        let c = page.inset(PAD);
        self.header(st, Rect::new(c.x, c.y, c.w, 40.0));
        let mut top = c.y + 40.0 + GAP;
        let mut bottom = c.y + c.h;

        // CPU and GPU always show. The rest joins from most to least important while it fits.
        const MAIN: f32 = 200.0;
        let mut spare = bottom - top - 2.0 * MAIN - GAP;
        let io_h = 92.0 + 22.0 * st.drives.len().min(4) as f32;
        let mut take = |h: f32| {
            let fits = spare >= h + GAP;
            if fits {
                spare -= h + GAP;
            }
            fits
        };
        let ram = take(82.0);
        let io = take(io_h);
        let procs = take(152.0);
        if procs {
            // Offer a third of what is left to more rows, the rest to the charts.
            let rows = 5 + (((spare - 120.0).max(0.0) / 3.0 / 22.0) as usize).min(5);
            let h = 42.0 + rows as f32 * 22.0;
            bottom -= h;
            self.processes(st, Rect::new(c.x, bottom, c.w, h));
            bottom -= GAP;
        }
        if io {
            bottom -= io_h;
            let half = (c.w - GAP) / 2.0;
            self.network(st, Rect::new(c.x, bottom, half, io_h));
            self.storage(st, Rect::new(c.x + half + GAP, bottom, half, io_h));
            bottom -= GAP;
        }
        if ram {
            bottom -= 82.0;
            self.memory(st, Rect::new(c.x, bottom, c.w, 82.0));
            bottom -= GAP;
        }
        let h = (bottom - top - GAP) / 2.0;
        self.cpu(st, Rect::new(c.x, top, c.w, h));
        top += h + GAP;
        self.gpu(st, Rect::new(c.x, top, c.w, h));
    }

    fn landscape(&mut self, st: &Stats, page: Rect) {
        let c = page.inset(PAD);
        self.header(st, Rect::new(c.x, c.y, c.w, 40.0));
        let top = c.y + 40.0 + GAP;
        let h = c.y + c.h - top;
        let col = (c.w - 2.0 * GAP) / 3.0;
        self.cpu(st, Rect::new(c.x, top, col, h));
        self.gpu(st, Rect::new(c.x + col + GAP, top, col, h));

        let x = c.x + 2.0 * (col + GAP);
        self.memory(st, Rect::new(x, top, col, 82.0));
        let mut y = top + 82.0 + GAP;
        self.network(st, Rect::new(x, y, col, 112.0));
        y += 112.0 + GAP;
        let sh = 82.0 + 22.0 * st.drives.len().min(4) as f32;
        self.storage(st, Rect::new(x, y, col, sh));
        y += sh + GAP;
        let left = top + h - y;
        if left >= 60.0 {
            self.processes(st, Rect::new(x, y, col, left));
        }
    }

    // ------------------------------------------------------------ cards

    fn header(&mut self, st: &Stats, r: Rect) {
        let t = unsafe { GetLocalTime() };
        self.text(&clock(t.wHour, t.wMinute), r, 28.0, true, self.c.ink, Left);
        let (d, h, m) = (st.uptime_secs / 86400, st.uptime_secs / 3600 % 24, st.uptime_secs / 60 % 60);
        let up = if d > 0 { format!("Up {d}d {h}h") } else { format!("Up {h}h {m}m") };
        let today = date(t.wDayOfWeek, t.wMonth, t.wDay);
        self.text(&today, Rect::new(r.x, r.y + 1.0, r.w, 18.0), 13.0, true, self.c.ink, Right);
        self.text(&up, Rect::new(r.x, r.y + 20.0, r.w, 18.0), 12.0, false, self.c.dim, Right);
    }

    fn cpu(&mut self, st: &Stats, r: Rect) {
        let c = &st.cpu;
        let hint = if c.temp_supported { "Run as admin" } else { "Not available" };
        let body = self.main_card(r, "CPU", &c.name, Some(c.usage), (c.temp, c.peak), (80.0, 90.0), hint);
        // One thin bar per thread.
        let bars = Rect::new(body.x, body.y + body.h - 52.0, body.w, 24.0);
        if !c.cores.is_empty() {
            let n = c.cores.len() as f32;
            let gap = if n > 32.0 { 1.0 } else { 3.0 };
            let bw = (bars.w - gap * (n - 1.0)) / n;
            for (i, v) in c.cores.iter().enumerate() {
                let x = bars.x + i as f32 * (bw + gap);
                self.fill(Rect::new(x, bars.y, bw, bars.h), 2.0, self.c.main, 0.16);
                let h = (bars.h * v / 100.0).max(1.0);
                self.fill(Rect::new(x, bars.y + bars.h - h, bw, h), 2.0, self.c.main, 1.0);
            }
        }
        self.pairs(
            Rect::new(body.x, body.y + body.h - 18.0, body.w, 18.0),
            &[
                ("Clock", c.ghz.map(|v| format!("{v:.2} GHz"))),
                ("Power", c.watts.map(|v| format!("{v:.0} W"))),
                ("Threads", Some(c.cores.len().to_string())),
            ],
        );
        self.chart(Rect::new(body.x, body.y, body.w, body.h - 62.0), &c.history, 100.0, "100%", self.c.main);
    }

    fn gpu(&mut self, st: &Stats, r: Rect) {
        let Some(g) = &st.gpu else {
            self.main_card(r, "GPU", "No graphics card found", None, (None, None), (0.0, 0.0), "");
            return;
        };
        let name = g.name.trim_start_matches("NVIDIA ").trim_start_matches("AMD ");
        let body = self.main_card(r, "GPU", name, g.usage, (g.temp, g.peak), (78.0, 85.0), "Not available");
        let y = body.y + body.h - 52.0;
        let line = Rect::new(body.x, y, body.w, 16.0);
        self.text(if g.mem_shared { "Shared memory" } else { "Video memory" }, line, 12.0, false, self.c.dim, Left);
        self.text(&format!("{} / {} GB", gb(g.mem_used), gb(g.mem_total)), line, 12.0, true, self.c.ink, Right);
        self.meter(Rect::new(body.x, y + 19.0, body.w, 5.0), ratio(g.mem_used, g.mem_total), self.c.gpu);
        self.pairs(
            Rect::new(body.x, body.y + body.h - 18.0, body.w, 18.0),
            &[
                ("Clock", g.mhz.map(|v| format!("{:.2} GHz", v as f32 / 1000.0))),
                ("Power", g.watts.map(|v| format!("{v:.0} W")).or(g.power_percent.map(|v| format!("{v:.0}%")))),
                (
                    "Fan",
                    g.fan.map(|v| if v == 0 { "Off".into() } else { format!("{v}%") })
                        .or(g.fan_rpm.map(|v| format!("{v} rpm"))),
                ),
            ],
        );
        self.chart(Rect::new(body.x, body.y, body.w, body.h - 62.0), &g.history, 100.0, "100%", self.c.gpu);
    }

    /// Title, usage and temperature. Returns the space left below them.
    #[allow(clippy::too_many_arguments)]
    fn main_card(
        &mut self,
        r: Rect,
        title: &str,
        name: &str,
        usage: Option<f32>,
        (temp, peak): (Option<f32>, Option<f32>),
        (warm, hot): (f32, f32),
        no_temp: &str,
    ) -> Rect {
        let c = self.card(r, title, name);
        let half = c.w / 2.0;
        let big = |x| Rect::new(x, c.y - 4.0, half, 52.0);
        let usage = usage.map_or("–".into(), |v| format!("{v:.0}%"));
        self.text(&usage, big(c.x), 42.0, true, self.c.ink, Left);

        let state = match temp {
            Some(t) if t >= hot => Some(("Hot", self.c.hot)),
            Some(t) if t >= warm => Some(("Warm", self.c.warn)),
            _ => None,
        };
        let t = temp.map_or("–".into(), |v| format!("{v:.0}°C"));
        self.text(&t, big(c.x + half), 42.0, true, self.c.ink, Right);
        let label = Rect::new(c.x, c.y + 46.0, c.w, 16.0);
        self.text("Usage", label, 12.0, false, self.c.dim, Left);
        match (temp, state) {
            (None, _) if !no_temp.is_empty() => self.text(no_temp, label, 12.0, false, self.c.dim, Right),
            (_, Some((word, col))) => {
                self.text(word, label, 12.0, true, self.c.ink, Right);
                let x = c.x + c.w - 44.0;
                self.fill(Rect::new(x, label.y + 5.0, 8.0, 8.0), 4.0, col, 1.0);
            }
            _ => {
                let max = peak.map_or(String::new(), |v| format!(" · max {v:.0}°"));
                self.text(&format!("Temperature{max}"), label, 12.0, false, self.c.dim, Right);
            }
        }
        Rect::new(c.x, c.y + 70.0, c.w, c.h - 70.0)
    }

    fn memory(&mut self, st: &Stats, r: Rect) {
        let used = format!("{} / {} GB", gb(st.ram_used), gb(st.ram_total));
        let c = self.card(r, "Memory", &used);
        let v = ratio(st.ram_used, st.ram_total);
        self.text(&format!("{:.0}%", v * 100.0), Rect::new(c.x, c.y - 2.0, 80.0, 30.0), 22.0, true, self.c.ink, Left);
        self.meter(Rect::new(c.x + 72.0, c.y + 11.0, c.w - 72.0, 8.0), v, memory_color(v, &self.c));
    }

    fn network(&mut self, st: &Stats, r: Rect) {
        let name = if st.net_name.is_empty() { "Offline" } else { &st.net_name };
        let c = self.card(r, "Network", name);
        self.two_rates(c, ("Download", bits(st.net_down)), ("Upload", bits(st.net_up)));
        let chart = Rect::new(c.x, c.y + 44.0, c.w, c.h - 44.0);
        if chart.h >= 18.0 {
            let peak = st.net_history.0.iter().fold(0f32, |a, &b| a.max(b));
            // At least 1 Mbps full scale, so idle chatter doesn't look like traffic.
            self.chart(chart, &st.net_history, peak.max(125_000.0) * 1.1, "", self.c.main);
        }
    }

    fn storage(&mut self, st: &Stats, r: Rect) {
        let c = self.card(r, "Storage", "");
        self.two_rates(c, ("Read", bytes(st.disk_read)), ("Write", bytes(st.disk_write)));
        for (i, d) in st.drives.iter().take(4).enumerate() {
            let row = Rect::new(c.x, c.y + c.h - 22.0 * (st.drives.len().min(4) - i) as f32 + 6.0, c.w, 16.0);
            self.text(&format!("{}:", d.letter), row, 12.0, true, self.c.ink, Left);
            self.text(&format!("{} free", size(d.free)), row, 12.0, false, self.c.dim, Right);
            let m = Rect::new(c.x + 24.0, row.y + 6.0, c.w - 24.0 - 86.0, 5.0);
            self.meter(m, ratio(d.total - d.free, d.total), drive_color(d.free, d.total, &self.c));
        }
    }

    fn two_rates(&mut self, c: Rect, a: (&str, String), b: (&str, String)) {
        for (i, (label, value)) in [a, b].into_iter().enumerate() {
            let x = c.x + i as f32 * c.w / 2.0;
            self.text(&value, Rect::new(x, c.y - 2.0, c.w / 2.0, 22.0), 16.0, true, self.c.ink, Left);
            self.text(label, Rect::new(x, c.y + 20.0, c.w / 2.0, 16.0), 12.0, false, self.c.dim, Left);
        }
    }

    fn processes(&mut self, st: &Stats, r: Rect) {
        self.ui.shows_apps = true;
        let c = self.card(r, "Top apps", "");
        let head = Rect::new(c.x, r.y + 11.0, c.w, 16.0);
        self.text("Memory", head, 12.0, false, self.c.dim, Right);
        self.text("CPU", Rect { w: c.w - 80.0, ..head }, 12.0, false, self.c.dim, Right);
        let rows = ((c.h + 6.5) / 22.0) as usize;
        for (i, p) in st.processes.iter().take(rows).enumerate() {
            let row = Rect::new(c.x, c.y - 2.0 + i as f32 * 22.0, c.w, 18.0);
            self.text(&p.name, Rect { w: c.w - 130.0, ..row }, 13.0, false, self.c.ink, Left);
            self.text(&format!("{:.1}%", p.cpu), Rect { w: c.w - 80.0, ..row }, 13.0, false, self.c.ink, Right);
            self.text(&size(p.mem), row, 13.0, false, self.c.ink, Right);
        }
    }

    // ------------------------------------------------------------ parts

    /// Card with a title line. Returns the space below it.
    fn card(&mut self, r: Rect, title: &str, detail: &str) -> Rect {
        self.fill(r, 12.0, self.c.card, if self.glass { 0.84 } else { 1.0 });
        let line = Rect::new(r.x + 14.0, r.y + 10.0, r.w - 28.0, 18.0);
        self.text(title, line, 13.0, true, self.c.ink, Left);
        let tw = 74.0;
        self.text(detail, Rect::new(line.x + tw, line.y, line.w - tw, 18.0), 12.0, false, self.c.dim, Right);
        Rect::new(line.x, r.y + 36.0, line.w, r.h - 48.0)
    }

    fn pairs(&mut self, r: Rect, items: &[(&str, Option<String>)]) {
        let w = r.w / items.len() as f32;
        for (i, (label, value)) in items.iter().enumerate() {
            let cell = Rect::new(r.x + i as f32 * w, r.y, w, r.h);
            self.text(label, cell, 12.0, false, self.c.dim, Left);
            let off = 7.0 + 5.9 * label.len() as f32;
            let v = value.as_deref().unwrap_or("–");
            self.text(v, Rect::new(cell.x + off, cell.y, w - off, cell.h), 12.0, true, self.c.ink, Left);
        }
    }

    fn meter(&mut self, r: Rect, v: f32, col: u32) {
        self.fill(r, r.h / 2.0, col, 0.2);
        if v > 0.0 {
            self.fill(Rect { w: (r.w * v.min(1.0)).max(r.h), ..r }, r.h / 2.0, col, 1.0);
        }
    }

    /// The last minute, newest on the right.
    fn chart(&mut self, mut r: Rect, data: &History, max: f32, top: &str, col: u32) {
        if r.h < 16.0 {
            return;
        }
        if r.h >= 56.0 && !top.is_empty() {
            // Above the plot, so the line never runs through the labels.
            let line = Rect::new(r.x, r.y - 2.0, r.w, 14.0);
            self.text(top, line, 10.0, false, self.c.dim, Left);
            self.text("Last 60 s", line, 10.0, false, self.c.dim, Right);
            r.y += 15.0;
            r.h -= 15.0;
        }
        for f in [0.0, 0.5, 1.0] {
            self.fill(Rect::new(r.x, r.y + r.h * f - 0.5, r.w, 1.0), 0.0, self.c.grid, 1.0);
        }
        let n = data.0.len();
        if n < 2 {
            return;
        }
        let step = r.w / (HISTORY - 1) as f32;
        let points = data.0.iter().enumerate().map(|(i, v)| {
            let x = r.x + r.w - (n - 1 - i) as f32 * step;
            (x, r.y + r.h * (1.0 - (v / max).clamp(0.0, 1.0)))
        });
        let points: Vec<_> = points.collect();
        // From the highest point down: the empty space above it doesn't need redrawing.
        let y = points.iter().fold(r.y + r.h, |y, p| p.1.min(y));
        let area = Rect { y, h: r.y + r.h - y, ..r };
        self.shapes.push(Shape::Chart { points, area, col });
    }

    fn fill(&mut self, r: Rect, radius: f32, col: u32, a: f32) {
        self.shapes.push(Shape::Fill { r, radius, col, a });
    }

    fn text(&mut self, s: &str, r: Rect, px: f32, bold: bool, col: u32, align: Align) {
        let Ok(f) = self.format(px, bold, align) else { return };
        let key = (s.to_string(), (px * 10.0) as u32, bold, align, (r.w * 8.0) as i32, (r.h * 8.0) as i32);
        let (frame, ui) = (self.ui.frame, &mut *self.ui);
        let (layout, ink) = match ui.layouts.get_mut(&key) {
            Some((l, ink, used)) => {
                *used = frame;
                (l.clone(), *ink)
            }
            None => {
                let wide: Vec<u16> = s.encode_utf16().collect();
                let mut m = DWRITE_TEXT_METRICS::default();
                let made = unsafe {
                    ui.dwrite.CreateTextLayout(&wide, &f, r.w.max(0.0), r.h.max(0.0)).and_then(|l| l.GetMetrics(&mut m).map(|_| l))
                };
                let Ok(l) = made else { return };
                let ink = Rect::new(m.left, m.top, m.width, m.height);
                ui.layouts.insert(key, (l.clone(), ink, frame));
                (l, ink)
            }
        };
        let area = Rect { x: r.x + ink.x, y: r.y + ink.y, ..ink };
        self.shapes.push(Shape::Text { layout, at: (r.x, r.y), area, col });
    }

    fn format(&mut self, px: f32, bold: bool, align: Align) -> Result<IDWriteTextFormat> {
        let key = ((px * 10.0) as u32, bold, align);
        if let Some(f) = self.ui.formats.get(&key) {
            return Ok(f.clone());
        }
        unsafe {
            let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
            let f = self.ui.dwrite.CreateTextFormat(
                w!("Segoe UI Variable"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!("en-us"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f.SetTextAlignment(match align {
                Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let dots = self.ui.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            f.SetTrimming(&trim, &dots)?;
            self.ui.formats.insert(key, f.clone());
            Ok(f)
        }
    }
}

// ---------------------------------------------------------------- formatting

/// 12-hour time.
fn clock(hour: u16, minute: u16) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}
fn date(weekday: u16, month: u16, day: u16) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{}, {} {day}", DAYS[weekday as usize % 7], MONTHS[(month as usize + 11) % 12])
}
fn memory_color(used: f32, c: &Theme) -> u32 {
    if used >= 0.95 { c.hot } else if used >= 0.85 { c.warn } else { c.main }
}
/// Nearly full means both a small share and little space: 5% of a huge drive is still plenty.
fn drive_color(free: u64, total: u64, c: &Theme) -> u32 {
    let (share, gb) = (ratio(free, total), free >> 30);
    if share < 0.05 && gb < 20 {
        c.hot
    } else if share < 0.1 && gb < 50 {
        c.warn
    } else {
        c.main
    }
}
fn ratio(a: u64, b: u64) -> f32 {
    if b == 0 { 0.0 } else { a as f32 / b as f32 }
}
fn gb(b: u64) -> String {
    format!("{:.1}", b as f64 / (1u64 << 30) as f64)
}
fn size(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    if g >= 1000.0 {
        format!("{:.1} TB", g / 1024.0)
    } else if g >= 10.0 {
        format!("{g:.0} GB")
    } else if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", g * 1024.0)
    }
}
/// Network speed, in bits like Task Manager and internet plans.
fn bits(bytes_per_sec: f64) -> String {
    let m = bytes_per_sec * 8.0 / 1e6;
    if m >= 10.0 {
        format!("{m:.0} Mbps")
    } else if m >= 1.0 {
        format!("{m:.1} Mbps")
    } else {
        format!("{:.0} Kbps", m * 1000.0)
    }
}
fn bytes(b: f64) -> String {
    let m = b / 1048576.0;
    if m >= 10.0 {
        format!("{m:.0} MB/s")
    } else if m >= 1.0 {
        format!("{m:.1} MB/s")
    } else {
        format!("{:.0} KB/s", b / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    #[test]
    fn clock_is_12_hour() {
        let t = [(0, 5), (9, 30), (11, 59), (12, 0), (13, 7), (23, 59)].map(|(h, m)| clock(h, m));
        assert_eq!(t, ["12:05 AM", "9:30 AM", "11:59 AM", "12:00 PM", "1:07 PM", "11:59 PM"]);
    }

    /// An off-screen picture, `w` by `h`.
    unsafe fn picture(w: i32, h: i32) -> (HDC, *mut [u8; 4]) {
        let mut info = BITMAPINFO::default();
        let size = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader =
            BITMAPINFOHEADER { biSize: size, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        SelectObject(dc, bmp.into());
        (dc, bits.cast())
    }

    fn sample(i: u32) -> Stats {
        let mut st = Stats { ram_used: 8 << 30, ram_total: 16 << 30, uptime_secs: 5000, ..Default::default() };
        let v = |k: u32| ((i * 37 + k * 23) % 100) as f32;
        st.cpu = Cpu { name: "Test CPU".into(), usage: v(0), temp: Some(40.0 + v(1) / 2.0), ..Default::default() };
        st.cpu.cores = (0..16).map(v).collect();
        let mut g = Gpu { name: "Test GPU".into(), usage: Some(v(2)), temp: Some(50.0), ..Default::default() };
        for k in 0..60 {
            st.cpu.history.push(v(k + i));
            g.history.push(v(k * 3 + i));
            st.net_history.push(v(k + i) * 1e4);
        }
        st.gpu = Some(g);
        st.net_down = v(3) as f64 * 1e4;
        st.drives = vec![Drive { letter: 'C', free: 1 << 38, total: 1 << 39 }];
        st.processes = (0..5).map(|k| Process { name: format!("app {}", (k + i) % 5), cpu: v(k), mem: 1 << 28 }).collect();
        st
    }

    #[test]
    fn partial_frames_match_full_ones() {
        for (size, glass, dim) in [((1080, 1920), false, false), ((1600, 900), false, true), ((1111, 777), true, false)] {
            let canvas = Canvas { size, theme: DARK, glass, dim };
            let count = (size.0 * size.1) as usize;
            unsafe {
                let ((a, pa), (b, pb)) = (picture(size.0, size.1), picture(size.0, size.1));
                let (mut parts, mut full) = (Ui::new().unwrap(), Ui::new().unwrap());
                for i in 0..8 {
                    let st = sample(i);
                    parts.draw(&st, a, canvas, false).unwrap();
                    full.draw(&st, b, canvas, true).unwrap();
                    let _ = GdiFlush();
                    let (pa, pb) = (std::slice::from_raw_parts(pa, count), std::slice::from_raw_parts(pb, count));
                    let off = |(x, y): (&[u8; 4], &[u8; 4])| (0..3).map(|c| x[c].abs_diff(y[c])).max().unwrap();
                    let worst = pa.iter().zip(pb).map(off).max().unwrap();
                    let many = pa.iter().zip(pb).filter(|p| off(*p) > 0).count();
                    assert!(pa.iter().any(|p| p[0] > 60), "nothing was drawn");
                    // Smoothed edges may round differently. Anything left behind would be far more visible.
                    assert!(worst <= 8, "{size:?} glass {glass} frame {i}: {many} pixels differ, by up to {worst}");
                }
            }
        }
    }

    #[test]
    fn only_changes_are_redrawn() {
        let fill = |x: f32, a: f32| Shape::Fill { r: Rect::new(x, 0.0, 10.0, 10.0), radius: 0.0, col: 0, a };
        let old = [fill(0.0, 1.0), fill(20.0, 1.0), fill(900.0, 1.0)];
        assert!(changes(&old, &old).is_empty());
        let one = changes(&old, &[fill(0.0, 1.0), fill(20.0, 0.5), fill(900.0, 1.0)]);
        assert!(one == [Rect::new(19.0, -1.0, 12.0, 12.0)]);
        // Neighbours join, distant ones don't, and a moved shape clears where it was.
        let all = changes(&old, &[fill(0.0, 0.5), fill(20.0, 0.5), fill(905.0, 1.0)]);
        assert!(all == [Rect::new(-1.0, -1.0, 32.0, 12.0), Rect::new(899.0, -1.0, 17.0, 12.0)]);
    }

    #[test]
    fn date_names() {
        assert_eq!(date(4, 12, 31), "Thu, Dec 31");
        assert_eq!(date(0, 1, 3), "Sun, Jan 3");
    }

    #[test]
    fn bars_warn_when_nearly_full() {
        let g = 1u64 << 30;
        let c = &DARK;
        assert_eq!(drive_color(300 * g, 500 * g, c), c.main);
        assert_eq!(drive_color(40 * g, 500 * g, c), c.warn);
        assert_eq!(drive_color(10 * g, 500 * g, c), c.hot);
        assert_eq!(drive_color(150 * g, 4000 * g, c), c.main);
        assert_eq!([0.6, 0.9, 0.97].map(|v| memory_color(v, c)), [c.main, c.warn, c.hot]);
    }
}
