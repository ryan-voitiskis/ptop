use super::{Data, FanSpeed, Graph, Point, Thermal, View};
mod processor;
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, BorderType, Borders, Clear, Widget},
};

const INK: Color = Color::Rgb(241, 247, 244);
const DIM: Color = Color::Rgb(153, 170, 180);
const LINE: Color = Color::Rgb(76, 92, 103);
const LILAC: Color = Color::Rgb(189, 147, 249);
const BLUE: Color = Color::Rgb(139, 233, 253);
const GREEN: Color = Color::Rgb(80, 250, 123);
const ROSE: Color = Color::Rgb(255, 121, 198);
const RED: Color = Color::Rgb(255, 98, 105);
const GOLD: Color = Color::Rgb(255, 195, 102);
const MINT: Color = Color::Rgb(104, 232, 193);
const YELLOW: Color = Color::Rgb(245, 230, 116);
const PRESSURE: [(&str, &str, Color); 5] = [
    ("NOMINAL", "No thermal warning", GREEN),
    ("FAIR", "Watch sustained load", YELLOW),
    ("SERIOUS", "Reduce heavy work", GOLD),
    ("CRITICAL", "Pause heavy work now", RED),
    ("UNKNOWN", "Pressure unavailable", DIM),
];

// Visual ranges for the hottest chip sensor only. macOS supplies its own state.
fn heat(hot: Option<u8>) -> (&'static str, Color) {
    match hot {
        None => ("", DIM),
        Some(0..=69) => ("COOL", BLUE),
        Some(70..=89) => ("WARM", YELLOW),
        Some(90..=99) => ("HOT", GOLD),
        Some(100..) => ("VERY HOT", RED),
    }
}
const DIGITS: [[&str; 3]; 10] = [
    ["█▀█", "█ █", "█▄█"],
    ["▄█ ", " █ ", "▄█▄"],
    ["▀▀█", "█▀▀", "█▄▄"],
    ["▀▀█", " ▀█", "▄▄█"],
    ["█ █", "▀▀█", "  █"],
    ["█▀▀", "▀▀█", "▄▄█"],
    ["█▀▀", "█▀█", "█▄█"],
    ["▀▀█", "  █", "  █"],
    ["█▀█", "█▀█", "█▄█"],
    ["█▀█", "▀▀█", "▄▄█"],
];
fn temp(v: Option<u8>) -> String {
    v.map_or_else(|| "—".into(), |n| format!("{n}°C"))
}
fn pct(v: Option<u8>) -> String {
    v.map_or_else(|| "—".into(), |n| format!("{n}%"))
}
impl std::fmt::Display for FanSpeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Fan {} RPM", self.rpm)?;
        if let Some(percent) = self.percent {
            write!(f, " ({percent}%)")?;
        }
        Ok(())
    }
}
// Leave a gap before the next column. Even short labels identify averages.
fn gpu_line(load: Option<u8>, mhz: Option<u32>, width: u16) -> String {
    let mut line = format!("GPU {}", pct(load));
    let room = usize::from(width).saturating_sub(line.len());
    if let Some(n) = mhz {
        if room >= 14 {
            line.push_str(&format!("  avg {n} MHz"));
        } else if room >= 10 {
            line.push_str(&format!("  ~{n}MHz"));
        }
    }
    line
}
fn gib(n: u64) -> String {
    format!("{:.1}G", n as f64 / 1073741824.)
}
fn rate(n: Option<u64>) -> String {
    let Some(n) = n else { return "—".into() };
    if n < 1024 {
        format!("{n} B/s")
    } else if n < 1048576 {
        format!("{:.0} KiB/s", n as f64 / 1024.)
    } else {
        format!("{:.1} MiB/s", n as f64 / 1048576.)
    }
}
fn row(b: &mut Buffer, r: Rect, y: u16, txt: impl AsRef<str>, color: Color) {
    if y >= r.height || r.width == 0 {
        return;
    }
    let text = txt.as_ref();
    let width = usize::from(r.width);
    // Most values and process names are one byte per cell. Keep Ratatui's
    // grapheme segmentation and width handling for all other strings.
    if text.bytes().all(|c| matches!(c, b' '..=b'~')) {
        let index = b.index_of(r.x, r.y + y);
        for (cell, c) in b.content[index..index + width].iter_mut().zip(text.bytes()) {
            cell.set_char(char::from(c)).set_fg(color);
        }
    } else {
        b.set_stringn(r.x, r.y + y, text, width, color);
    }
}
fn panel(b: &mut Buffer, r: Rect, title: &str, color: Color, mode: usize) -> Rect {
    let block = Block::default()
        .borders(if mode == 1 {
            Borders::TOP
        } else {
            Borders::ALL
        })
        .border_type(if mode == 0 {
            BorderType::Rounded
        } else {
            BorderType::Plain
        })
        .border_style(if mode == 0 { color } else { LINE })
        .title(
            format!(" {title} ")
                .fg(if mode == 0 { INK } else { color })
                .bold(),
        );
    let inner = block.inner(r).inner(Margin::new(1, 0));
    block.render(r, b);
    inner
}
fn bar(b: &mut Buffer, r: Rect, n: u8, color: Color) {
    let halves = (n.min(100) as u32 * r.width as u32 + 25) / 50;
    for i in 0..r.width {
        let remaining = halves.saturating_sub(2 * i as u32);
        b[(r.x + i, r.y)]
            .set_symbol(match remaining {
                0 => "─",
                1 => "╸",
                _ => "━",
            })
            .set_fg(if remaining > 0 { color } else { LINE });
    }
}
struct Plot {
    ink: Color,
    trace: bool,
    inverted: bool,
    shade: Option<Color>,
}

impl Plot {
    fn new(ink: Color, design: usize) -> Self {
        Self {
            ink,
            trace: design != 0,
            inverted: false,
            shade: None,
        }
    }
}

// Two samples per Braille cell. Empty history is left blank.
fn graph(
    b: &mut Buffer,
    r: Rect,
    d: &Data,
    val: impl Fn(&Point) -> Option<u64>,
    max: u64,
    plot: Plot,
) {
    if r.is_empty() {
        return;
    }
    let color = plot.ink;
    // Give gaps the trace's foreground. Clearing a dot over SSH then needs
    // just a space instead of resetting and resending the RGB colour.
    let used = (d.history.len() + usize::from(d.half_cell))
        .div_ceil(2)
        .min(r.width as usize) as u16;
    if used > 1 {
        let left = r.right() - used;
        for y in r.y..r.bottom() {
            // Leave Scope's pre-drawn horizontal grid lines alone.
            if b[(left, y)].symbol() == " " {
                let index = b.index_of(left, y);
                for cell in &mut b.content[index..index + usize::from(used)] {
                    cell.set_fg(color);
                }
            }
        }
    }
    let lower = if !plot.trace && r.height >= 4 {
        match color {
            LILAC => BLUE,
            BLUE | ROSE => LILAC,
            _ => color,
        }
    } else {
        color
    };

    // Heights are in dots, measured from the bottom of the chart.
    let mut previous = None;
    let mut values = d.visible(r.width);
    let mut next_span = || {
        let Some(v) = values.next().and_then(&val) else {
            previous = None;
            return 0..0;
        };
        let top =
            (v.min(max) as f64 / max.max(1) as f64 * (4 * r.height - 1) as f64).round() as u16;
        let start = if plot.trace {
            previous.unwrap_or(top)
        } else {
            0
        };
        previous = Some(top);
        start.min(top)..start.max(top) + 1
    };
    // Reflect both the row order and the four dots inside each cell.
    let (left_mask, right_mask) = if plot.inverted {
        ([0, 1, 3, 7, 71], [0, 8, 24, 56, 184])
    } else {
        ([0, 64, 68, 70, 71], [0, 128, 160, 176, 184])
    };
    for col in 0..used {
        let right = if col == 0 && d.half_cell {
            0..0
        } else {
            next_span()
        };
        let left = next_span();
        let bottom = if left.is_empty() {
            right.start
        } else if right.is_empty() {
            left.start
        } else {
            left.start.min(right.start)
        };
        let x = r.right() - 1 - col;
        // Compose both halves at once, leaving grid lines and gaps intact.
        let rows = left.end.max(right.end).div_ceil(4);
        for line in bottom / 4..rows {
            let base = line * 4;
            let n = |h: u16| usize::from(h.saturating_sub(base).min(4));
            let bits = left_mask[n(left.end)]
                ^ left_mask[n(left.start)]
                ^ right_mask[n(right.end)]
                ^ right_mask[n(right.start)];
            // In filled charts the left sample sets the colour when present.
            let top = if left.end > base { left.end } else { right.end };
            let fg = if let Some(shade) = plot.shade {
                if line + 1 == rows { color } else { shade }
            } else if top.min(base + 4) <= r.height * 2 {
                lower
            } else {
                color
            };
            let y = if plot.inverted {
                r.y + line
            } else {
                r.bottom() - 1 - line
            };
            b[(x, y)]
                .set_char(char::from_u32(0x2800 + bits).unwrap())
                .set_fg(fg);
        }
    }
}
fn compact_temps(b: &mut Buffer, r: Rect, t: &Thermal) {
    let (label, detail, accent) = PRESSURE[t.pressure];
    let (band, color) = heat(t.hot);
    if r.width < 16 || r.height < 2 {
        row(b, r, 0, label, accent);
        row(b, r, 1, temp(t.hot), color);
        return;
    }
    let (hot, pressure) = match r.width {
        31.. => ("Chip hotspot    ", "macOS pressure  "),
        26.. => ("Hotspot   ", "Pressure  "),
        _ => ("", ""),
    };
    Line::from(vec![
        hot.fg(DIM),
        format!("{}  {band}", temp(t.hot)).fg(color).bold(),
    ])
    .render(r, b);
    let mut state = Line::from(vec![
        pressure.fg(DIM),
        format!("● {label}").fg(accent).bold(),
    ]);
    if state.width() + 2 + detail.len() <= r.width as usize {
        state.push_span(format!("  {detail}").fg(INK));
    }
    state.render(r.split_at_y(1).1, b);
}

fn large_temps(b: &mut Buffer, a: Rect, t: &Thermal) {
    let (digits, right) = a.split_at_x((a.width - 24).clamp(20, 28));
    let (_, text) = right.split_at_x(2);
    let (band, color) = heat(t.hot);
    if let Some(h) = t.hot {
        let num = h.to_string();
        let width = 4 * num.len() as u16;
        let start = digits.x + (digits.width - width - band.len() as u16) / 2;
        for (i, n) in num.bytes().enumerate() {
            for (j, s) in DIGITS[(n - b'0') as usize].iter().enumerate() {
                b.set_string(start + 4 * i as u16, digits.y + j as u16, s, color);
            }
        }
        b.set_string(start + width, digits.y, "°C", color);
        b.set_string(
            start + width,
            digits.y + 2,
            band,
            Style::new().fg(color).bold(),
        );
    } else {
        row(b, digits, 1, "Unavailable", DIM);
    }
    for y in 0..3 {
        b.set_string(right.x, right.y + y, "│", LINE);
    }
    let (label, detail, accent) = PRESSURE[t.pressure];
    let heading = if text.width >= 22 {
        "macOS thermal pressure"
    } else {
        "macOS pressure"
    };
    row(b, text, 0, heading, DIM);
    b.set_string(
        text.x,
        text.y + 1,
        format!("● {label}"),
        Style::new().fg(accent).bold(),
    );
    if t.pressure < 4 {
        let n = ((text.width - 11) / 4).min(4);
        for i in 0..4 {
            let active = i <= t.pressure as u16;
            b.set_string(
                text.x + 12 + i * n,
                text.y + 1,
                if active { "━" } else { "─" }.repeat(n as usize - 1),
                if active { accent } else { LINE },
            );
        }
    }
    row(b, text, 2, detail, INK);
}

fn temps(b: &mut Buffer, r: Rect, d: &Data, m: usize) {
    let t = &d.thermal;
    let title = if m == 2 {
        "temps  ·  hotspot history"
    } else {
        "temps  ·  chip hotspot"
    };
    // Reserve the widest reading so the title stays put as the fan speeds up.
    let fan_width = match t.fan {
        Some(fan) if fan.percent.is_some() => " Fan 20000 RPM (100%) ".len(),
        Some(_) => " Fan 20000 RPM ".len(),
        None => 0,
    };
    let title = if title.chars().count() + fan_width + 6 > usize::from(r.width) {
        "temps"
    } else {
        title
    };
    let a = panel(b, r, title, if m == 0 { LILAC } else { MINT }, m);
    if let Some(fan) = t.fan {
        let fan = format!(" {fan} ");
        b.set_string(r.right() - 2 - fan.len() as u16, r.y, fan, BLUE);
    }
    let next = if m != 2 && a.width >= 42 && a.height >= 6 {
        large_temps(b, a, t);
        4
    } else {
        compact_temps(b, a, t);
        2
    };
    let mean = temp(t.mean);
    let batt = temp(t.battery);
    let history_width = if m == 2 && a.height >= next + 7 {
        a.width - 5
    } else {
        a.width
    };
    let peak = temp(d.visible(history_width).filter_map(|p| p.hot).max());
    let y = a.height - 1;
    row(b, a, y, format!("Avg {mean}"), INK);
    let battery = format!("Battery {batt}");
    if a.width >= 39 {
        row(b, a.split_at_x((a.width - 13) / 2).1, y, battery, INK);
        row(
            b,
            a.split_at_x(a.width - 10).1,
            y,
            format!("Peak {peak}"),
            INK,
        );
    } else {
        row(b, a.split_at_x(a.width - 13).1, y, battery, INK);
    }
    if t.hot.is_some() && a.height > next + 1 {
        let (_, mut plot) = a.split_at_y(next);
        plot.height -= 1;
        if m == 2 && plot.height >= 6 {
            let (axis, chart) = plot.split_at_x(5);
            let values = || d.visible(chart.width).filter_map(|p| p.hot);
            let low = values().min().unwrap_or_default().saturating_sub(4) / 5 * 5;
            let high = (values().max().unwrap_or_default() + 8) / 5 * 5;
            for i in [0, plot.height / 2, plot.height - 1] {
                let mark = high as u16 - i * (high - low) as u16 / (plot.height - 1);
                row(b, axis, i, format!("{mark:>3}°"), INK);
                row(b, chart, i, "┄".repeat(chart.width as usize), LINE);
            }
            graph(
                b,
                chart,
                d,
                |p| p.hot.map(|v| v.saturating_sub(low) as u64),
                (high - low) as u64,
                Plot::new(GOLD, m),
            );
            return;
        }
        graph(
            b,
            plot,
            d,
            |p| p.hot.map(u64::from),
            120,
            Plot::new(if m == 0 { ROSE } else { MINT }, m),
        );
    }
}
fn lower(b: &mut Buffer, r: Rect, d: &Data, m: usize, p: Point) {
    let (left, right) = r.split_at_x(r.width / 2);
    let (mem, network) = if m == 0 { (GREEN, RED) } else { (MINT, BLUE) };
    let a = panel(b, left, "mem", mem, m);
    row(b, a, 0, format!("{} / {}", gib(d.used), gib(d.total)), INK);
    row(b, a, 1, format!("{}% used", p.mem), mem);
    let (_, mut plot) = a.split_at_y(2);
    plot.height = plot.height.saturating_sub(1);
    if plot.height >= 8 {
        row(
            b,
            a,
            a.height - 2,
            format!("Unused {}", gib(d.total.saturating_sub(d.used))),
            DIM,
        );
        plot.height -= 1;
    }
    graph(b, plot, d, |p| Some(p.mem as u64), 100, Plot::new(mem, m));
    row(b, a, a.height - 1, format!("Swap {}", gib(d.swap)), DIM);
    let a = panel(b, right, "net  ·  en*", network, m);
    let (down, up) = a.split_at_y(a.height / 2);
    for (area, speed, arrow, col, rx) in [
        (down, p.down, "↓", BLUE, true),
        (up, p.up, "↑", if m == 0 { ROSE } else { GOLD }, false),
    ] {
        let direction = if area.width >= 20 {
            if rx { "Down " } else { "Up   " }
        } else {
            ""
        };
        row(
            b,
            area,
            0,
            format!("{arrow} {direction}{}", rate(speed)),
            col,
        );
        let (_, plot) = area.split_at_y(1);
        let val = |p: &Point| if rx { p.down } else { p.up };
        let peak = d.visible(plot.width).filter_map(val).max().unwrap_or(1);
        graph(b, plot, d, val, peak, Plot::new(col, m));
    }
}
fn tasks(b: &mut Buffer, r: Rect, d: &Data, v: &View) {
    let count = v.task_count(d);
    let first = v.scroll.min(count.saturating_sub(task_rows(b.area, v)));
    let counter = if first > 0 {
        format!("{}–{}/{}", first + 1, first + task_rows(b.area, v), count)
    } else if !v.filter.is_empty() {
        format!("{count}/{}", d.procs.len())
    } else {
        count.to_string()
    };
    let a = panel(b, r, &format!("proc  ·  {counter}"), BLUE, v.design);
    let accent = if v.design == 2 { GOLD } else { BLUE };
    let (id, other) = a.split_at_x(7);
    let (program, stats) = other.split_at_x(other.width - 17);
    let bar_width = if program.width >= 26 && v.design != 1 {
        (program.width / 3).min(16)
    } else {
        0
    };
    let (name, meter) = program.split_at_x(program.width - bar_width);
    row(b, id, 0, "  PID", DIM);
    row(b, name, 0, "PROGRAM", DIM);
    let (mem, cpu) = stats.split_at_x(7);
    let sorted = Style::new().fg(accent).bold();
    for (col, label, active) in [(mem, "MEM", v.sort_mem), (cpu, "CPU%", !v.sort_mem)] {
        let x = col.right() - label.len() as u16;
        if active {
            b.set_string(x - 2, col.y, "↓", sorted);
        }
        b.set_string(x, col.y, label, if active { sorted } else { DIM.into() });
    }
    if count == 0 {
        row(
            b,
            a,
            2,
            if v.paused && d.procs.is_empty() {
                "Paused · Space to sample"
            } else if v.filter.is_empty() {
                "Sampling processes…"
            } else {
                "No matches · Esc clears filter"
            },
            DIM,
        );
    }
    for (i, t) in d
        .procs
        .iter()
        .filter(|t| v.matches(t))
        .skip(first)
        .take(a.height as usize - 1)
        .enumerate()
    {
        let y = i as u16 + 1;
        row(b, id, y, format!("{:>5}", t.pid), DIM);
        row(
            b,
            name,
            y,
            &t.name,
            if v.design == 0 && first + i < 5 {
                GREEN
            } else {
                INK
            },
        );
        if bar_width > 0 {
            let value = if v.sort_mem {
                100. * t.mem as f32 / d.total.max(1) as f32
            } else {
                t.cpu.unwrap_or_default()
            };
            bar(
                b,
                Rect {
                    y: meter.y + y,
                    height: 1,
                    ..meter
                },
                value.round() as u8,
                accent,
            );
        }
        let mem = if t.mem == 0 {
            "—".to_owned()
        } else if t.mem < 1048576 {
            "<1M".to_owned()
        } else if t.mem >= 1073741824 {
            gib(t.mem)
        } else {
            format!("{}M", t.mem / 1048576)
        };
        row(
            b,
            stats,
            y,
            match t.cpu {
                Some(cpu) => format!("{mem:>7}  {cpu:>8.1}"),
                None => format!("{mem:>7}         —"),
            },
            if first + i < 3 { accent } else { DIM },
        );
    }
}

fn top_height(body_height: u16, v: &View) -> u16 {
    match (v.graph, v.design) {
        (Graph::Heatmap, _) => (body_height.saturating_mul(2) / 5).clamp(9, 19),
        (Graph::Mirror, 1) => 9,
        (_, 1) => 7,
        (_, 2) => 8,
        (Graph::Mirror, _) => (body_height / 3).clamp(10, 15),
        (Graph::Crest, _) => (body_height / 3).clamp(8, 15),
    }
}
pub(super) fn task_rows(area: Rect, v: &View) -> usize {
    let h = area.height.saturating_sub(1);
    usize::from(
        h.saturating_sub(top_height(h, v) + if v.design == 1 { 2 } else { 3 })
            .max(1),
    )
}
fn shortcuts(b: &mut Buffer) {
    let area = b.area;
    let w = area.width.min(53);
    let legend = w >= 53 && area.height >= 19;
    let h = if legend { 19 } else { area.height.min(15) };
    let r = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    Clear.render(r, b);
    let a = panel(b, r, "ptop  ·  shortcuts", LILAC, 0);
    for (i, (key, label)) in [
        (
            "g",
            if a.width >= 48 {
                "Mirror / Dracula crest / Core heatmap"
            } else {
                "Cycle graphs"
            },
        ),
        ("t", "Cycle Dracula / Quiet / Scope"),
        ("e", "Toggle 2-second eco mode"),
        ("space", "Pause or resume sampling"),
        ("p", "Show or hide processes"),
        ("s", "Sort by CPU or memory"),
        ("/", "Filter by program or PID"),
        ("enter", "Keep filter"),
        ("esc", "Clear filter or quit"),
        ("↑ ↓", "Scroll processes"),
        ("PgUp PgDn", "Move one page"),
        ("home end", "First or last page"),
        ("q / ?", "Quit / close help"),
    ]
    .iter()
    .enumerate()
    {
        row(b, a, i as u16, *key, BLUE);
        if a.width > 11 {
            row(b, a.split_at_x(11).1, i as u16, *label, INK);
        }
    }
    if legend {
        row(b, a, 13, "─".repeat(a.width as usize), LINE);
        row(b, a, 14, "ptop hotspot bands · °C", DIM);
        Line::from(vec![
            "<70 COOL  ".fg(BLUE),
            "70–89 WARM  ".fg(YELLOW),
            "90–99 HOT  ".fg(GOLD),
            "100+ VERY HOT".fg(RED),
        ])
        .render(a.split_at_y(15).1, b);
        row(b, a, 16, "macOS reports pressure separately.", INK);
    }
}

pub(super) fn tiny(area: Rect) -> bool {
    area.width < 36 || area.height < 16
}
pub(super) fn full(area: Rect) -> bool {
    area.width >= 76 && area.height >= 22
}
pub(super) fn shows_tasks(area: Rect, v: &View) -> bool {
    full(area) && !v.hide_tasks
}

fn footer(b: &mut Buffer, r: Rect, v: &View) {
    if (v.editing || !v.filter.is_empty()) && shows_tasks(b.area, v) {
        let action = if v.editing {
            "▏  Enter apply · Esc clear"
        } else {
            "   / edit · Esc clear"
        };
        let status = if v.paused { " PAUSED" } else { "" };
        row(b, r, 0, format!("{status} / {}{action}", v.filter), BLUE);
        return;
    }
    let mode = ["Dracula", "Quiet", "Scope"][v.design];
    let status = if v.paused {
        "PAUSED"
    } else if v.eco {
        "eco 2s"
    } else {
        "1s"
    };
    let keys = if !full(b.area) {
        if r.width >= 56 {
            "t theme   e eco   ? help   q quit"
        } else {
            "? help   q quit"
        }
    } else if v.hide_tasks {
        if r.width >= 90 {
            "g graph   t theme   e eco   p tasks   space pause   ? help   q quit"
        } else {
            "g graph   t theme   p tasks   ? help   q quit"
        }
    } else if r.width >= 110 {
        "g graph   t theme   e eco   / filter   s sort   p tasks   space pause   ? help   q quit"
    } else {
        "g graph   t theme   / filter   s sort   ? help   q quit"
    };
    row(
        b,
        r,
        0,
        format!(" {mode} · {status}"),
        if v.paused { GOLD } else { DIM },
    );
    if r.width >= 34 {
        let start = r.width.saturating_sub(keys.len() as u16 + 1);
        if start >= 20 {
            let mut x = r.x + start;
            for key in keys.split("   ") {
                let (binding, label) = key.split_once(' ').unwrap();
                b.set_string(x, r.y, binding, BLUE);
                b.set_string(x + binding.len() as u16 + 1, r.y, label, DIM);
                x += key.len() as u16 + 3;
            }
        } else {
            row(b, r.split_at_x(20).1, 0, "? help  q quit", DIM);
        }
    }
}

pub(super) fn render(b: &mut Buffer, d: &Data, v: &View) {
    let area = b.area;
    let m = v.design;
    let p = d.history.back().copied().unwrap_or_default();
    if tiny(area) {
        compact_temps(b, area, &d.thermal);
        if let Some(fan) = d.thermal.fan {
            let mut label = fan.to_string();
            if label.len() > usize::from(area.width) {
                label = format!("Fan {} RPM", fan.rpm);
            }
            row(b, area, 2, label, DIM);
        }
        let cpu = format!("CPU {}%   ", p.cpu);
        let gpu = gpu_line(
            p.gpu,
            d.gpu_mhz,
            area.width.saturating_sub(cpu.len() as u16),
        );
        row(b, area, 3, format!("{cpu}{gpu}"), BLUE);
        row(
            b,
            area,
            4,
            format!("RAM {}%   {}", p.mem, gib(d.used)),
            GREEN,
        );
        row(
            b,
            area,
            5,
            format!("↓ {}  ↑ {}", rate(p.down), rate(p.up)),
            DIM,
        );
        row(
            b,
            area,
            7,
            if v.paused {
                "PAUSED   q quit"
            } else {
                "q quit"
            },
            DIM,
        );
        return;
    }
    let (body, foot) = area.split_at_y(area.height - 1);
    footer(b, foot, v);
    if !full(area) {
        let (processor, stack) = body.split_at_y((body.height / 4).clamp(4, 7));
        let a = panel(b, processor, &format!("ptop  ·  {}", d.model), LILAC, m);
        let (c, g) = a.split_at_x(a.width / 2);
        row(b, c, 0, format!("CPU {}%", p.cpu), LILAC);
        row(b, g, 0, gpu_line(p.gpu, d.gpu_mhz, g.width), BLUE);
        for (rect, value, color) in [(c, Some(p.cpu), LILAC), (g, p.gpu, BLUE)] {
            if let Some(n) = value {
                let (_, mut line) = rect.split_at_y(1);
                line.width -= 2;
                bar(b, line, n, color);
            }
        }
        let (hot, bottom) = stack.split_at_y((stack.height / 2).max(5));
        temps(b, hot, d, m);
        lower(b, bottom, d, m, p);
        if v.help {
            shortcuts(b);
        }
        return;
    }
    let top = top_height(body.height, v);
    let (processor, rest) = body.split_at_y(top);
    processor::draw(b, processor, d, v, p);
    let (stack, proc) = rest.split_at_x(if v.hide_tasks {
        rest.width
    } else {
        ((u32::from(rest.width) * 45 / 100) as u16).max(36)
    });
    let height = match m {
        1 => 8.min(stack.height - 6),
        2 => stack.height - 7,
        _ => stack.height / 2,
    };
    let (hot, bottom) = stack.split_at_y(height);
    temps(b, hot, d, m);
    lower(b, bottom, d, m, p);
    if !v.hide_tasks {
        tasks(b, proc, d, v);
    }
    if v.help {
        shortcuts(b);
    }
}

trait Split {
    fn split_at_x(self, x: u16) -> (Rect, Rect);
    fn split_at_y(self, y: u16) -> (Rect, Rect);
}
impl Split for Rect {
    fn split_at_x(self, x: u16) -> (Rect, Rect) {
        (
            Rect { width: x, ..self },
            Rect {
                x: self.x + x,
                width: self.width - x,
                ..self
            },
        )
    }
    fn split_at_y(self, y: u16) -> (Rect, Rect) {
        (
            Rect { height: y, ..self },
            Rect {
                y: self.y + y,
                height: self.height - y,
                ..self
            },
        )
    }
}

pub(super) fn snapshot(d: &Data) -> String {
    let p = d.history.back().copied().unwrap_or_default();
    let t = &d.thermal;
    let (state, detail, _) = PRESSURE[t.pressure];
    let (band, _) = heat(t.hot);
    let fan = t.fan.map_or_else(String::new, |fan| format!("  {fan}"));
    let gpu = gpu_line(p.gpu, d.gpu_mhz, u16::MAX);
    let suffix = if band.is_empty() { "" } else { " " };
    format!(
        "{}  CPU {}%  {gpu}  RAM {}%  Hotspot {}{suffix}{band}  Avg {}{fan}  Battery {}  macOS thermal pressure {state} · {detail}",
        d.model,
        p.cpu,
        p.mem,
        temp(t.hot),
        temp(t.mean),
        temp(t.battery),
    )
}

#[cfg(test)]
mod render_tests {
    use super::*;

    #[test]
    fn row_matches_ratatui_clipping_and_styles() {
        for text in ["long name", "7.8M", "e\u{301}猫", "a\tb", "x\u{7f}y"] {
            let mut b = Buffer::empty(Rect::new(0, 0, 8, 2));
            let mut expected = b.clone();
            row(&mut b, Rect::new(2, 0, 4, 2), 1, text, BLUE);
            expected.set_stringn(2, 1, text, 4, BLUE);
            assert_eq!(b, expected);
        }
    }

    #[test]
    fn new_readings_fill_the_last_cell_before_scrolling() {
        let mut d = Data::default();
        let area = Rect::new(0, 0, 2, 1);
        let draw = |data: &Data| {
            let mut b = Buffer::empty(area);
            graph(
                &mut b,
                area,
                data,
                |p| Some(p.cpu.into()),
                100,
                Plot::new(GREEN, 0),
            );
            b
        };
        let high = Point {
            cpu: 100,
            ..Point::default()
        };
        d.record(high);
        assert_eq!(draw(&d)[(1, 0)].symbol(), "⡇");
        d.record(high);
        assert_eq!(draw(&d)[(1, 0)].symbol(), "⣿");
        d.record(Point::default());
        let left = draw(&d);
        assert_eq!(left[(0, 0)].symbol(), "⣿");
        assert_eq!(left[(1, 0)].symbol(), "⡀");
        d.record(high);
        let right = draw(&d);
        assert_eq!(right[(0, 0)], left[(0, 0)]);
        assert_eq!(right[(1, 0)].symbol(), "⣸");
    }

    #[test]
    fn traces_keep_grid_lines_in_gaps_and_merge_both_halves() {
        let mut d = Data::default();
        d.history
            .extend([Some(0), None, Some(7), Some(1)].map(|down| Point {
                down,
                ..Point::default()
            }));
        let area = Rect::new(0, 0, 2, 2);
        for mode in [1, 2] {
            let mut b = Buffer::with_lines(["┄┄", "┄┄"]);
            graph(&mut b, area, &d, |p| p.down, 7, Plot::new(MINT, mode));
            assert_eq!(b[(0, 0)].symbol(), "┄");
            assert_eq!(b[(0, 1)].symbol(), "⡀");
            assert_eq!(b[(1, 0)].symbol(), "⡇");
            assert_eq!(b[(1, 1)].symbol(), "⠧");
        }
    }

    #[test]
    fn filled_graph_uses_last_dot_colour_at_odd_height() {
        let mut d = Data::default();
        d.history.extend([9, 10, 10, 9].map(|cpu| Point {
            cpu,
            ..Point::default()
        }));
        let area = Rect::new(0, 0, 2, 5);
        let mut b = Buffer::empty(area);
        graph(
            &mut b,
            area,
            &d,
            |p| Some(p.cpu as u64),
            19,
            Plot::new(LILAC, 0),
        );
        assert_eq!(b[(0, 2)].fg, BLUE);
        assert_eq!(b[(1, 2)].fg, LILAC);
        assert_eq!(b[(1, 3)].symbol(), "⣿");
    }

    #[test]
    fn mirrored_gpu_reflects_rows_and_both_dot_columns_without_filling_gaps() {
        let mut d = Data::default();
        for gpu in [Some(0), Some(1), None, None, Some(5), Some(7)] {
            d.record(Point {
                gpu,
                ..Point::default()
            });
        }
        let area = Rect::new(0, 0, 3, 2);
        let mut b = Buffer::empty(area);
        let mut plot = Plot::new(BLUE, 0);
        plot.inverted = true;
        graph(&mut b, area, &d, |p| p.gpu.map(u64::from), 7, plot);
        assert_eq!(b[(0, 0)].symbol(), "⠙");
        assert_eq!(b[(0, 1)].symbol(), " ");
        assert_eq!(b[(1, 0)].symbol(), " ");
        assert_eq!(b[(1, 1)].symbol(), " ");
        assert_eq!(b[(2, 0)].symbol(), "⣿");
        assert_eq!(b[(2, 1)].symbol(), "⢻");
    }

    #[test]
    fn wide_processor_plots_fill_only_with_real_readings() {
        let mut d = Data {
            cores: vec![80; 10],
            ..Data::default()
        };
        let area = Rect::new(0, 0, 273, 15);
        d.keep_width(area.width);
        let p = Point {
            cpu: 100,
            gpu: Some(100),
            ..Point::default()
        };
        for i in 1..=550u16 {
            d.record(p);
            if !matches!(i, 1 | 240 | 549 | 550) {
                continue;
            }
            for (graph, x, width, gpu_y) in [
                (Graph::Mirror, 2, 269, 10),
                (Graph::Crest, 2, 164, 13),
                (Graph::Heatmap, 6, 261, 13),
            ] {
                let mut b = Buffer::empty(area);
                processor::draw(
                    &mut b,
                    area,
                    &d,
                    &View {
                        graph,
                        ..View::default()
                    },
                    p,
                );
                let end = x + width;
                let start = end - i.div_ceil(2).min(width);
                for col in x..end {
                    let symbol = if col < start {
                        " "
                    } else if d.half_cell && col == end - 1 {
                        "⡇"
                    } else {
                        "⣿"
                    };
                    let cpu = if graph == Graph::Heatmap && col >= start {
                        "▇"
                    } else {
                        symbol
                    };
                    assert_eq!(b[(col, 2)].symbol(), cpu, "{graph:?} at {i}");
                    assert_eq!(b[(col, gpu_y)].symbol(), symbol, "{graph:?} at {i}");
                }
            }
        }
    }
}
