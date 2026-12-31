//! Draws the dashboard with Direct2D. Layout is in logical units, scaled to the window.
use crate::sensors::*;
use std::collections::HashMap;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_numerics::{Matrix3x2, Vector2};

const PAGE: u32 = 0x0b0b0b;
const CARD: u32 = 0x191919;
const INK: u32 = 0xefefef;
const DIM: u32 = 0x9c9c9c;
const GRID: u32 = 0x303030;
const BLUE: u32 = 0x338ced;
const AQUA: u32 = 0x00a888;
const WARN: u32 = 0xfbb315;
const HOT: u32 = 0xdc3c3d;

const PAD: f32 = 16.0;
const GAP: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Align {
    Left,
    Right,
}
use Align::*;

#[derive(Clone, Copy)]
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
    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (rgb >> shift & 0xff) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

pub struct Ui {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    formats: HashMap<(u32, bool, Align), IDWriteTextFormat>,
}

impl Ui {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Ui {
                factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target: None,
                formats: HashMap::new(),
            })
        }
    }

    pub fn draw(&mut self, st: &Stats, dc: HDC, w: i32, h: i32, dim: bool) -> Result<()> {
        if w <= 0 || h <= 0 {
            return Ok(());
        }
        unsafe {
            if self.target.is_none() {
                // Drawn on the CPU straight to the window: one small frame per second is
                // cheaper than keeping a 3D device loaded, and it doesn't disturb GPU readings.
                let t = self.factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                })?;
                t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let b = t.CreateSolidColorBrush(&color(INK, 1.0), None)?;
                self.target = Some((t, b));
            }
            let (rt, brush) = self.target.clone().unwrap();
            rt.BindDC(dc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            let landscape = w as f32 > h as f32 * 1.15;
            let (base_w, base_h) = if landscape { (1000.0, 560.0) } else { (560.0, 500.0) };
            let scale = (w as f32 / base_w).min(h as f32 / base_h);
            let page = Rect::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);

            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: scale, m31: 0.0, m32: 0.0 });
            rt.Clear(Some(&color(PAGE, 1.0)));
            let mut p = Painter { ui: self, rt: &rt, brush: &brush };
            if landscape {
                p.landscape(st, page);
            } else {
                p.portrait(st, page);
            }
            if dim {
                p.fill(page, 0.0, 0, 0.6);
            }
            if rt.EndDraw(None, None).is_err() {
                self.target = None;
            }
        }
        Ok(())
    }
}

struct Painter<'a> {
    ui: &'a mut Ui,
    rt: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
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
        self.text(&clock(t.wHour, t.wMinute), r, 28.0, true, INK, Left);
        let (d, h, m) = (st.uptime_secs / 86400, st.uptime_secs / 3600 % 24, st.uptime_secs / 60 % 60);
        let up = if d > 0 { format!("Up {d}d {h}h") } else { format!("Up {h}h {m}m") };
        let today = date(t.wDayOfWeek, t.wMonth, t.wDay);
        self.text(&today, Rect::new(r.x, r.y + 1.0, r.w, 18.0), 13.0, true, INK, Right);
        self.text(&up, Rect::new(r.x, r.y + 20.0, r.w, 18.0), 12.0, false, DIM, Right);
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
                self.fill(Rect::new(x, bars.y, bw, bars.h), 2.0, BLUE, 0.16);
                let h = (bars.h * v / 100.0).max(1.0);
                self.fill(Rect::new(x, bars.y + bars.h - h, bw, h), 2.0, BLUE, 1.0);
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
        self.chart(Rect::new(body.x, body.y, body.w, body.h - 62.0), &c.history, 100.0, "100%", BLUE);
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
        self.text(if g.mem_shared { "Shared memory" } else { "Video memory" }, line, 12.0, false, DIM, Left);
        self.text(&format!("{} / {} GB", gb(g.mem_used), gb(g.mem_total)), line, 12.0, true, INK, Right);
        self.meter(Rect::new(body.x, y + 19.0, body.w, 5.0), ratio(g.mem_used, g.mem_total), AQUA);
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
        self.chart(Rect::new(body.x, body.y, body.w, body.h - 62.0), &g.history, 100.0, "100%", AQUA);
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
        self.text(&usage, big(c.x), 42.0, true, INK, Left);

        let state = match temp {
            Some(t) if t >= hot => Some(("Hot", HOT)),
            Some(t) if t >= warm => Some(("Warm", WARN)),
            _ => None,
        };
        let t = temp.map_or("–".into(), |v| format!("{v:.0}°C"));
        self.text(&t, big(c.x + half), 42.0, true, INK, Right);
        let label = Rect::new(c.x, c.y + 46.0, c.w, 16.0);
        self.text("Usage", label, 12.0, false, DIM, Left);
        match (temp, state) {
            (None, _) if !no_temp.is_empty() => self.text(no_temp, label, 12.0, false, DIM, Right),
            (_, Some((word, col))) => {
                self.text(word, label, 12.0, true, INK, Right);
                let x = c.x + c.w - 44.0;
                self.fill(Rect::new(x, label.y + 5.0, 8.0, 8.0), 4.0, col, 1.0);
            }
            _ => {
                let max = peak.map_or(String::new(), |v| format!(" · max {v:.0}°"));
                self.text(&format!("Temperature{max}"), label, 12.0, false, DIM, Right);
            }
        }
        Rect::new(c.x, c.y + 70.0, c.w, c.h - 70.0)
    }

    fn memory(&mut self, st: &Stats, r: Rect) {
        let used = format!("{} / {} GB", gb(st.ram_used), gb(st.ram_total));
        let c = self.card(r, "Memory", &used);
        let v = ratio(st.ram_used, st.ram_total);
        self.text(&format!("{:.0}%", v * 100.0), Rect::new(c.x, c.y - 2.0, 80.0, 30.0), 22.0, true, INK, Left);
        self.meter(Rect::new(c.x + 72.0, c.y + 11.0, c.w - 72.0, 8.0), v, memory_color(v));
    }

    fn network(&mut self, st: &Stats, r: Rect) {
        let name = if st.net_name.is_empty() { "Offline" } else { &st.net_name };
        let c = self.card(r, "Network", name);
        self.two_rates(c, ("Download", bits(st.net_down)), ("Upload", bits(st.net_up)));
        let chart = Rect::new(c.x, c.y + 44.0, c.w, c.h - 44.0);
        if chart.h >= 18.0 {
            let peak = st.net_history.0.iter().fold(0f32, |a, &b| a.max(b));
            // At least 1 Mbps full scale, so idle chatter doesn't look like traffic.
            self.chart(chart, &st.net_history, peak.max(125_000.0) * 1.1, "", BLUE);
        }
    }

    fn storage(&mut self, st: &Stats, r: Rect) {
        let c = self.card(r, "Storage", "");
        self.two_rates(c, ("Read", bytes(st.disk_read)), ("Write", bytes(st.disk_write)));
        for (i, d) in st.drives.iter().take(4).enumerate() {
            let row = Rect::new(c.x, c.y + c.h - 22.0 * (st.drives.len().min(4) - i) as f32 + 6.0, c.w, 16.0);
            self.text(&format!("{}:", d.letter), row, 12.0, true, INK, Left);
            self.text(&format!("{} free", size(d.free)), row, 12.0, false, DIM, Right);
            let m = Rect::new(c.x + 24.0, row.y + 6.0, c.w - 24.0 - 86.0, 5.0);
            self.meter(m, ratio(d.total - d.free, d.total), drive_color(d.free, d.total));
        }
    }

    fn two_rates(&mut self, c: Rect, a: (&str, String), b: (&str, String)) {
        for (i, (label, value)) in [a, b].into_iter().enumerate() {
            let x = c.x + i as f32 * c.w / 2.0;
            self.text(&value, Rect::new(x, c.y - 2.0, c.w / 2.0, 22.0), 16.0, true, INK, Left);
            self.text(label, Rect::new(x, c.y + 20.0, c.w / 2.0, 16.0), 12.0, false, DIM, Left);
        }
    }

    fn processes(&mut self, st: &Stats, r: Rect) {
        let c = self.card(r, "Top apps", "");
        let head = Rect::new(c.x, r.y + 11.0, c.w, 16.0);
        self.text("Memory", head, 12.0, false, DIM, Right);
        self.text("CPU", Rect { w: c.w - 80.0, ..head }, 12.0, false, DIM, Right);
        let rows = ((c.h + 6.5) / 22.0) as usize;
        for (i, p) in st.processes.iter().take(rows).enumerate() {
            let row = Rect::new(c.x, c.y - 2.0 + i as f32 * 22.0, c.w, 18.0);
            self.text(&p.name, Rect { w: c.w - 130.0, ..row }, 13.0, false, INK, Left);
            self.text(&format!("{:.1}%", p.cpu), Rect { w: c.w - 80.0, ..row }, 13.0, false, INK, Right);
            self.text(&size(p.mem), row, 13.0, false, INK, Right);
        }
    }

    // ------------------------------------------------------------ parts

    /// Card with a title line. Returns the space below it.
    fn card(&mut self, r: Rect, title: &str, detail: &str) -> Rect {
        self.fill(r, 12.0, CARD, 1.0);
        let line = Rect::new(r.x + 14.0, r.y + 10.0, r.w - 28.0, 18.0);
        self.text(title, line, 13.0, true, INK, Left);
        let tw = 74.0;
        self.text(detail, Rect::new(line.x + tw, line.y, line.w - tw, 18.0), 12.0, false, DIM, Right);
        Rect::new(line.x, r.y + 36.0, line.w, r.h - 48.0)
    }

    fn pairs(&mut self, r: Rect, items: &[(&str, Option<String>)]) {
        let w = r.w / items.len() as f32;
        for (i, (label, value)) in items.iter().enumerate() {
            let cell = Rect::new(r.x + i as f32 * w, r.y, w, r.h);
            self.text(label, cell, 12.0, false, DIM, Left);
            let off = 7.0 + 5.9 * label.len() as f32;
            let v = value.as_deref().unwrap_or("–");
            self.text(v, Rect::new(cell.x + off, cell.y, w - off, cell.h), 12.0, true, INK, Left);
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
            self.text(top, line, 10.0, false, DIM, Left);
            self.text("Last 60 s", line, 10.0, false, DIM, Right);
            r.y += 15.0;
            r.h -= 15.0;
        }
        for f in [0.0, 0.5, 1.0] {
            self.fill(Rect::new(r.x, r.y + r.h * f - 0.5, r.w, 1.0), 0.0, GRID, 1.0);
        }
        let n = data.0.len();
        if n < 2 {
            return;
        }
        let step = r.w / (HISTORY - 1) as f32;
        let pt = |i: usize| Vector2 {
            x: r.x + r.w - (n - 1 - i) as f32 * step,
            y: r.y + r.h * (1.0 - (data.0[i] / max).clamp(0.0, 1.0)),
        };
        for closed in [true, false] {
            let _ = self.path(&pt, n, closed.then_some(r.y + r.h), col);
        }
    }

    fn path(&self, pt: &dyn Fn(usize) -> Vector2, n: usize, floor: Option<f32>, col: u32) -> Result<()> {
        unsafe {
            let g = self.ui.factory.CreatePathGeometry()?;
            let s = g.Open()?;
            let begin = if floor.is_some() { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
            s.BeginFigure(pt(0), begin);
            for i in 1..n {
                s.AddLine(pt(i));
            }
            if let Some(y) = floor {
                s.AddLine(Vector2 { x: pt(n - 1).x, y: y });
                s.AddLine(Vector2 { x: pt(0).x, y: y });
            }
            s.EndFigure(if floor.is_some() { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            s.Close()?;
            if floor.is_some() {
                self.brush.SetColor(&color(col, 0.14));
                self.rt.FillGeometry(&g, self.brush, None);
            } else {
                self.brush.SetColor(&color(col, 1.0));
                self.rt.DrawGeometry(&g, self.brush, 1.75, None);
            }
        }
        Ok(())
    }

    fn fill(&mut self, r: Rect, radius: f32, col: u32, a: f32) {
        unsafe {
            self.brush.SetColor(&color(col, a));
            if radius > 0.0 {
                let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
                self.rt.FillRoundedRectangle(&rr, self.brush);
            } else {
                self.rt.FillRectangle(&r.d2d(), self.brush);
            }
        }
    }

    fn text(&mut self, s: &str, r: Rect, px: f32, bold: bool, col: u32, align: Align) {
        let Ok(f) = self.format(px, bold, align) else { return };
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&color(col, 1.0));
            let opt = D2D1_DRAW_TEXT_OPTIONS_CLIP;
            self.rt.DrawText(&wide, &f, &r.d2d(), self.brush, opt, DWRITE_MEASURING_MODE_NATURAL);
        }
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
fn memory_color(used: f32) -> u32 {
    if used >= 0.95 { HOT } else if used >= 0.85 { WARN } else { BLUE }
}
/// Nearly full means both a small share and little space: 5% of a huge drive is still plenty.
fn drive_color(free: u64, total: u64) -> u32 {
    let (share, gb) = (ratio(free, total), free >> 30);
    if share < 0.05 && gb < 20 {
        HOT
    } else if share < 0.1 && gb < 50 {
        WARN
    } else {
        BLUE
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

    #[test]
    fn clock_is_12_hour() {
        let t = [(0, 5), (9, 30), (11, 59), (12, 0), (13, 7), (23, 59)].map(|(h, m)| clock(h, m));
        assert_eq!(t, ["12:05 AM", "9:30 AM", "11:59 AM", "12:00 PM", "1:07 PM", "11:59 PM"]);
    }

    #[test]
    fn date_names() {
        assert_eq!(date(4, 12, 31), "Thu, Dec 31");
        assert_eq!(date(0, 1, 3), "Sun, Jan 3");
    }

    #[test]
    fn bars_warn_when_nearly_full() {
        let g = 1u64 << 30;
        assert_eq!(drive_color(300 * g, 500 * g), BLUE);
        assert_eq!(drive_color(40 * g, 500 * g), WARN);
        assert_eq!(drive_color(10 * g, 500 * g), HOT);
        assert_eq!(drive_color(150 * g, 4000 * g), BLUE);
        assert_eq!([0.6, 0.9, 0.97].map(memory_color), [BLUE, WARN, HOT]);
    }
}
