//! Keep Ratatui's cell diff and Crossterm's terminal handling. A truecolour
//! change costs about 20 bytes, more than moving the cursor across the screen.
use ratatui::{
    backend::{Backend, ClearType, WindowSize},
    buffer::{Cell, CellWidth},
    layout::{Position, Size},
    style::Color,
};

pub struct Grouped<B>(pub B);

impl<B: Backend> Backend for Grouped<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, mut changes: I) -> Result<(), B::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        // Preserve the original order for dense repaints and wide glyphs.
        // Only independently addressable cells can be safely reordered.
        const LIMIT: usize = 2048;
        let mut batch: Vec<_> = changes.by_ref().take(LIMIT).collect();
        if batch.len() < LIMIT && batch.iter().all(|(_, _, c)| c.cell_width() == 1) {
            // Stable sorting keeps adjacent runs of the same colour together.
            batch.sort_by_key(|(_, _, c)| match c.fg {
                Color::Rgb(r, g, b) => [r, g, b],
                _ => [0; 3],
            });
        }
        self.0.draw(batch.into_iter().chain(changes))
    }

    fn clear(&mut self) -> Result<(), B::Error> {
        self.0.clear()
    }
    fn clear_region(&mut self, kind: ClearType) -> Result<(), B::Error> {
        self.0.clear_region(kind)
    }
    fn hide_cursor(&mut self) -> Result<(), B::Error> {
        self.0.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), B::Error> {
        self.0.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<Position, B::Error> {
        self.0.get_cursor_position()
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, pos: P) -> Result<(), B::Error> {
        self.0.set_cursor_position(pos)
    }
    fn size(&self) -> Result<Size, B::Error> {
        self.0.size()
    }
    fn window_size(&mut self) -> Result<WindowSize, B::Error> {
        self.0.window_size()
    }
    fn flush(&mut self) -> Result<(), B::Error> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::{CrosstermBackend, TestBackend};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    #[test]
    fn sparse_frames_match_including_erased_cells() {
        let mut plain = TestBackend::new(80, 30);
        let mut grouped = Grouped(TestBackend::new(80, 30));
        let mut old = Buffer::empty(Rect::new(0, 0, 80, 30));
        // A full repaint followed by sparse changes and erasures.
        for stride in [1, 9, 3, 11] {
            let mut next = Buffer::empty(old.area);
            for (i, cell) in next.content.iter_mut().enumerate().step_by(stride) {
                cell.set_char('⣶')
                    .set_fg(Color::Rgb((i % 3) as u8, 80, 215));
            }
            plain.draw(old.diff_iter(&next)).unwrap();
            grouped.draw(old.diff_iter(&next)).unwrap();
            assert_eq!(plain.buffer(), grouped.0.buffer());
            old = next;
        }
    }

    #[test]
    fn wide_characters_keep_the_original_cursor_order() {
        let mut old = Buffer::empty(Rect::new(0, 0, 24, 1));
        old.set_string(0, 0, "abcdef", Color::Reset);
        let mut next = Buffer::empty(old.area);
        next.set_string(0, 0, "猫", Color::Rgb(255, 90, 90));
        next.set_string(2, 0, "a", Color::Rgb(20, 50, 90));
        let mut plain = Vec::new();
        let mut grouped = Vec::new();
        CrosstermBackend::new(&mut plain)
            .draw(old.diff_iter(&next))
            .unwrap();
        Grouped(CrosstermBackend::new(&mut grouped))
            .draw(old.diff_iter(&next))
            .unwrap();
        assert_eq!(plain, grouped);
    }
}
