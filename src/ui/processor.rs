use super::*;

const VIOLET_FILL: Color = Color::Rgb(115, 93, 157);
const CYAN_FILL: Color = Color::Rgb(70, 142, 159);
const HEAT: [Color; 7] = [
    Color::Rgb(45, 66, 65),
    Color::Rgb(43, 88, 71),
    Color::Rgb(42, 117, 78),
    Color::Rgb(44, 149, 86),
    Color::Rgb(53, 183, 97),
    Color::Rgb(66, 216, 109),
    GREEN,
];

fn meter(b: &mut Buffer, r: Rect, label: &str, load: Option<u8>, mhz: Option<u32>, ink: Color) {
    row(b, r, 0, format!("{label} {:>4}", pct(load)), ink);
    let mut end = r.width;
    if let Some(mhz) = mhz
        && r.width >= 18
    {
        let clock = if r.width >= 22 {
            format!("avg {mhz:4} MHz")
        } else {
            format!("~{mhz:4}MHz")
        };
        end -= clock.len() as u16;
        row(b, r.split_at_x(end).1, 0, clock, INK);
        end -= 2;
    }
    if let Some(n) = load
        && end >= 15
    {
        bar(b, Rect::new(r.x + 10, r.y, end - 10, 1), n, ink);
    }
}

// Distribute spare cells across columns instead of leaving a ragged edge.
fn column(area: Rect, i: u16, count: u16) -> Rect {
    let at = |j: u16| (u32::from(area.width) * u32::from(j) / u32::from(count)) as u16;
    Rect::new(area.x + at(i), area.y, at(i + 1) - at(i), area.height)
}

fn meters(b: &mut Buffer, area: Rect, cores: &[u8], cols: u16, ink: Color, stacked: bool) {
    let rows = (cores.len() as u16).div_ceil(cols);
    let stride = (area.height / rows).min(2);
    let offset = (area.height - rows * stride) / 2;
    for (i, &usage) in cores.iter().enumerate() {
        let i = i as u16;
        let mut r = column(area, i % cols, cols);
        r.y += offset + stride * (i / cols);
        r.height = 1;
        if i % cols + 1 < cols {
            r.width -= 1;
        }
        row(b, r, 0, format!("C{i}"), DIM);
        let (line, num) = r.split_at_x(r.width - 4);
        row(b, num, 0, format!("{usage:>3}%"), INK);
        if stacked {
            r.y += 1;
            bar(b, r, usage, ink);
        } else if line.width >= 6 {
            bar(
                b,
                Rect::new(line.x + 4, line.y, line.width - 5, 1),
                usage,
                ink,
            );
        }
    }
}

// A row of meters below Mirror leaves the entire time axis free. Use a
// side table for Crest, or when a short window has too many cores to stack.
fn with_cores(b: &mut Buffer, area: Rect, cores: &[u8], v: &View) -> Rect {
    if cores.is_empty() || v.design == 2 {
        return area;
    }
    let n = cores.len() as u16;
    let ink = if v.design == 0 { GREEN } else { MINT };
    let rows = n.div_ceil(area.width / 10);
    if v.graph == Graph::Mirror && rows <= 3 && area.height >= rows + 4 {
        let stacked = rows == 1 && area.height >= 9;
        let (chart, strip) = area.split_at_y(area.height - rows - u16::from(stacked));
        meters(b, strip, cores, n.div_ceil(rows), ink, stacked);
        return chart;
    }
    let cols = n.div_ceil(area.height).max(2);
    if cols > (area.width - 18) / 9 {
        return area;
    }
    let preferred = (u32::from(area.width) * 62 / 100) as u16;
    let split = preferred.min(area.width.saturating_sub(cols * 13).max(18));
    let (mut chart, table) = area.split_at_x(split);
    chart.width -= 2;
    meters(b, table, cores, cols, ink, false);
    chart
}

// Short screens wrap cores into groups, each with the newest data on the right.
fn heatmap(b: &mut Buffer, area: Rect, d: &Data) -> (Rect, Rect) {
    let n = d.cores.len() as u16;
    let columns = n.div_ceil(area.height - 2);
    let rows = n.div_ceil(columns);
    for (i, &usage) in d.cores.iter().enumerate() {
        let mut line = column(area, i as u16 / rows, columns);
        line.y += i as u16 % rows;
        line.height = 1;
        if line.width < 5 {
            continue;
        }
        row(b, line, 0, format!("C{i}"), DIM);
        let mut cells = line.split_at_x(if line.width <= 10 { 3 } else { 4 }).1;
        if cells.width > 5 {
            let space = if columns == 1 { 4 } else { 5 };
            let (history, label) = cells.split_at_x(cells.width - space);
            row(b, label, 0, format!("{usage:>3}%"), INK);
            cells = history;
        }
        let values = &d.core_history[i];
        for (x, &load) in (cells.x..cells.right()).rev().zip(values.iter().rev()) {
            b[(x, line.y)]
                .set_char('▇')
                .set_fg(HEAT[usize::from(load.min(100)) * HEAT.len() / 101]);
        }
    }
    let (header, mut plot) = area.split_at_y(rows).1.split_at_y(1);
    if columns == 1 {
        // Keep the GPU history aligned with the cells between the labels.
        plot = plot.inner(Margin::new(4, 0));
    }
    (header, plot)
}

pub(super) fn draw(b: &mut Buffer, r: Rect, d: &Data, v: &View, p: Point) {
    let cpu = if v.design == 0 { LILAC } else { MINT };
    let gpu = if v.design == 2 { GOLD } else { BLUE };
    let title = format!("ptop  ·  {}  ·  {} cores", d.model, d.cores.len());
    let area = panel(b, r, &title, cpu, v.design);
    let name = v.graph.name();
    if title.len() + name.len() + 6 <= r.width as usize {
        b.set_string(
            area.right() - name.len() as u16 - 1,
            r.y,
            format!(" {name} "),
            cpu,
        );
    }

    let mirror = v.graph == Graph::Mirror;
    let matrix = v.graph == Graph::Heatmap && !d.cores.is_empty();
    let chart = if matrix {
        area
    } else {
        with_cores(b, area, &d.cores, v)
    };
    let (header, body) = chart.split_at_y(1);
    let (gpu_header, gpu_plot) = if matrix {
        meter(
            b,
            header.split_at_x(header.width - 19).0,
            "CPU",
            Some(p.cpu),
            None,
            cpu,
        );
        let legend = header.right() - 17;
        b.set_string(legend, header.y, "0%", DIM);
        for (i, color) in HEAT.into_iter().enumerate() {
            b[(legend + 4 + i as u16, header.y)]
                .set_char('▇')
                .set_fg(color);
        }
        b.set_string(header.right() - 4, header.y, "100%", DIM);
        heatmap(b, body, d)
    } else {
        meter(b, header, "CPU", Some(p.cpu), None, cpu);
        let height = (body.height - 1) / 2;
        let (upper, lower) = body.split_at_y(height);
        let mut plot = Plot::new(cpu, v.design);
        if !plot.trace {
            plot.shade = Some(if mirror { VIOLET_FILL } else { CYAN_FILL });
        }
        graph(b, upper, d, |p| Some(p.cpu.into()), 100, plot);
        if mirror {
            let lower = if lower.height > height + 1 {
                let (axis, plot) = lower.split_at_y(1);
                // The next sampling interval can change while history is paused.
                let minute = if d.history_eco { 15 } else { 30 };
                for (age, x) in (axis.x..axis.right()).rev().enumerate() {
                    let tick = age.is_multiple_of(minute);
                    b[(x, axis.y)]
                        .set_char(if tick { '┼' } else { '─' })
                        .set_fg(LINE);
                }
                plot
            } else {
                lower
            };
            let (plot, label) = lower.split_at_y(height);
            (label, plot)
        } else {
            lower.split_at_y(1)
        }
    };
    meter(b, gpu_header, "GPU", p.gpu, d.gpu_mhz, gpu);
    let mut plot = Plot::new(gpu, v.design);
    plot.inverted = mirror;
    if !plot.trace {
        plot.shade = Some(if v.graph == Graph::Crest {
            VIOLET_FILL
        } else {
            CYAN_FILL
        });
    }
    graph(b, gpu_plot, d, |p| p.gpu.map(u64::from), 100, plot);
}
