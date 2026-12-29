mod mac;
mod network;
mod output;
mod processes;
mod ui;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{Clear, ClearType, EnterAlternateScreen, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use std::{
    collections::VecDeque,
    io::{self, IsTerminal},
    time::{Duration, Instant},
};
use sysinfo::System;

#[derive(Clone, Copy, Debug)]
struct FanSpeed {
    rpm: u32,
    percent: Option<u8>,
}
impl FanSpeed {
    fn new(rpm: u32, max_rpm: Option<u32>) -> Self {
        // Round to the nearest percent, tolerating small tachometer overshoots.
        let percent = max_rpm
            .and_then(|max| (rpm * 100 + max / 2).checked_div(max))
            .map(|n| n.min(100) as u8);
        Self { rpm, percent }
    }
}
#[derive(Default, Debug)]
struct Thermal {
    hot: Option<u8>,
    mean: Option<u8>,
    battery: Option<u8>,
    pressure: usize,
    fan: Option<FanSpeed>,
}
#[derive(Default, Clone, Copy)]
struct Point {
    cpu: u8,
    gpu: Option<u8>,
    hot: Option<u8>,
    mem: u8,
    down: Option<u64>,
    up: Option<u64>,
}
struct Task {
    pid: u32,
    name: String,
    cpu: Option<f32>,
    mem: u64,
}
#[derive(Default)]
struct Data {
    model: String,
    history: VecDeque<Point>,
    history_columns: usize,
    history_eco: bool,
    half_cell: bool,
    cores: Vec<u8>,
    core_history: Vec<VecDeque<u8>>,
    thermal: Thermal,
    gpu_mhz: Option<u32>,
    used: u64,
    total: u64,
    swap: u64,
    procs: Vec<Task>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Graph {
    #[default]
    Mirror,
    Crest,
    Heatmap,
}
impl Graph {
    fn next(self) -> Self {
        match self {
            Self::Mirror => Self::Crest,
            Self::Crest => Self::Heatmap,
            Self::Heatmap => Self::Mirror,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Mirror => "Mirror",
            Self::Crest => "Dracula crest",
            Self::Heatmap => "Core heatmap",
        }
    }
}
#[derive(Default)]
struct View {
    design: usize,
    graph: Graph,
    hide_tasks: bool,
    paused: bool,
    sort_mem: bool,
    scroll: usize,
    filter: String,
    editing: bool,
    eco: bool,
    help: bool,
}
struct Monitor {
    sys: System,
    net: network::Network,
    sensors: mac::Sensors,
    last: Instant,
    processes: Option<processes::Processes>,
    ticks_to_scan: u8,
    ticks_to_clock: u8,
}
impl Monitor {
    fn new() -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        Self {
            sys,
            last: Instant::now(),
            net: network::Network::new(),
            sensors: mac::Sensors::new(),
            processes: None,
            ticks_to_scan: 0,
            ticks_to_clock: 0,
        }
    }
    fn update(&mut self, d: &mut Data, v: &View, show_tasks: bool) {
        // Sensor discovery and the first thermal read fit inside the CPU
        // baseline interval. Wait only for what is left of that interval.
        d.thermal = Thermal {
            battery: d.thermal.battery,
            ..self.sensors.thermal()
        };
        // The battery gauges update only every few seconds. Read them with the GPU clock.
        if self.ticks_to_clock == 0 {
            d.thermal.battery = self.sensors.battery();
        }
        if d.model.is_empty() {
            std::thread::sleep(
                sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(self.last.elapsed()),
            );
        }
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let dt = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = Instant::now();
        let (down, up) = self.net.sample(dt);
        d.total = self.sys.total_memory();
        d.used = self.sys.used_memory();
        d.swap = self.sys.used_swap();
        // IOReport is relatively expensive. Integrate the active clock over four
        // ticks, keeping the much cheaper temperature and utilisation probes live.
        if self.ticks_to_clock == 0 {
            d.gpu_mhz = self.sensors.gpu_mhz();
            // After a pause the first read only establishes a baseline.
            self.ticks_to_clock = if d.history.is_empty() && d.gpu_mhz.is_none() {
                0
            } else {
                3
            };
        } else {
            self.ticks_to_clock -= 1;
        }
        d.cores.clear();
        d.cores
            .extend(self.sys.cpus().iter().map(|c| c.cpu_usage().round() as u8));
        if d.model.is_empty() {
            d.model = self
                .sys
                .cpus()
                .first()
                .map_or("Mac", |c| c.brand())
                .to_string();
        }
        d.history_eco = v.eco;
        d.record(Point {
            cpu: self.sys.global_cpu_usage().round() as u8,
            gpu: self.sensors.gpu(),
            hot: d.thermal.hot,
            mem: (100 * d.used / d.total.max(1)) as u8,
            down,
            up,
        });
        if !show_tasks {
            self.processes = None;
            d.procs.clear();
        } else if self.processes.is_none() || self.ticks_to_scan == 0 {
            // The first scan establishes a baseline. Get a CPU delta on the next tick.
            self.ticks_to_scan = if self.processes.is_none() { 0 } else { 3 };
            self.processes.get_or_insert_default().refresh(&mut d.procs);
            d.sort(v.sort_mem);
        } else {
            self.ticks_to_scan -= 1;
        }
    }
}
impl Data {
    fn keep_width(&mut self, width: u16) {
        // Keep the widest window's history when a split temporarily shrinks.
        self.history_columns = self.history_columns.max(usize::from(width));
    }

    fn record(&mut self, point: Point) {
        // Fill the rightmost Braille cell left to right before shifting the graph.
        // The queue length alone stops tracking the phase once it reaches capacity.
        self.half_cell = self.history.is_empty() || !self.half_cell;
        let columns = self.history_columns.max(120);
        if self.history.len() == 2 * columns {
            self.history.pop_front();
        }
        // One byte per core per Braille column. Finish each pair in place so
        // the heatmap and GPU plot scroll together, even across a view switch.
        let restart = self.history.is_empty() || self.core_history.len() != self.cores.len();
        self.core_history
            .resize_with(self.cores.len(), VecDeque::new);
        for (row, &usage) in self.core_history.iter_mut().zip(&self.cores) {
            if restart {
                row.clear();
            }
            if !self.half_cell
                && let Some(last) = row.back_mut()
            {
                *last = u8::midpoint(*last, usage);
            } else {
                if row.len() == columns {
                    row.pop_front();
                }
                row.push_back(usage);
            }
        }
        self.history.push_back(point);
    }
    fn visible(&self, width: u16) -> impl Iterator<Item = &Point> {
        let dots = (2 * usize::from(width)).saturating_sub(usize::from(self.half_cell));
        self.history.iter().rev().take(dots)
    }

    fn sort(&mut self, mem: bool) {
        self.procs.sort_unstable_by(|a, b| {
            if mem || (a.cpu.is_none() && b.cpu.is_none()) {
                b.mem.cmp(&a.mem)
            } else {
                b.cpu.unwrap_or(-1.).total_cmp(&a.cpu.unwrap_or(-1.))
            }
            .then_with(|| a.pid.cmp(&b.pid))
        });
    }
}

impl View {
    fn interval(&self) -> Duration {
        Duration::from_secs(if self.eco { 2 } else { 1 })
    }
    fn matches(&self, t: &Task) -> bool {
        if self.filter.is_empty() {
            return true;
        }
        let needle = self.filter.as_bytes();
        if needle[0].is_ascii_digit() && t.pid.to_string().contains(&self.filter) {
            return true;
        }
        if t.name.is_ascii() {
            t.name
                .as_bytes()
                .windows(needle.len())
                .any(|s| s.eq_ignore_ascii_case(needle))
        } else {
            t.name.to_lowercase().contains(&self.filter)
        }
    }
    fn task_count(&self, data: &Data) -> usize {
        if self.filter.is_empty() {
            data.procs.len()
        } else {
            data.procs.iter().filter(|t| self.matches(t)).count()
        }
    }
    // Returns true only when the user explicitly quits.
    fn key(&mut self, key: KeyEvent, data: &mut Data, rows: usize) -> bool {
        use KeyCode::*;
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                Char('c') => return true,
                // Some SSH clients send Backspace as ^H instead of DEL.
                Char('h') if self.editing => {
                    self.filter.pop();
                }
                Char('u') if self.editing => self.filter.clear(),
                _ => return false,
            }
            self.scroll = 0;
            return false;
        }
        if self.help {
            self.help = false;
            return key.code == Char('q');
        }
        if self.editing {
            match key.code {
                Esc => {
                    self.filter.clear();
                    self.editing = false;
                }
                Enter => self.editing = false,
                Backspace => {
                    self.filter.pop();
                }
                Char(c) if !c.is_control() && self.filter.len() < 64 => {
                    self.filter.extend(c.to_lowercase())
                }
                _ => {}
            }
            self.scroll = 0;
            return false;
        }
        let last = || self.task_count(data).saturating_sub(rows);
        match key.code {
            Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.scroll = 0;
            }
            Char('q') | Esc => return true,
            Char('?') => self.help = true,
            Char('t') => self.design = (self.design + 1) % 3,
            Char('g') => self.graph = self.graph.next(),
            Char('p') => {
                self.hide_tasks = !self.hide_tasks;
                self.scroll = 0;
            }
            Char('e') => self.eco = !self.eco,
            Char(' ') => self.paused = !self.paused,
            Char('/') => {
                self.hide_tasks = false;
                self.editing = true;
            }
            Char('s') => {
                self.sort_mem = !self.sort_mem;
                data.sort(self.sort_mem);
                self.scroll = 0;
            }
            Up | PageUp => {
                self.scroll =
                    self.scroll
                        .min(last())
                        .saturating_sub(if key.code == Up { 1 } else { rows })
            }
            Down | PageDown => {
                self.scroll = (self.scroll + if key.code == Down { 1 } else { rows }).min(last())
            }
            Home => self.scroll = 0,
            End => self.scroll = last(),
            _ => {}
        }
        false
    }
}

struct RestoreTerminal;

impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

// A multiplexer can close the PTY without sending us SIGHUP. Crossterm 0.29
// retries EOF inside its input loop, so a timeout around event::poll cannot
// interrupt it. Watch for EOF on a separate kqueue without reading any keys.
fn watch_hangup() -> io::Result<()> {
    use mio::{Events, Interest, Poll, Token, unix::SourceFd};

    let mut poll = Poll::new()?;
    poll.registry().register(
        &mut SourceFd(&libc::STDIN_FILENO),
        Token(0),
        Interest::READABLE,
    )?;
    std::thread::Builder::new()
        .name("terminal-hangup".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            let mut events = Events::with_capacity(1);
            loop {
                match poll.poll(&mut events, None) {
                    Ok(()) if events.iter().any(|e| e.is_read_closed()) => std::process::exit(0),
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return,
                }
            }
        })?;
    Ok(())
}

fn run(mut v: View) -> io::Result<()> {
    watch_hangup()?;
    enable_raw_mode()?;
    let _restore = RestoreTerminal;
    // The first diff assumes a blank screen, even if a multiplexer ignores 1049h.
    crossterm::execute!(io::stdout(), EnterAlternateScreen, Clear(ClearType::All))?;
    // The screen flushes after every frame. Batch the small ANSI writes until then.
    let writer = io::BufWriter::with_capacity(32 * 1024, io::stdout());
    let mut screen = output::Screen::new(CrosstermBackend::new(writer))?;
    let mut monitor = Monitor::new();
    let mut d = Data::default();
    monitor.update(&mut d, &v, ui::shows_tasks(screen.area(), &v));
    let mut next = Instant::now() + v.interval();
    loop {
        if !v.paused && Instant::now() >= next {
            // Start a fresh graph after a long pause or a change of timescale.
            let gap = monitor.last.elapsed() > v.interval() * 2;
            if gap {
                monitor.processes = None;
            }
            if d.history_eco != v.eco || gap {
                monitor.sensors.reset_gpu_interval();
                monitor.ticks_to_clock = 0;
                d.history.clear();
            }
            next = Instant::now() + v.interval();
            monitor.update(&mut d, &v, ui::shows_tasks(screen.area(), &v));
        }
        let area = screen.draw(|b| ui::render(b, &d, &v))?;
        d.keep_width(area.width);
        // A split can shrink while a modal is open. Hidden controls must not eat keys.
        v.editing &= ui::full(area);
        v.help &= !ui::tiny(area);
        if !v.paused && !event::poll(next.saturating_duration_since(Instant::now()))? {
            continue;
        }
        // SSH can deliver many keystrokes in one packet. Apply queued keys in order
        // and redraw once, with a bound so a long paste cannot starve sampling.
        for _ in 0..64 {
            let Event::Key(key) = event::read()? else {
                break;
            };
            let was_hidden = v.hide_tasks;
            let interval = v.interval();
            if (key.code == KeyCode::Char('/') && !ui::full(area) && !v.help)
                || (key.code == KeyCode::Char('?') && ui::tiny(area))
            {
                break;
            }
            if v.key(key, &mut d, ui::task_rows(area, &v)) {
                return Ok(());
            }
            if was_hidden && !v.hide_tasks {
                monitor.ticks_to_scan = 0;
            }
            if v.interval() != interval {
                next = monitor.last + v.interval();
            }
            if !event::poll(Duration::ZERO)? {
                break;
            }
        }
    }
}

const HELP: &str = "ptop  ·  Apple Silicon system monitor

Usage: ptop [--graph STYLE] [--quiet | --scope] [--eco] [--no-processes] [--once]

  --graph STYLE    mirror (default), crest or heatmap
  --quiet          Fine traces and fewer borders
  --scope          Expanded temperature history
  --eco            Sample every 2 seconds, processes every 8 seconds
  --no-processes   Skip process scans entirely
  --once           Print a single reading (automatic when piped)
  -h, --help       Show usage
  -V, --version    Show version

Press g to cycle graphs, ? for shortcuts or q to quit.";

fn main() -> io::Result<()> {
    let mut v = View::default();
    let mut once = !io::stdout().is_terminal() || !io::stdin().is_terminal();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--graph" => {
                v.graph = match args.next().as_deref() {
                    Some("mirror") => Graph::Mirror,
                    Some("crest") => Graph::Crest,
                    Some("heatmap") => Graph::Heatmap,
                    _ => {
                        eprintln!("ptop: --graph expects mirror, crest or heatmap");
                        std::process::exit(2);
                    }
                }
            }
            "--once" => once = true,
            "--eco" => v.eco = true,
            "--quiet" if v.design == 0 => v.design = 1,
            "--scope" if v.design == 0 => v.design = 2,
            "--no-processes" => v.hide_tasks = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("ptop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => {
                eprintln!("ptop: invalid or conflicting option {arg:?}. Try ptop --help.");
                std::process::exit(2)
            }
        }
    }
    // A forced SSH PTY with no local terminal may report zero rows and columns.
    if once || matches!(crossterm::terminal::size(), Ok((0, _) | (_, 0))) {
        let mut m = Monitor::new();
        let mut d = Data::default();
        m.update(&mut d, &v, false);
        println!("{}", ui::snapshot(&d));
        return Ok(());
    }
    run(v)
}

#[cfg(test)]
mod tests;
