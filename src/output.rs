//! Compare each frame with the last one, and send the cells that changed.
//!
//! This sends what Ratatui's Terminal would, for less work. Terminal keeps two grids
//! of 48-byte cells and measures Unicode widths on every frame. These views need one
//! packed integer per position, so most unchanged cells cost a single comparison.
use ratatui::{
    Terminal, TerminalOptions, Viewport,
    backend::Backend,
    buffer::{Buffer, Cell, CellWidth},
    layout::Rect,
    style::{Color, Modifier},
};
use std::hash::{DefaultHasher, Hash, Hasher};

const BLANK: u64 = b' ' as u64;
/// Marks a wide character in `shown`. Packed cells leave this bit clear.
const WIDE: u64 = 1 << 63;

pub struct Screen<B: Backend> {
    /// An empty viewport, so no grids. It still restores the cursor on exit.
    terminal: Terminal<B>,
    /// Blank between frames.
    frame: Buffer,
    shown: Vec<u64>,
    /// The colour of each changed cell, then its index.
    changes: Vec<u64>,
}

/// The views use truecolour or the default colour, sometimes in bold, and nothing else.
fn colour(cell: &Cell) -> u32 {
    match cell.fg {
        Color::Rgb(r, g, b) => u32::from_be_bytes([1, r, g, b]),
        _ => 0,
    }
}

// Only fast-path single glyphs. A process name can include a variation
// selector, combining marks or a wide character, even next to a chart.
fn width(cell: &Cell) -> usize {
    let text = cell.symbol();
    match text.len() {
        1 if matches!(text.as_bytes()[0], b' '..=b'~') => 1,
        3 if matches!(
            text.chars().next(),
            Some('\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}')
        ) =>
        {
            1
        } // Box drawing, block elements and Braille.
        _ => usize::from(cell.cell_width()),
    }
}

fn pack(cell: &Cell) -> u64 {
    let symbol = match *cell.symbol().as_bytes() {
        [a] => [a, 0, 0, 0],
        [a, b] => [a, b, 0, 0],
        [a, b, c] => [a, b, c, 0],
        [a, b, c, d] => [a, b, c, d],
        // Joined emoji and stacked accents are longer.
        _ => {
            let mut hasher = DefaultHasher::new();
            cell.hash(&mut hasher);
            return hasher.finish() & !WIDE;
        }
    };
    let bold = u32::from(cell.modifier.contains(Modifier::BOLD)) << 25;
    u64::from(colour(cell) | bold) << 32 | u64::from(u32::from_le_bytes(symbol))
}

impl<B: Backend> Screen<B> {
    pub fn new(backend: B) -> Result<Self, B::Error> {
        let viewport = Viewport::Fixed(Rect::ZERO);
        let terminal = Terminal::with_options(backend, TerminalOptions { viewport })?;
        let frame = Buffer::empty(terminal.size()?.into());
        Ok(Self {
            terminal,
            shown: vec![BLANK; frame.content.len()],
            frame,
            changes: Vec::new(),
        })
    }

    pub fn area(&self) -> Rect {
        self.frame.area
    }

    pub fn draw(&mut self, render: impl FnOnce(&mut Buffer)) -> Result<Rect, B::Error> {
        let area = self.terminal.size()?.into();
        if self.frame.area != area {
            self.terminal.backend_mut().clear()?;
            self.frame = Buffer::empty(area);
            self.shown = vec![BLANK; self.frame.content.len()];
        }
        render(&mut self.frame);
        self.compare();
        let changes = self.changes.iter().map(|&change| {
            let i = change as u32 as usize;
            let (x, y) = self.frame.pos_of(i);
            (x, y, &self.frame.content[i])
        });
        self.terminal.backend_mut().draw(changes)?;
        // compare already cleared every cell the backend didn't need.
        for &change in &self.changes {
            self.frame.content[change as u32 as usize].reset();
        }
        self.terminal.hide_cursor()?;
        self.terminal.backend_mut().flush()?;
        Ok(area)
    }

    fn compare(&mut self) {
        self.changes.clear();
        let mut narrow = true;
        let mut cells = self
            .frame
            .content
            .iter_mut()
            .zip(&mut self.shown)
            .enumerate();
        while let Some((i, (cell, shown))) = cells.next() {
            let packed = pack(cell);
            if packed == *shown {
                // Reset in place while the cell is hot, avoiding a second grid scan.
                cell.reset();
                continue;
            }
            let width = width(cell);
            let packed = if width > 1 { packed | WIDE } else { packed };
            let changed = packed != *shown;
            *shown = packed;
            if changed {
                self.changes.push(u64::from(colour(cell)) << 32 | i as u64);
                narrow &= width == 1;
            } else {
                cell.reset();
            }
            // Skip the cells that a wide character covers. Some terminals leave old
            // text beside emoji with this selector, so erase it as Ratatui does.
            let emoji = changed && width > 1 && cell.symbol().contains('\u{fe0f}');
            for (i, (cell, shown)) in cells.by_ref().take(width.saturating_sub(1)) {
                let packed = pack(cell);
                if emoji && *shown as u32 != packed as u32 {
                    self.changes.push(i as u64);
                } else {
                    cell.reset();
                }
                *shown = packed;
            }
        }
        // A truecolour change costs about 20 bytes, more than moving the cursor
        // across the screen. Keep dense repaints and wide characters in order.
        if narrow && self.changes.len() < 2048 {
            self.changes.sort_unstable();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Data, Graph, Point, View, tests::fixture, ui};
    use ratatui::{
        backend::{ClearType, WindowSize},
        layout::{Position, Size},
        style::Style,
    };
    use std::{cell::RefCell, convert::Infallible, mem, rc::Rc};

    #[derive(Clone, Debug, PartialEq)]
    enum Call {
        Draw(Vec<(u16, u16, Cell)>),
        Clear,
        Cursor(bool),
        Flush,
    }

    /// Records what it is asked to do.
    struct Log {
        size: Size,
        calls: Rc<RefCell<Vec<Call>>>,
    }

    impl Log {
        fn add(&mut self, call: Call) -> Result<(), Infallible> {
            self.calls.borrow_mut().push(call);
            Ok(())
        }
    }

    impl Backend for Log {
        type Error = Infallible;

        fn draw<'a, I>(&mut self, cells: I) -> Result<(), Infallible>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            let cells = cells.map(|(x, y, cell)| (x, y, cell.clone()));
            self.add(Call::Draw(cells.collect()))
        }
        fn clear(&mut self) -> Result<(), Infallible> {
            self.add(Call::Clear)
        }
        fn clear_region(&mut self, _: ClearType) -> Result<(), Infallible> {
            self.add(Call::Clear)
        }
        fn hide_cursor(&mut self) -> Result<(), Infallible> {
            self.add(Call::Cursor(false))
        }
        fn show_cursor(&mut self) -> Result<(), Infallible> {
            self.add(Call::Cursor(true))
        }
        fn flush(&mut self) -> Result<(), Infallible> {
            self.add(Call::Flush)
        }
        fn size(&self) -> Result<Size, Infallible> {
            Ok(self.size)
        }
        fn window_size(&mut self) -> Result<WindowSize, Infallible> {
            unimplemented!()
        }
        fn get_cursor_position(&mut self) -> Result<Position, Infallible> {
            unimplemented!()
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> Result<(), Infallible> {
            unimplemented!()
        }
    }

    /// Checks a screen against Ratatui's own Terminal.
    struct Pair {
        screen: Screen<Log>,
        terminal: Terminal<Log>,
        calls: [Rc<RefCell<Vec<Call>>>; 2],
    }

    impl Pair {
        fn new(width: u16, height: u16) -> Self {
            let calls: [Rc<RefCell<Vec<Call>>>; 2] = Default::default();
            let [ours, theirs] = calls.clone().map(|calls| Log {
                size: Size::new(width, height),
                calls,
            });
            Self {
                screen: Screen::new(ours).unwrap(),
                terminal: Terminal::new(theirs).unwrap(),
                calls,
            }
        }

        fn resize(&mut self, width: u16, height: u16) {
            for terminal in [&mut self.screen.terminal, &mut self.terminal] {
                terminal.backend_mut().size = Size::new(width, height);
            }
        }

        fn draw(&mut self, render: impl Fn(&mut Buffer)) {
            self.screen.draw(&render).unwrap();
            assert!(self.screen.frame.content.iter().all(|c| *c == Cell::EMPTY));
            self.terminal.draw(|f| render(f.buffer_mut())).unwrap();
            let [ours, mut theirs] = self.take_calls();
            // Terminal clears twice when the width shrinks.
            theirs.dedup();
            for call in &mut theirs {
                let Call::Draw(cells) = call else { continue };
                for (_, _, cell) in &*cells {
                    // Comparing cells relies on this.
                    assert!(matches!(cell.fg, Color::Reset | Color::Rgb(..)));
                    assert_eq!(cell.bg, Color::Reset);
                    assert!((cell.modifier - Modifier::BOLD).is_empty());
                }
                if cells.len() < 2048 && cells.iter().all(|(_, _, c)| c.cell_width() == 1) {
                    cells.sort_by_key(|(_, _, cell)| match cell.fg {
                        Color::Rgb(r, g, b) => Some([r, g, b]),
                        _ => None,
                    });
                }
            }
            assert_eq!(ours, theirs);
        }

        fn take_calls(&self) -> [Vec<Call>; 2] {
            self.calls
                .each_ref()
                .map(|calls| mem::take(&mut *calls.borrow_mut()))
        }
    }

    #[test]
    fn chart_widths_agree_with_ratatui() {
        let mut cell = Cell::EMPTY;
        for c in (' '..='~')
            .chain('\u{2500}'..='\u{259f}')
            .chain('\u{2800}'..='\u{28ff}')
        {
            cell.set_char(c);
            assert_eq!(width(&cell), usize::from(cell.cell_width()), "{c}");
        }
    }

    #[test]
    fn views_send_what_ratatui_would() {
        let mut pair = Pair::new(0, 0);
        let views = (0..3).flat_map(|design| {
            let view = |change: fn(&mut View)| {
                let mut view = View {
                    design,
                    ..View::default()
                };
                change(&mut view);
                view
            };
            [
                view(|_| {}),
                view(|v| v.graph = Graph::Crest),
                view(|v| v.graph = Graph::Heatmap),
                view(|v| v.hide_tasks = true),
                view(|v| v.scroll = 5),
                view(|v| v.paused = true),
                view(|v| v.help = true),
                view(|v| {
                    v.editing = true;
                    v.filter = "日本".into();
                }),
            ]
        });
        let mut d: Data = fixture(0);
        // Wide and combined characters, which change row as the CPU order changes.
        for (task, name) in
            d.procs
                .iter_mut()
                .zip(["日本語アプリ", "👩‍💻 a", "é̂ b", "❤️ c", "Éditeur"])
        {
            task.name = name.into();
        }
        let mut n = 0_u32;
        for view in views {
            for (width, height) in [(137, 52), (76, 22), (100, 30), (32, 8), (1, 1), (0, 0)] {
                pair.resize(width, height);
                for _ in 0..4 {
                    n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                    let byte = (n >> 24) as u8;
                    d.thermal.pressure = usize::from(byte % 5);
                    d.thermal.hot = (byte > 30).then_some(40 + byte % 70);
                    d.record(Point {
                        cpu: byte % 101,
                        gpu: d.thermal.hot,
                        hot: d.thermal.hot,
                        mem: byte / 3,
                        down: Some(u64::from(n)),
                        up: None,
                    });
                    let count = d.procs.len();
                    d.procs[n as usize % count.min(8)].cpu = Some(f32::from(byte));
                    d.sort(false);
                    pair.draw(|b| ui::render(b, &d, &view));
                }
            }
        }
    }

    #[test]
    fn cells_are_sent_in_the_same_order() {
        // A full repaint, then sparse changes and erasures.
        let mut pair = Pair::new(80, 30);
        for stride in [1, 9, 3, 11, 2400] {
            pair.draw(|b| {
                for (i, cell) in b.content.iter_mut().enumerate().step_by(stride) {
                    cell.set_char('⣶')
                        .set_fg(Color::Rgb((i % 3) as u8, 80, 215));
                }
            });
        }
        let mut pair = Pair::new(6, 2);
        let plain = Style::new();
        let black = plain.fg(Color::Rgb(0, 0, 0));
        let red = plain.fg(Color::Rgb(255, 0, 0));
        // The space is styled too. On the first frame it can erase older text.
        for style in [red, red.bold(), plain.bold(), plain, black] {
            pair.draw(|b| b.set_string(0, 0, "a 👩‍💻", style));
        }
        // Narrow text, like the help, can start on the right half of a wide character.
        const TEXTS: [&str; 12] = [
            "",
            "a",
            "abcdef",
            "猫a",
            "a猫",
            "猫猫猫",
            "👩‍💻a",
            "👨‍🚀a",
            "é̂a",
            "ê̆a",
            "❤️xy",
            "a❤️❤️",
        ];
        let mut n = 0_u32;
        let mut random = |below: usize| {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            (n >> 16) as usize % below
        };
        let mut row = [("", 0, plain, 6); 2];
        for _ in 0..4000 {
            row[random(2)] = (
                TEXTS[random(12)],
                random(3) as u16,
                [plain, black, red, red.bold()][random(4)],
                random(9) as u16,
            );
            pair.draw(|b| {
                for (y, (text, x, style, overlay)) in (0..).zip(row) {
                    b.set_stringn(x, y, text, 6 - usize::from(x), style);
                    if overlay < 6 {
                        b.set_stringn(overlay, y, "│o", 6 - usize::from(overlay), plain);
                    }
                }
            });
        }
    }

    #[test]
    fn exit_restores_only_a_cursor_that_was_hidden() {
        for frames in 0..2 {
            let mut pair = Pair::new(9, 2);
            for _ in 0..frames {
                pair.draw(|b| b.set_string(0, 0, "a", Style::new()));
            }
            let calls = pair.calls.clone();
            drop(pair);
            let shown = vec![Call::Cursor(true); frames];
            assert!(calls.iter().all(|calls| *calls.borrow() == shown));
        }
    }
}
