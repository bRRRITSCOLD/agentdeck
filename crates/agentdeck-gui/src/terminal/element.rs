//! Our own renderer for a [`Frame`] (spec §11; Zed's GPL-3.0 terminal crates are never
//! copied). A cell grid in JetBrains Mono at `font-size.sm` and line height 1.2, as Penpot's
//! `agentdeck / TerminalSurface` sets it, with its italic faces and the Noto symbol fonts
//! bundled here (see `assets/fonts/README.md`).

use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

use brrritscold_core_gpui_tokens::primitive::{font_family, font_size};
use gpui::{
    App, BorderStyle, Bounds, DispatchPhase, Font, FontFallbacks, FontFeatures, FontStyle,
    FontWeight, Hsla, IntoElement, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size,
    StrikethroughStyle, Styled as _, TextAlign, TextRun, UnderlineStyle, Window, canvas, fill,
    outline, point, px, size,
};

use super::screen::{Cursor, Frame, GridSize, Hit, Preedit};
use alacritty_terminal::index::Side;
use alacritty_terminal::vte::ansi::CursorShape;

/// Line height as a multiple of the font size. Raw in Penpot too: no line-height token is 1.2.
const LINE_HEIGHT: f32 = 1.2;

/// Zoomed text takes the nearest font size of these, this far apart: a zoom passes through any
/// number, and each new size is drawn and kept glyph by glyph.
const ZOOM_SIZES: f32 = 0.5;

/// The symbol fonts the terminal falls back to, in order (see `assets/fonts/README.md`).
pub const SYMBOL_FAMILIES: [&str; 2] = ["Noto Sans Symbols 2", "Noto Sans Symbols"];

/// JetBrains Mono's italic faces, which core-gpui doesn't bundle, then the symbol fonts.
const FONTS: [&[u8]; 4] = [
    include_bytes!("../../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/NotoSansSymbols2-Regular.ttf"),
    include_bytes!("../../assets/fonts/NotoSansSymbols-Regular.ttf"),
];

/// Registers the bundled fonts; call once, before the first terminal draws.
pub fn init(cx: &mut App) {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())
        .expect("the bundled JetBrains Mono italics and Noto symbol fonts are valid TTFs");
}

/// The terminal's font: `font-family.mono` without ligatures, then the symbol fonts, then
/// the token's own fallbacks.
pub fn font() -> Font {
    let fallbacks = SYMBOL_FAMILIES
        .iter()
        .chain(font_family::MONO.fallbacks)
        .map(|family| (*family).to_owned())
        .collect();
    Font {
        family: font_family::MONO.family.into(),
        features: FontFeatures::disable_ligatures(),
        fallbacks: Some(FontFallbacks::from_fonts(fallbacks)),
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    }
}

/// A cell's size, and the font size it is measured at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// The font size.
    pub font_size: Pixels,
    /// One cell.
    pub cell: Size<Pixels>,
}

impl Metrics {
    /// The cell `font()` makes at `font-size.sm` in `window`, `zoom` times that size.
    pub fn measure(window: &Window, zoom: f32) -> Self {
        let normal = font_size::SM.to_pixels(window.rem_size());
        let font_size = match zoom == 1. {
            true => normal,
            false => px((f32::from(normal) * zoom / ZOOM_SIZES).round() * ZOOM_SIZES),
        };
        let text = window.text_system();
        let font_id = text.resolve_font(&font());
        let width = text
            .advance(font_id, font_size, 'm')
            .map_or(font_size * 0.6, |advance| advance.width);
        Metrics {
            font_size,
            cell: size(width, font_size * LINE_HEIGHT),
        }
    }

    /// How many whole cells fit in `area`; at least one each way.
    pub fn grid(&self, area: Size<Pixels>) -> GridSize {
        let fit = |space: Pixels, cell: Pixels| (space / cell).floor().clamp(1., u16::MAX as f32);
        GridSize {
            cols: fit(area.width, self.cell.width) as u16,
            rows: fit(area.height, self.cell.height) as u16,
        }
    }
}

/// Where a terminal's grid was laid out in its window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The top-left cell's top-left corner, in window coordinates.
    pub origin: Point<Pixels>,
    /// One cell.
    pub cell: Size<Pixels>,
    /// The grid laid out: the one that fits, or the pane's own.
    pub grid: GridSize,
    /// The part of the window it shows in, which may cut the grid off.
    pub shown: Bounds<Pixels>,
    /// How many of its first rows are cut off while it shows its last row in use.
    pub cut: usize,
    /// The first row that shows.
    pub top: usize,
    /// How many rows show from there, whole ones only.
    pub fits: usize,
}

/// How a grid is laid out in the space there is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// From the top left, as many cells as fit: the pane is asked to take that size.
    Filled,
    /// The pane's own grid, whatever fits, its text `zoom` times the normal size (spec §15).
    /// It shows its last rows in use, its first ones cut off, or starts at the top when all the
    /// rows in use fit. The right is cut off either way.
    Shown {
        /// The pane's grid.
        grid: GridSize,
        /// The text's size against the normal one.
        zoom: f32,
        /// How many of the rows cut off at the top show after all, in place of the last ones.
        raised: usize,
    },
}

impl Fit {
    /// The cells it draws in `window`.
    pub fn metrics(self, window: &Window) -> Metrics {
        match self {
            Fit::Filled => Metrics::measure(window, 1.),
            Fit::Shown { zoom, .. } => Metrics::measure(window, zoom),
        }
    }

    /// Where a grid with its first `rows` in use goes in `space`, its cells as `metrics` has
    /// them, `shown` being the part of the window that isn't cut off.
    fn layout(
        self,
        rows: usize,
        space: Bounds<Pixels>,
        metrics: Metrics,
        shown: Bounds<Pixels>,
    ) -> Layout {
        let cell = metrics.cell;
        let filled = metrics.grid(space.size);
        let fits = usize::from(filled.rows);
        let (grid, cut, top) = match self {
            Fit::Filled => (filled, 0, 0),
            Fit::Shown { grid, raised, .. } => {
                let cut = rows.saturating_sub(fits);
                (grid, cut, cut.saturating_sub(raised))
            }
        };
        Layout {
            origin: space.origin - point(px(0.), cell.height * top as f32),
            cell,
            grid,
            shown,
            cut,
            top,
            fits,
        }
    }
}

impl Layout {
    /// The rows that show.
    fn rows(&self) -> Range<usize> {
        self.top..(self.top + self.fits).min(self.grid.rows.into())
    }

    /// The cell under `position`, and which half of it; a position off the rows that show takes
    /// the nearest cell, so a drag past an edge selects up to it.
    pub fn hit(&self, position: Point<Pixels>) -> Hit {
        let at = position - self.origin;
        let rows = self.rows();
        let last = rows.end.saturating_sub(1).max(rows.start);
        let line = (at.y / self.cell.height)
            .floor()
            .clamp(rows.start as f32, last as f32) as usize;
        let cols = usize::from(self.grid.cols.max(1));
        let col = at.x / self.cell.width;
        let (col, side) = if col < 0. {
            (0, Side::Left)
        } else if col >= cols as f32 {
            (cols - 1, Side::Right)
        } else if col.fract() < 0.5 {
            (col as usize, Side::Left)
        } else {
            (col as usize, Side::Right)
        };
        Hit { line, col, side }
    }

    /// Whether `position` is over a cell of the grid that shows, not the padding around it.
    pub fn covers(&self, position: Point<Pixels>) -> bool {
        let rows = self.rows();
        let origin = self.origin + point(px(0.), self.cell.height * rows.start as f32);
        let size = size(
            self.cell.width * f32::from(self.grid.cols),
            self.cell.height * rows.len() as f32,
        );
        Bounds::new(origin, size).contains(&position) && self.shown.contains(&position)
    }
}

/// What a held mouse button does, wherever the pointer is: a drag that started on a terminal
/// goes on past its edges and over other views.
#[derive(Debug, Clone)]
pub enum Pointer {
    /// Moved with a button held.
    Dragged(MouseMoveEvent),
    /// Let go of a button.
    Released(MouseUpEvent),
}

/// Paints `frame` over `background`, filling its parent, laid out as `fit` has it. Each layout
/// reports where the grid sits to `on_layout`, before painting; every drag and button release
/// in the window goes to `on_pointer`.
pub fn terminal(
    frame: Frame,
    fit: Fit,
    background: Hsla,
    on_layout: impl Fn(Layout, &mut Window, &mut App) + 'static,
    on_pointer: impl Fn(Pointer, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let rows = frame.rows;
    canvas(
        move |bounds, window, cx| {
            let metrics = fit.metrics(window);
            let layout = fit.layout(rows, bounds, metrics, window.content_mask().bounds);
            on_layout(layout, window, cx);
            (metrics, layout)
        },
        move |bounds, (metrics, layout), window, cx| {
            // Window-wide, not on a hitbox, so the drag isn't lost when the pointer leaves.
            let on_pointer = Rc::new(on_pointer);
            let dragged = on_pointer.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.pressed_button.is_some() {
                    dragged(Pointer::Dragged(event.clone()), window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    on_pointer(Pointer::Released(event.clone()), window, cx);
                }
            });
            window.paint_quad(fill(bounds, background));
            paint(&frame, layout, metrics, window, cx);
        },
    )
    .size_full()
}

fn paint(frame: &Frame, layout: Layout, m: Metrics, window: &mut Window, cx: &mut App) {
    let Layout {
        origin,
        cell,
        shown,
        ..
    } = layout;
    let at = |line: usize, col: usize| {
        origin + point(cell.width * col as f32, cell.height * line as f32)
    };
    let base = font();
    let rows = layout.rows();
    for (line, row) in frame.lines.iter().enumerate() {
        let top = at(line, 0).y;
        let off = top + cell.height <= shown.top() || top >= shown.bottom();
        if off || !rows.contains(&line) {
            continue;
        }
        for bg in &row.backgrounds {
            let bounds = Bounds::new(
                at(line, bg.col),
                size(cell.width * bg.cells as f32, cell.height),
            );
            window.paint_quad(fill(bounds, bg.color));
        }
        for run in &row.runs {
            let font = Font {
                weight: if run.style.bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                },
                style: if run.style.italic {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                },
                ..base.clone()
            };
            let text_run = TextRun {
                len: run.text.len(),
                font,
                color: run.style.color,
                background_color: None,
                underline: run.style.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(run.style.color),
                    wavy: false,
                }),
                strikethrough: run.style.strikethrough.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(run.style.color),
                }),
            };
            // Every glyph takes its cells' width, whatever font drew it; a wide character's
            // run is that one glyph.
            let force_width = if run.cells == 2 && run.text.chars().count() == 1 {
                cell.width * 2.
            } else {
                cell.width
            };
            let shaped = window.text_system().shape_line(
                SharedString::from(run.text.clone()),
                m.font_size,
                &[text_run],
                Some(force_width),
            );
            let _ = shaped.paint(
                at(line, run.col),
                cell.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
    if let Some(cursor) = frame.cursor.filter(|cursor| rows.contains(&cursor.line)) {
        window.paint_quad(cursor_quad(cursor, at(cursor.line, cursor.col), cell));
    }
    if let Some(preedit) = (frame.preedit.as_ref()).filter(|text| rows.contains(&text.line)) {
        paint_preedit(preedit, at(preedit.line, preedit.col), m, window, cx);
    }
}

/// A composition, underlined over the cells it covers; it may run past the grid's edge.
fn paint_preedit(
    preedit: &Preedit,
    origin: Point<Pixels>,
    m: Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: preedit.text.len(),
        font: font(),
        color: preedit.color,
        background_color: None,
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(preedit.color),
            wavy: false,
        }),
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(preedit.text.clone()),
        m.font_size,
        &[run],
        None,
    );
    window.paint_quad(fill(
        Bounds::new(origin, size(shaped.width, m.cell.height)),
        preedit.background,
    ));
    let _ = shaped.paint(origin, m.cell.height, TextAlign::Left, None, window, cx);
}

fn cursor_quad(cursor: Cursor, origin: Point<Pixels>, cell: Size<Pixels>) -> gpui::PaintQuad {
    let width = cell.width * cursor.cells as f32;
    match cursor.shape {
        CursorShape::Beam => fill(Bounds::new(origin, size(px(2.), cell.height)), cursor.color),
        CursorShape::Underline => fill(
            Bounds::new(
                origin + point(px(0.), cell.height - px(2.)),
                size(width, px(2.)),
            ),
            cursor.color,
        ),
        _ => outline(
            Bounds::new(origin, size(width, cell.height)),
            cursor.color,
            BorderStyle::Solid,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod hit {
        use super::*;

        /// A 10 × 4 grid of 8 × 16 cells at (100, 50).
        pub(super) const LAYOUT: Layout = Layout {
            origin: Point {
                x: px(100.),
                y: px(50.),
            },
            cell: Size {
                width: px(8.),
                height: px(16.),
            },
            shown: Bounds {
                origin: Point {
                    x: px(0.),
                    y: px(0.),
                },
                size: Size {
                    width: px(500.),
                    height: px(500.),
                },
            },
            grid: GridSize { cols: 10, rows: 4 },
            cut: 0,
            top: 0,
            fits: 4,
        };

        fn hit(x: f32, y: f32) -> (usize, usize, Side) {
            let Hit { line, col, side } = LAYOUT.hit(point(px(x), px(y)));
            (line, col, side)
        }

        #[test]
        fn should_find_the_cell_and_its_half() {
            assert_eq!(
                hit(100. + 8. * 3. + 2., 50. + 16. * 2. + 1.),
                (2, 3, Side::Left)
            );
            assert_eq!(
                hit(100. + 8. * 3. + 6., 50. + 16. * 2. + 1.),
                (2, 3, Side::Right)
            );
        }

        #[test]
        fn should_take_the_first_cell_above_or_left_of_the_grid() {
            assert_eq!(hit(0., 0.), (0, 0, Side::Left));
        }

        #[test]
        fn should_take_the_last_cell_below_or_right_of_the_grid() {
            assert_eq!(hit(1000., 1000.), (3, 9, Side::Right));
        }

        #[test]
        fn should_take_the_nearest_row_that_shows() {
            let layout = Layout {
                top: 1,
                fits: 2,
                ..LAYOUT
            };
            let line = |y| layout.hit(point(px(100.), px(y))).line;

            assert_eq!([50., 70., 90., 110.].map(line), [1, 1, 2, 2]);
        }

        #[test]
        fn should_take_the_line_end_right_of_the_grid() {
            assert_eq!(hit(1000., 50. + 16. + 1.), (1, 9, Side::Right));
        }
    }

    mod covers {
        use super::*;

        const LAYOUT: Layout = hit::LAYOUT;

        #[test]
        fn should_cover_the_grids_cells() {
            assert!(LAYOUT.covers(point(px(100.), px(50.))));
            assert!(LAYOUT.covers(point(px(100. + 8. * 10. - 1.), px(50. + 16. * 4. - 1.))));
        }

        #[test]
        fn should_not_cover_cells_that_are_cut_off() {
            let mut cut = LAYOUT;
            cut.shown = Bounds::new(point(px(0.), px(70.)), size(px(150.), px(500.)));

            assert!(cut.covers(point(px(110.), px(71.))));
            assert!(!cut.covers(point(px(110.), px(69.))));
            assert!(!cut.covers(point(px(151.), px(71.))));
        }

        #[test]
        fn should_not_cover_rows_that_dont_show() {
            let layout = Layout {
                top: 1,
                fits: 2,
                ..LAYOUT
            };
            let covers = |y| layout.covers(point(px(110.), px(y)));

            assert_eq!([65., 67., 97., 99.].map(covers), [false, true, true, false]);
        }

        #[test]
        fn should_not_cover_the_padding_around_the_grid() {
            for (x, y) in [(99., 60.), (110., 49.), (180., 60.), (110., 114.)] {
                assert!(!LAYOUT.covers(point(px(x), px(y))), "({x}, {y})");
            }
        }
    }

    mod fit {
        use super::*;

        const METRICS: Metrics = Metrics {
            font_size: px(14.),
            cell: Size {
                width: px(8.),
                height: px(16.),
            },
        };

        /// Room for 20 × 10 cells at (100, 50).
        fn space() -> Bounds<Pixels> {
            Bounds::new(point(px(100.), px(50.)), size(px(160.), px(160.)))
        }

        /// Where a 80 × 24 pane with `rows` in use goes there.
        fn shown(rows: usize) -> Layout {
            raised(rows, 0)
        }

        /// [`shown`], moved down by `raised` rows.
        fn raised(rows: usize, raised: usize) -> Layout {
            let grid = GridSize { cols: 80, rows: 24 };
            let fit = Fit::Shown {
                grid,
                zoom: 1.,
                raised,
            };
            fit.layout(rows, space(), METRICS, space())
        }

        #[test]
        fn should_fill_the_space_with_whole_cells() {
            let layout = Fit::Filled.layout(24, space(), METRICS, space());

            assert_eq!(layout.origin, space().origin);
            assert_eq!(layout.grid, GridSize { cols: 20, rows: 10 });
        }

        #[test]
        fn should_put_the_last_row_in_use_at_the_bottom_of_a_grid_that_is_cut_off() {
            let layout = shown(18);

            assert_eq!(layout.grid, GridSize { cols: 80, rows: 24 });
            let bottom = layout.origin.y + layout.cell.height * 18.;
            assert_eq!(bottom, space().bottom());
            assert_eq!(layout.origin.x, space().left());
        }

        #[test]
        fn should_show_whole_rows_only() {
            let grid = GridSize { cols: 80, rows: 24 };
            let fit = Fit::Shown {
                grid,
                zoom: 1.,
                raised: 0,
            };
            let mut space = space();
            space.size.height += px(7.);

            let layout = fit.layout(18, space, METRICS, space);

            assert_eq!((layout.top, layout.fits), (8, 10));
            let first = layout.origin.y + layout.cell.height * 8.;
            assert_eq!(first, space.top());
        }

        #[test]
        fn should_reach_its_first_row_and_stop_there() {
            let tops = [0, 3, 8, 20].map(|by| (raised(18, by).top, raised(18, by).cut));

            assert_eq!(tops, [(8, 8), (5, 8), (0, 8), (0, 8)]);
            assert_eq!(raised(18, 20).origin, space().origin);
            assert_eq!(raised(3, 5).origin, space().origin, "none is cut off");
        }

        #[test]
        fn should_start_at_the_top_when_every_row_in_use_fits() {
            for rows in [0, 3, 10] {
                assert_eq!(shown(rows).origin, space().origin, "{rows}");
            }
        }
    }

    mod metrics {
        use super::*;

        #[test]
        fn should_fit_whole_cells_only() {
            let metrics = Metrics {
                font_size: px(14.),
                cell: size(px(8.), px(16.8)),
            };

            assert_eq!(
                metrics.grid(size(px(807.), px(500.))),
                GridSize {
                    cols: 100,
                    rows: 29
                }
            );
        }

        #[test]
        fn should_keep_at_least_one_cell_each_way() {
            let metrics = Metrics {
                font_size: px(14.),
                cell: size(px(8.), px(16.8)),
            };

            assert_eq!(
                metrics.grid(size(px(0.), px(3.))),
                GridSize { cols: 1, rows: 1 }
            );
        }
    }

    mod font {
        use super::*;

        #[test]
        fn should_fall_back_to_the_symbol_fonts_first() {
            let fallbacks = font().fallbacks.unwrap();

            assert_eq!(
                &fallbacks.fallback_list()[..2],
                ["Noto Sans Symbols 2", "Noto Sans Symbols"]
            );
        }
    }
}
