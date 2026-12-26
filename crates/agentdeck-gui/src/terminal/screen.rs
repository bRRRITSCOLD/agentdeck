//! One attached pane's terminal model: a `Term` the daemon's snapshot and live bytes are fed
//! into (spec §5), and the [`Frame`] it reads as, which the renderer paints.
//!
//! Replies the `Term` generates (DA, cursor position, colour queries) are dropped: only the
//! daemon's `Term` answers queries. What a program copies with OSC 52 is kept for the view to
//! put on the clipboard ([`Screen::take_copies`]); a program reading the clipboard is refused.
//! The working directory the shell last reported with OSC 7, which `alacritty_terminal`
//! ignores, is kept for resolving file paths ([`Screen::reported_cwd`]).

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::rc::Rc;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{ClipboardType, Config, Osc52, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use gpui::Hsla;

use super::input::{MouseProtocol, Tracking};
use super::link::{Link, trim_url};
use super::palette::{Palette, dim};
use super::path::{self, PathLink};

/// A terminal's size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
}

/// How a run of cells is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The text colour.
    pub color: Hsla,
    /// SGR 1.
    pub bold: bool,
    /// SGR 3.
    pub italic: bool,
    /// Any underline style.
    pub underline: bool,
    /// SGR 9.
    pub strikethrough: bool,
}

/// Neighbouring cells on one line drawn alike.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// The first cell's column.
    pub col: usize,
    /// How many cells it covers: one per character, two for a wide one.
    pub cells: usize,
    /// The characters, combining marks included.
    pub text: String,
    /// How they are drawn.
    pub style: Style,
}

/// Neighbouring cells on one line sharing a background other than the palette's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Background {
    /// The first cell's column.
    pub col: usize,
    /// How many cells it covers.
    pub cells: usize,
    /// Its colour.
    pub color: Hsla,
}

/// One visible line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameLine {
    /// Backgrounds, painted first.
    pub backgrounds: Vec<Background>,
    /// Text over them. Blank cells with nothing to draw make no run.
    pub runs: Vec<Run>,
}

/// A cursor drawn over its cell. A filled block isn't one: it is the cell's background,
/// with the cell's text in the palette background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cursor {
    /// The visible line.
    pub line: usize,
    /// The column.
    pub col: usize,
    /// One, or two over a wide character.
    pub cells: usize,
    /// `Beam`, `Underline` or `HollowBlock`.
    pub shape: CursorShape,
    /// Its colour.
    pub color: Hsla,
}

/// Text an input method is composing, drawn underlined over the cells from the cursor on.
#[derive(Debug, Clone, PartialEq)]
pub struct Preedit {
    /// The visible line.
    pub line: usize,
    /// The column it starts at.
    pub col: usize,
    pub text: String,
    pub color: Hsla,
    /// What it covers the cells with.
    pub background: Hsla,
}

/// What a terminal shows now, ready to paint.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The visible lines, top to bottom.
    pub lines: Vec<FrameLine>,
    /// How many of the lines are in use: down to the last that holds anything or the cursor,
    /// or all of them while the scrollback shows, so a line scrolled past moves nothing else.
    pub rows: usize,
    /// A cursor to draw over its cell; `None` when hidden, scrolled away or a filled block.
    pub cursor: Option<Cursor>,
    /// What an input method is composing, if anything.
    pub preedit: Option<Preedit>,
}

/// A spot under the pointer: a visible cell, and which half of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// The visible line, from the top.
    pub line: usize,
    /// The column.
    pub col: usize,
    /// The cell's left or right half.
    pub side: Side,
}

/// What a press selects, by its click count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// One click: the cells dragged across.
    Cells,
    /// A double click: whole words.
    Words,
    /// A triple click: whole lines.
    Lines,
}

impl SelectionKind {
    /// The kind a press of `clicks` starts.
    pub fn from_clicks(clicks: usize) -> Self {
        match clicks {
            0 | 1 => SelectionKind::Cells,
            2 => SelectionKind::Words,
            _ => SelectionKind::Lines,
        }
    }
}

/// Text a program copied with OSC 52 (`ESC ] 52 ; c|p ; base64`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Copied {
    /// For the clipboard.
    Clipboard(String),
    /// For the primary selection, which a middle click pastes.
    Primary(String),
}

/// Keeps what the `Term` reports a program copied; drops its other events.
#[derive(Clone, Default)]
struct Copies(Rc<RefCell<Vec<Copied>>>);

impl EventListener for Copies {
    fn send_event(&self, event: Event) {
        if let Event::ClipboardStore(kind, text) = event {
            self.0.borrow_mut().push(match kind {
                ClipboardType::Clipboard => Copied::Clipboard(text),
                ClipboardType::Selection => Copied::Primary(text),
            });
        }
    }
}

/// A URL in the text, after Alacritty's own hint: `http://` or `https://`, then anything but
/// controls, spaces, quotes and the brackets that usually close around a URL. Lowercase only,
/// so the search ignores case.
const URL: &str = r#"https?://[^\x00-\x1f\x7f-\x9f<>"\s{|}\\^⟨⟩`]+"#;

/// A run of text that may be a file path: anything but controls, spaces, quotes and brackets.
/// [`path::parse`] decides whether it is one.
const PATH: &str = r#"[^\x00-\x1f\x7f-\x9f\s<>"'`()\[\]{}|]+"#;

/// A terminal model, fed by the daemon.
pub struct Screen {
    term: Term<Copies>,
    parser: Processor,
    copies: Copies,
    /// Finds [`URL`]s; searching needs it mutably.
    urls: RefCell<RegexSearch>,
    /// Finds [`PATH`]s.
    paths: RefCell<RegexSearch>,
    /// Reads OSC 7 out of the same bytes.
    osc: alacritty_terminal::vte::Parser,
    cwd: ReportedCwd,
}

/// The URI of the last OSC 7 (`ESC ] 7 ; file://host/path ST`).
#[derive(Default)]
struct ReportedCwd(Option<String>);

impl alacritty_terminal::vte::Perform for ReportedCwd {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if let [b"7", uri @ ..] = params
            && !uri.is_empty()
        {
            // A `;` in the URI splits it into more params.
            self.0 = String::from_utf8(uri.join(&b';')).ok();
        }
    }
}

impl Screen {
    /// A blank terminal of `size`.
    pub fn new(size: GridSize) -> Self {
        let copies = Copies::default();
        // Copying only: a program that could read the clipboard could read what you copied
        // anywhere else.
        let config = Config {
            osc52: Osc52::OnlyCopy,
            ..Config::default()
        };
        Screen {
            term: Term::new(config, &term_size(size), copies.clone()),
            parser: Processor::new(),
            copies,
            urls: RefCell::new(RegexSearch::new(URL).expect("the URL pattern is valid")),
            paths: RefCell::new(RegexSearch::new(PATH).expect("the path pattern is valid")),
            osc: alacritty_terminal::vte::Parser::new(),
            cwd: ReportedCwd::default(),
        }
    }

    /// Feeds bytes from the daemon: a snapshot or live output.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.osc.advance(&mut self.cwd, bytes);
    }

    /// The `file://` URI of the working directory the shell last reported with OSC 7; `None`
    /// until it reports one. The daemon ends each attach snapshot with the shell's last OSC 7,
    /// so a fresh screen has it from the attach on.
    pub fn reported_cwd(&self) -> Option<&str> {
        self.cwd.0.as_deref()
    }

    /// What programs copied since the last call, oldest first.
    pub fn take_copies(&mut self) -> Vec<Copied> {
        std::mem::take(&mut *self.copies.0.borrow_mut())
    }

    /// Its size now.
    pub fn size(&self) -> GridSize {
        GridSize {
            cols: self.term.columns() as u16,
            rows: self.term.screen_lines() as u16,
        }
    }

    /// Resizes it; the view stays at the bottom.
    pub fn resize(&mut self, size: GridSize) {
        if size != self.size() {
            self.term.resize(term_size(size));
        }
    }

    /// Whether the cursor keys send application sequences (DECCKM).
    pub fn app_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    /// Whether the alternate screen, which has no scrollback, is showing.
    pub fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Whether the program asked for bracketed paste (DECSET 2004).
    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// How the program asked to hear of the mouse (DECSET 1000 / 1002 / 1003, and 1006 for
    /// SGR); `None` when it didn't.
    pub fn mouse_protocol(&self) -> Option<MouseProtocol> {
        let mode = self.term.mode();
        let tracking = if mode.contains(TermMode::MOUSE_MOTION) {
            Tracking::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            Tracking::Drags
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            Tracking::Clicks
        } else {
            return None;
        };
        Some(MouseProtocol {
            tracking,
            sgr: mode.contains(TermMode::SGR_MOUSE),
        })
    }

    /// Whether the wheel sends arrow keys: on the alternate screen, unless the program
    /// turned that off (DECSET 1007, on by default).
    pub fn alternate_scroll(&self) -> bool {
        self.term
            .mode()
            .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
    }

    /// Starts a selection of `kind` at `at`, replacing any other.
    pub fn select(&mut self, kind: SelectionKind, at: Hit) {
        let ty = match kind {
            SelectionKind::Cells => SelectionType::Simple,
            SelectionKind::Words => SelectionType::Semantic,
            SelectionKind::Lines => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(ty, self.point(at), at.side));
    }

    /// Moves the selection's moving end to `to`; nothing without a selection.
    pub fn extend_selection(&mut self, to: Hit) {
        let point = self.point(to);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, to.side);
        }
    }

    /// Drops the selection, if any.
    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Whether there is a selection to extend.
    pub fn has_selection(&self) -> bool {
        self.term.selection.is_some()
    }

    /// The selected text; `None` when nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// The grid point a visible cell shows, scrollback included.
    fn point(&self, at: Hit) -> Point {
        let offset = self.term.grid().display_offset();
        viewport_to_point(offset, Point::new(at.line, Column(at.col)))
    }

    /// The link under the visible cell `at`: an OSC 8 hyperlink, else an `http(s)://` URL in the
    /// text, which may soft-wrap across lines; `None` off a link.
    pub fn link_at(&self, at: Hit) -> Option<Link> {
        let point = self.point(at);
        self.hyperlink_at(point).or_else(|| self.url_at(point))
    }

    /// The OSC 8 hyperlink at `point`, over every neighbouring cell carrying it.
    fn hyperlink_at(&self, point: Point) -> Option<Link> {
        let grid = self.term.grid();
        let link = grid[point].hyperlink()?;
        let carries = |p: Point| grid[p].hyperlink().as_ref() == Some(&link);
        let (mut start, mut end) = (point, point);
        loop {
            let before = start.sub(&self.term, Boundary::Grid, 1);
            if before == start || !carries(before) {
                break;
            }
            start = before;
        }
        loop {
            let after = end.add(&self.term, Boundary::Grid, 1);
            if after == end || !carries(after) {
                break;
            }
            end = after;
        }
        Some(Link {
            uri: link.uri().to_owned(),
            cells: start..=end,
        })
    }

    /// The URL in the text at `point`, searched for across the soft wraps of its line, without
    /// the punctuation that ends a sentence around it.
    fn url_at(&self, point: Point) -> Option<Link> {
        let start = self.term.line_search_left(point);
        let end = self.term.line_search_right(point);
        let mut urls = self.urls.borrow_mut();
        let found = RegexIter::new(start, end, Direction::Right, &self.term, &mut urls)
            .find(|found| found.contains(&point))?;
        let text = self.term.bounds_to_string(*found.start(), *found.end());
        let uri = trim_url(&text);
        // What trimming drops is ASCII, a cell a character.
        let dropped = text.chars().count() - uri.chars().count();
        let end = found.end().sub(&self.term, Boundary::Grid, dropped);
        (point <= end).then(|| Link {
            uri: uri.to_owned(),
            cells: *found.start()..=end,
        })
    }

    /// The file path in the text under the visible cell `at`, searched for across the soft
    /// wraps of its line, with its `:line:col`; `None` off one. Whether the file exists is the
    /// caller's to check.
    pub fn path_at(&self, at: Hit) -> Option<PathLink> {
        let point = self.point(at);
        let start = self.term.line_search_left(point);
        let end = self.term.line_search_right(point);
        let mut paths = self.paths.borrow_mut();
        let found = RegexIter::new(start, end, Direction::Right, &self.term, &mut paths)
            .find(|found| found.contains(&point))?;
        let text = self.term.bounds_to_string(*found.start(), *found.end());
        let path = path::parse(&text)?;
        let dropped = text.chars().count() - path.len;
        let end = found.end().sub(&self.term, Boundary::Grid, dropped);
        (point <= end).then(|| PathLink {
            path,
            cells: *found.start()..=end,
        })
    }

    /// Scrolls the view `lines` into the scrollback (positive) or back towards the bottom.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// Scrolls the view back to the bottom, where output appears.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// The visible cell the cursor is in, drawn or hidden; `None` once scrolled away from it.
    pub fn cursor_cell(&self) -> Option<(usize, usize)> {
        let grid = self.term.grid();
        let point = grid.cursor.point;
        let line = point.line.0 + grid.display_offset() as i32;
        let visible = usize::try_from(line)
            .ok()
            .filter(|&line| line < self.term.screen_lines())?;
        Some((visible, point.column.0))
    }

    /// `text` an input method is composing, placed at the cursor in `palette`; `None` for no
    /// text, or once scrolled away from the cursor.
    pub fn preedit(&self, text: &str, palette: &Palette) -> Option<Preedit> {
        if text.is_empty() {
            return None;
        }
        let (line, col) = self.cursor_cell()?;
        Some(Preedit {
            line,
            col,
            text: text.to_owned(),
            color: palette.foreground,
            background: palette.background,
        })
    }

    /// What it shows now, in `palette`; a `focused` terminal draws its cursor filled, and the
    /// `link`ed cells are underlined.
    pub fn frame(
        &self,
        palette: &Palette,
        focused: bool,
        link: Option<&RangeInclusive<Point>>,
    ) -> Frame {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let mut lines = vec![FrameLine::default(); self.term.screen_lines()];

        let cursor_shape = match content.cursor.shape {
            CursorShape::Block if !focused => CursorShape::HollowBlock,
            shape => shape,
        };
        let cursor_line = content.cursor.point.line.0 + offset;
        let cursor_at = (cursor_shape != CursorShape::Hidden && cursor_line >= 0)
            .then_some((cursor_line as usize, content.cursor.point.column.0));
        let mut cursor = None;

        let mut builder = LineBuilder::default();
        let mut current = None;
        for indexed in content.display_iter {
            let Point { line, column } = indexed.point;
            let visible = (line.0 + offset) as usize;
            if current != Some(visible) {
                if let Some(done) = current {
                    lines[done] = builder.finish();
                }
                current = Some(visible);
            }
            let cell: &Cell = indexed.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let cells = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let (mut fg, mut bg) = colors(cell, palette, content.colors);
            if content.selection.is_some_and(|s| s.contains(indexed.point)) {
                (fg, bg) = (palette.selection_foreground, palette.selection);
            }
            if cursor_at == Some((visible, column.0)) {
                if cursor_shape == CursorShape::Block {
                    (fg, bg) = (palette.background, palette.foreground);
                } else {
                    cursor = Some(Cursor {
                        line: visible,
                        col: column.0,
                        cells,
                        shape: cursor_shape,
                        color: palette.foreground,
                    });
                }
            }
            let linked = link.is_some_and(|cells| cells.contains(&indexed.point));
            builder.push(
                column.0,
                cells,
                cell,
                style(cell, fg, linked),
                bg,
                palette.background,
            );
        }
        if let Some(done) = current {
            lines[done] = builder.finish();
        }
        let rows = match offset {
            0 => {
                let last = lines.iter().rposition(|line| *line != FrameLine::default());
                let cursor = cursor_at.map(|(line, _)| line);
                last.max(cursor).map_or(0, |line| line + 1)
            }
            _ => lines.len(),
        };
        Frame {
            lines,
            rows,
            cursor,
            preedit: None,
        }
    }

    /// The visible text, one string per line with trailing blanks trimmed.
    #[cfg(test)]
    pub fn text(&self) -> Vec<String> {
        use alacritty_terminal::index::{Column, Line};

        let grid = self.term.grid();
        (0..self.term.screen_lines() as i32)
            .map(|line| {
                let row = &grid[Line(line - grid.display_offset() as i32)];
                let text: String = (0..self.term.columns())
                    .map(|col| &row[Column(col)])
                    .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
                    .map(|cell| cell.c)
                    .collect();
                text.trim_end().to_owned()
            })
            .collect()
    }
}

fn term_size(size: GridSize) -> TermSize {
    TermSize::new(usize::from(size.cols.max(1)), usize::from(size.rows.max(1)))
}

/// A cell's text and background colours after `INVERSE`, `DIM` and `HIDDEN`.
fn colors(
    cell: &Cell,
    palette: &Palette,
    set: &alacritty_terminal::term::color::Colors,
) -> (Hsla, Hsla) {
    let mut fg = palette.resolve(cell.fg, set);
    let mut bg = palette.resolve(cell.bg, set);
    if cell.flags.contains(Flags::INVERSE) {
        (fg, bg) = (bg, fg);
    }
    if cell.flags.contains(Flags::DIM) {
        fg = dim(fg);
    }
    if cell.flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    (fg, bg)
}

/// How a cell's text is drawn in `fg`; a `linked` cell, under a hovered link, is underlined.
fn style(cell: &Cell, fg: Hsla, linked: bool) -> Style {
    Style {
        color: fg,
        bold: cell.flags.contains(Flags::BOLD),
        italic: cell.flags.contains(Flags::ITALIC),
        underline: linked || cell.flags.intersects(Flags::ALL_UNDERLINES),
        strikethrough: cell.flags.contains(Flags::STRIKEOUT),
    }
}

/// Gathers one line's cells into runs and backgrounds.
#[derive(Default)]
struct LineBuilder {
    line: FrameLine,
}

impl LineBuilder {
    fn push(&mut self, col: usize, cells: usize, cell: &Cell, style: Style, bg: Hsla, base: Hsla) {
        if bg != base {
            match self.line.backgrounds.last_mut() {
                Some(last) if last.color == bg && last.col + last.cells == col => {
                    last.cells += cells;
                }
                _ => self.line.backgrounds.push(Background {
                    col,
                    cells,
                    color: bg,
                }),
            }
        }

        let blank = cell.c == ' ' || cell.c == '\0' || cell.c == '\t';
        if blank && !style.underline && !style.strikethrough {
            return;
        }
        let mut text = String::new();
        text.push(if blank { ' ' } else { cell.c });
        text.extend(cell.zerowidth().into_iter().flatten());

        // A wide character is a run of its own, so the renderer can give it two cells; so
        // is whatever follows one.
        let extends = |last: &Run| {
            last.style == style && last.col + last.cells == col && cells == 1 && {
                let wide = last.text.chars().count() == 1 && last.cells == 2;
                !wide
            }
        };
        match self.line.runs.last_mut() {
            Some(last) if extends(last) => {
                last.cells += 1;
                last.text.push_str(&text);
            }
            _ => self.line.runs.push(Run {
                col,
                cells,
                text,
                style,
            }),
        }
    }

    fn finish(&mut self) -> FrameLine {
        std::mem::take(&mut self.line)
    }
}

#[cfg(test)]
mod tests {
    use brrritscold_core_gpui::Mode;

    use super::*;

    const SIZE: GridSize = GridSize { cols: 20, rows: 4 };

    fn screen(bytes: &[u8]) -> Screen {
        let mut screen = Screen::new(SIZE);
        screen.feed(bytes);
        screen
    }

    fn palette() -> Palette {
        Palette::new(Mode::Dark)
    }

    fn frame(bytes: &[u8]) -> Frame {
        screen(bytes).frame(&palette(), true, None)
    }

    fn red() -> Hsla {
        gpui::rgb(0xf87171).into()
    }

    mod feed {
        use super::*;

        #[test]
        fn should_show_what_was_written() {
            assert_eq!(screen(b"hello\r\nworld").text(), ["hello", "world", "", ""]);
        }

        #[test]
        fn should_start_over_on_a_full_reset() {
            assert_eq!(screen(b"old\x1bcnew").text(), ["new", "", "", ""]);
        }
    }

    mod copies {
        use super::*;

        #[test]
        fn should_take_what_a_program_copies_to_the_clipboard() {
            let mut screen = screen(b"\x1b]52;c;aGVsbG8=\x07");

            assert_eq!(screen.take_copies(), [Copied::Clipboard("hello".into())]);
        }

        #[test]
        fn should_take_a_copy_to_the_primary_selection() {
            let mut screen = screen(b"\x1b]52;p;aGVsbG8=\x1b\\");

            assert_eq!(screen.take_copies(), [Copied::Primary("hello".into())]);
        }

        #[test]
        fn should_give_each_copy_once() {
            let mut screen = screen(b"\x1b]52;c;aGVsbG8=\x07");
            screen.take_copies();

            assert_eq!(screen.take_copies(), []);
        }

        #[test]
        fn should_refuse_a_program_reading_the_clipboard() {
            let mut screen = screen(b"\x1b]52;c;?\x07");

            assert_eq!(screen.take_copies(), []);
        }
    }

    mod resize {
        use super::*;

        #[test]
        fn should_take_the_new_size() {
            let mut screen = screen(b"");
            let size = GridSize { cols: 80, rows: 24 };

            screen.resize(size);

            assert_eq!(screen.size(), size);
        }
    }

    mod scroll {
        use super::*;

        #[test]
        fn should_show_the_scrollback_and_come_back() {
            let mut screen = screen(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");

            screen.scroll(2);
            assert_eq!(screen.text(), ["1", "2", "3", "4"]);

            screen.scroll_to_bottom();
            assert_eq!(screen.text(), ["3", "4", "5", "6"]);
        }
    }

    mod select {
        use super::*;

        fn hit(line: usize, col: usize, side: Side) -> Hit {
            Hit { line, col, side }
        }

        fn selected(bytes: &[u8], kind: SelectionKind, from: Hit, to: Hit) -> Option<String> {
            let mut screen = screen(bytes);
            screen.select(kind, from);
            screen.extend_selection(to);
            screen.selected_text()
        }

        #[test]
        fn should_select_the_cells_dragged_across() {
            let text = selected(
                b"hello world",
                SelectionKind::Cells,
                hit(0, 0, Side::Left),
                hit(0, 4, Side::Right),
            );

            assert_eq!(text.as_deref(), Some("hello"));
        }

        #[test]
        fn should_select_backwards_too() {
            let text = selected(
                b"hello world",
                SelectionKind::Cells,
                hit(0, 10, Side::Right),
                hit(0, 6, Side::Left),
            );

            assert_eq!(text.as_deref(), Some("world"));
        }

        #[test]
        fn should_join_lines_with_a_newline() {
            let text = selected(
                b"one\r\ntwo",
                SelectionKind::Cells,
                hit(0, 0, Side::Left),
                hit(1, 2, Side::Right),
            );

            assert_eq!(text.as_deref(), Some("one\ntwo"));
        }

        #[test]
        fn should_select_nothing_for_a_click_without_a_drag() {
            let at = hit(0, 1, Side::Left);

            assert_eq!(selected(b"hello", SelectionKind::Cells, at, at), None);
        }

        #[test]
        fn should_select_whole_words() {
            let at = hit(0, 8, Side::Left);

            let text = selected(b"cd ~/src/app && ls", SelectionKind::Words, at, at);

            assert_eq!(text.as_deref(), Some("~/src/app"));
        }

        #[test]
        fn should_select_whole_lines() {
            let text = selected(
                b"one\r\ntwo\r\nthree",
                SelectionKind::Lines,
                hit(0, 2, Side::Left),
                hit(1, 0, Side::Left),
            );

            assert_eq!(text.as_deref(), Some("one\ntwo\n"));
        }

        #[test]
        fn should_select_what_the_scrollback_shows() {
            let mut screen = screen(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
            screen.scroll(2);

            screen.select(SelectionKind::Lines, hit(0, 0, Side::Left));

            assert_eq!(screen.selected_text().as_deref(), Some("1\n"));
        }

        #[test]
        fn should_extend_nothing_without_a_selection() {
            let mut screen = screen(b"hello");

            screen.extend_selection(hit(0, 4, Side::Right));

            assert!(!screen.has_selection());
            assert_eq!(screen.selected_text(), None);
        }

        #[test]
        fn should_drop_the_selection_when_the_screen_is_cleared() {
            let mut screen = screen(b"hello");
            screen.select(SelectionKind::Lines, hit(0, 0, Side::Left));

            screen.feed(b"\x1b[H\x1b[2J");

            assert_eq!(screen.selected_text(), None);
        }

        #[test]
        fn should_keep_the_selection_on_its_text_as_output_scrolls_it() {
            let mut screen = screen(b"1\r\n2\r\n3\r\n4");
            screen.select(SelectionKind::Lines, hit(0, 0, Side::Left));

            screen.feed(b"\r\n5");

            assert_eq!(screen.selected_text().as_deref(), Some("1\n"));
        }
    }

    mod link_at {
        use alacritty_terminal::index::Line;

        use super::*;

        fn at(line: usize, col: usize) -> Hit {
            Hit {
                line,
                col,
                side: Side::Left,
            }
        }

        fn cells(from: (i32, usize), to: (i32, usize)) -> std::ops::RangeInclusive<Point> {
            Point::new(Line(from.0), Column(from.1))..=Point::new(Line(to.0), Column(to.1))
        }

        #[test]
        fn should_find_an_osc_8_link_and_its_cells() {
            let screen = screen(b"ab \x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ c");

            assert_eq!(
                screen.link_at(at(0, 4)),
                Some(Link {
                    uri: "https://example.com".into(),
                    cells: cells((0, 3), (0, 6)),
                })
            );
        }

        #[test]
        fn should_find_a_link_as_the_daemons_snapshot_writes_it() {
            let screen = screen(b"\x1b]8;id=7_alacritty;https://example.com\x1b\\ab\x1b]8;;\x1b\\");

            assert_eq!(
                screen.link_at(at(0, 1)).map(|l| l.uri).as_deref(),
                Some("https://example.com")
            );
        }

        #[test]
        fn should_find_a_url_in_the_text() {
            let screen = screen(b"see https://a.io/x");

            assert_eq!(
                screen.link_at(at(0, 6)),
                Some(Link {
                    uri: "https://a.io/x".into(),
                    cells: cells((0, 4), (0, 17)),
                })
            );
        }

        #[test]
        fn should_join_a_url_that_soft_wraps() {
            let screen = screen(b"go https://example.com/a/long/path now");

            let link = screen.link_at(at(1, 2)).expect("a link");

            assert_eq!(link.uri, "https://example.com/a/long/path");
            assert_eq!(link.cells, cells((0, 3), (1, 13)));
        }

        #[test]
        fn should_leave_trailing_punctuation_out() {
            let screen = screen(b"(at https://a.io/x).");

            let link = screen.link_at(at(0, 8)).expect("a link");

            assert_eq!(link.uri, "https://a.io/x");
            assert_eq!(link.cells, cells((0, 4), (0, 17)));
            assert_eq!(screen.link_at(at(0, 18)), None);
        }

        #[test]
        fn should_find_nothing_off_a_link() {
            let screen = screen(b"hello https://a.io");

            assert_eq!(screen.link_at(at(0, 1)), None);
            assert_eq!(screen.link_at(at(1, 1)), None);
        }

        #[test]
        fn should_prefer_an_osc_8_link_over_the_url_it_shows() {
            let screen = screen(b"\x1b]8;;https://b.io\x1b\\https://a.io\x1b]8;;\x1b\\");

            assert_eq!(
                screen.link_at(at(0, 2)).map(|l| l.uri).as_deref(),
                Some("https://b.io")
            );
        }

        #[test]
        fn should_find_a_link_the_scrollback_shows() {
            let mut screen = screen(b"https://a.io\r\n2\r\n3\r\n4\r\n5");
            screen.scroll(1);

            assert_eq!(
                screen.link_at(at(0, 0)).map(|l| l.uri).as_deref(),
                Some("https://a.io")
            );
        }
    }

    mod path_at {
        use alacritty_terminal::index::Line;

        use super::*;

        fn at(line: usize, col: usize) -> Hit {
            Hit {
                line,
                col,
                side: Side::Left,
            }
        }

        fn cells(from: (i32, usize), to: (i32, usize)) -> std::ops::RangeInclusive<Point> {
            Point::new(Line(from.0), Column(from.1))..=Point::new(Line(to.0), Column(to.1))
        }

        #[test]
        fn should_find_a_path_with_its_line_and_column_and_cells() {
            let screen = screen(b"--> src/main.rs:42:7");

            let found = screen.path_at(at(0, 6)).expect("a path");

            assert_eq!(found.path.path, "src/main.rs");
            assert_eq!((found.path.line, found.path.col), (Some(42), Some(7)));
            assert_eq!(found.cells, cells((0, 4), (0, 19)));
        }

        #[test]
        fn should_leave_out_brackets_quotes_and_trailing_punctuation() {
            let screen = screen(b"(\"a/b.txt:3\").");

            let found = screen.path_at(at(0, 4)).expect("a path");

            assert_eq!(found.path.path, "a/b.txt");
            assert_eq!(found.path.line, Some(3));
            assert_eq!(found.cells, cells((0, 2), (0, 10)));
            assert!(screen.path_at(at(0, 11)).is_none());
        }

        #[test]
        fn should_join_a_path_that_soft_wraps() {
            let screen = screen(b"in a/very/long/path/to/main.rs:9 x");

            let found = screen.path_at(at(1, 3)).expect("a path");

            assert_eq!(found.path.path, "a/very/long/path/to/main.rs");
            assert_eq!(found.path.line, Some(9));
            assert_eq!(found.cells, cells((0, 3), (1, 11)));
        }

        #[test]
        fn should_find_nothing_on_a_word_or_after_the_column() {
            let screen = screen(b"hello src/a.rs:1:fn");

            assert!(screen.path_at(at(0, 1)).is_none());
            assert!(screen.path_at(at(0, 18)).is_none());
        }
    }

    mod reported_cwd {
        use super::*;

        #[test]
        fn should_be_none_until_the_shell_reports_one() {
            assert_eq!(screen(b"$ ").reported_cwd(), None);
        }

        #[test]
        fn should_keep_the_last_osc_7_however_it_is_chunked() {
            let mut screen = screen(b"\x1b]7;file://box/first\x07$ ");
            screen.feed(b"\x1b]7;file://box/w/re");
            screen.feed(b"po\x1b\\$ ");

            assert_eq!(screen.reported_cwd(), Some("file://box/w/repo"));
        }
    }

    mod from_clicks {
        use super::*;

        #[test]
        fn should_select_cells_then_words_then_lines() {
            let kinds: Vec<_> = (1..=4).map(SelectionKind::from_clicks).collect();

            assert_eq!(
                kinds,
                [
                    SelectionKind::Cells,
                    SelectionKind::Words,
                    SelectionKind::Lines,
                    SelectionKind::Lines
                ]
            );
        }
    }

    mod bracketed_paste {
        use super::*;

        #[test]
        fn should_follow_the_programs_request() {
            let mut screen = screen(b"");
            assert!(!screen.bracketed_paste());

            screen.feed(b"\x1b[?2004h");
            assert!(screen.bracketed_paste());

            screen.feed(b"\x1b[?2004l");
            assert!(!screen.bracketed_paste());
        }
    }

    mod frame {
        use super::*;

        fn style(color: Hsla) -> Style {
            Style {
                color,
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
            }
        }

        #[test]
        fn should_split_a_line_into_runs_by_style() {
            let frame = frame(b"ab\x1b[31mcd\x1b[0m\x1b[?25l");

            assert_eq!(
                frame.lines[0].runs,
                [
                    Run {
                        col: 0,
                        cells: 2,
                        text: "ab".into(),
                        style: style(palette().foreground)
                    },
                    Run {
                        col: 2,
                        cells: 2,
                        text: "cd".into(),
                        style: style(red())
                    },
                ]
            );
        }

        #[test]
        fn should_count_the_rows_down_to_the_last_in_use() {
            let hidden = b"one\r\n\r\nthree\r\n\x1b[?25l";
            assert_eq!(frame(hidden).rows, 3);
            // The cursor is on the row after.
            assert_eq!(frame(b"one\r\n\r\nthree\r\n").rows, 4);
            assert_eq!(frame(b"\x1b[?25l").rows, 0);
        }

        #[test]
        fn should_count_every_row_while_the_scrollback_shows() {
            let lines: Vec<String> = (0..40).map(|n| format!("{n}\r\n")).collect();
            let mut screen = screen(format!("{}\x1b[H\x1b[J\x1b[?25l", lines.concat()).as_bytes());
            assert_eq!(screen.frame(&palette(), true, None).rows, 0);

            screen.scroll(1);

            let rows = usize::from(screen.size().rows);
            assert_eq!(screen.frame(&palette(), true, None).rows, rows);
        }

        #[test]
        fn should_make_no_run_for_blank_cells() {
            let frame = frame(b"a   b\x1b[?25l");

            let cols: Vec<_> = frame.lines[0].runs.iter().map(|r| r.col).collect();
            assert_eq!(cols, [0, 4]);
        }

        #[test]
        fn should_carry_bold_italic_underline_and_strikethrough() {
            let frame = frame(b"\x1b[1;3;4;9mx\x1b[?25l");

            let style = frame.lines[0].runs[0].style;
            assert!(style.bold && style.italic && style.underline && style.strikethrough);
        }

        #[test]
        fn should_merge_neighbouring_backgrounds_of_one_colour() {
            let frame = frame(b"\x1b[41mab \x1b[0mc\x1b[?25l");

            assert_eq!(
                frame.lines[0].backgrounds,
                [Background {
                    col: 0,
                    cells: 3,
                    color: red()
                }]
            );
        }

        #[test]
        fn should_swap_colours_for_inverse() {
            let frame = frame(b"\x1b[7mx\x1b[?25l");
            let line = &frame.lines[0];

            assert_eq!(line.runs[0].style.color, palette().background);
            assert_eq!(line.backgrounds[0].color, palette().foreground);
        }

        #[test]
        fn should_give_a_wide_character_two_cells_and_a_run_of_its_own() {
            let frame = frame("a漢b\x1b[?25l".as_bytes());

            let runs: Vec<_> = frame.lines[0]
                .runs
                .iter()
                .map(|r| (r.col, r.cells, r.text.as_str()))
                .collect();
            assert_eq!(runs, [(0, 1, "a"), (1, 2, "漢"), (3, 1, "b")]);
        }

        #[test]
        fn should_keep_a_combining_mark_with_its_character() {
            let frame = frame("e\u{301}x\x1b[?25l".as_bytes());

            assert_eq!(frame.lines[0].runs[0].text, "e\u{301}x");
            assert_eq!(frame.lines[0].runs[0].cells, 2);
        }

        mod selection {
            use super::*;

            #[test]
            fn should_draw_selected_cells_in_the_selection_colours() {
                let mut screen = screen(b"ab cd\x1b[?25l");
                screen.select(
                    SelectionKind::Cells,
                    Hit {
                        line: 0,
                        col: 0,
                        side: Side::Left,
                    },
                );
                screen.extend_selection(Hit {
                    line: 0,
                    col: 2,
                    side: Side::Right,
                });

                let frame = screen.frame(&palette(), true, None);
                let line = &frame.lines[0];

                assert_eq!(
                    line.backgrounds,
                    [Background {
                        col: 0,
                        cells: 3,
                        color: palette().selection
                    }]
                );
                assert_eq!(line.runs[0].text, "ab");
                assert_eq!(line.runs[0].style.color, palette().selection_foreground);
                assert_eq!(line.runs[1].style.color, palette().foreground);
            }

            #[test]
            fn should_move_the_selection_with_its_line_when_scrolled() {
                let mut screen = screen(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[?25l");
                screen.select(
                    SelectionKind::Lines,
                    Hit {
                        line: 0,
                        col: 0,
                        side: Side::Left,
                    },
                );

                screen.scroll(1);
                let frame = screen.frame(&palette(), true, None);

                let selected: Vec<_> = frame
                    .lines
                    .iter()
                    .map(|line| !line.backgrounds.is_empty())
                    .collect();
                assert_eq!(selected, [false, true, false, false]);
            }
        }

        mod link {
            use super::*;

            #[test]
            fn should_underline_only_the_links_cells() {
                let screen = screen(b"see https://a.io ok\x1b[?25l");
                let link = screen
                    .link_at(Hit {
                        line: 0,
                        col: 5,
                        side: Side::Left,
                    })
                    .expect("a link");

                let frame = screen.frame(&palette(), true, Some(&link.cells));

                let runs: Vec<_> = frame.lines[0]
                    .runs
                    .iter()
                    .map(|r| (r.text.as_str(), r.style.underline))
                    .collect();
                assert_eq!(
                    runs,
                    [("see", false), ("https://a.io", true), ("ok", false)]
                );
            }
        }

        mod cursor {
            use super::*;

            #[test]
            fn should_fill_the_cell_under_a_focused_block_cursor() {
                let frame = frame(b"ab\x1b[1D");
                let line = &frame.lines[0];

                assert_eq!(frame.cursor, None);
                assert_eq!(
                    line.backgrounds,
                    [Background {
                        col: 1,
                        cells: 1,
                        color: palette().foreground
                    }]
                );
                assert_eq!(line.runs[1].style.color, palette().background);
            }

            #[test]
            fn should_outline_the_block_when_unfocused() {
                let frame = screen(b"ab").frame(&palette(), false, None);

                assert_eq!(
                    frame.cursor,
                    Some(Cursor {
                        line: 0,
                        col: 2,
                        cells: 1,
                        shape: CursorShape::HollowBlock,
                        color: palette().foreground
                    })
                );
            }

            #[test]
            fn should_draw_a_beam_where_the_program_asks_for_one() {
                let frame = frame(b"\x1b[6 q");

                assert_eq!(frame.cursor.map(|c| c.shape), Some(CursorShape::Beam));
            }

            #[test]
            fn should_draw_no_cursor_when_the_program_hides_it() {
                let frame = frame(b"ab\x1b[?25l");

                assert_eq!(frame.cursor, None);
                assert!(frame.lines[0].backgrounds.is_empty());
            }

            #[test]
            fn should_draw_no_cursor_once_scrolled_away_from_it() {
                let mut screen = screen(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
                screen.scroll(4);

                let frame = screen.frame(&palette(), false, None);

                assert_eq!(frame.cursor, None);
            }
        }
    }

    mod preedit {
        use super::*;

        #[test]
        fn should_sit_at_the_cursor_in_the_foreground_over_the_background() {
            let preedit = screen(b"ab\r\ncd").preedit("にほ", &palette());

            assert_eq!(
                preedit,
                Some(Preedit {
                    line: 1,
                    col: 2,
                    text: "にほ".into(),
                    color: palette().foreground,
                    background: palette().background,
                })
            );
        }

        #[test]
        fn should_sit_at_the_cursor_the_program_hid() {
            let preedit = screen(b"ab\x1b[?25l").preedit("é", &palette());

            assert_eq!(preedit.map(|p| (p.line, p.col)), Some((0, 2)));
        }

        #[test]
        fn should_be_none_without_text() {
            assert_eq!(screen(b"ab").preedit("", &palette()), None);
        }

        #[test]
        fn should_be_none_once_scrolled_away_from_the_cursor() {
            let mut screen = screen(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
            screen.scroll(4);

            assert_eq!(screen.preedit("é", &palette()), None);
            assert_eq!(screen.cursor_cell(), None);
        }
    }
}
