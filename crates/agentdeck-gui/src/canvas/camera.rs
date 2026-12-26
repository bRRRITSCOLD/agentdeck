//! How far a canvas is panned and zoomed: the transform between its units and the pixels of the
//! view showing it (spec §15). One unit is a pixel at 100% zoom.

use gpui::{Pixels, Point, Size, point, px, size};
use serde::{Deserialize, Serialize};

use super::places::{Place, Rect, around};

/// The least a canvas zooms to, 20%.
pub const ZOOM_MIN: f64 = 0.2;

/// The most it zooms to, 150%.
pub const ZOOM_MAX: f64 = 1.5;

/// The least zoom, in percent as the controls show it, an agent is its live terminal at.
const LIVE_FROM: f64 = 80.;

/// How much one press of − or + zooms by: ten percent, to the next multiple of it.
const ZOOM_STEP: f64 = 0.1;

/// How far a wheel or a pinch over 100px zooms: by e^(100 × this), about 1.35 times.
const WHEEL_ZOOM: f64 = 0.003;

/// The room Fit leaves around the nodes, which keeps them clear of the toolbar.
const FIT_MARGIN: f64 = 72.;

/// The grid's dots are this far apart, in pixels, at 100%; Penpot `GridDots` draws them so.
const GRID: f64 = 24.;

/// Where a canvas is looked at from.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    /// The canvas's x at the view's left edge.
    pub x: f64,
    /// The canvas's y at the view's top edge.
    pub y: f64,
    /// Pixels to a unit.
    pub zoom: f64,
}

impl Default for Camera {
    /// The canvas's origin at the view's top left corner, at 100%.
    fn default() -> Self {
        Camera {
            x: 0.,
            y: 0.,
            zoom: 1.,
        }
    }
}

impl Camera {
    /// Where `place` shows, from the view's top left corner.
    pub fn to_view(self, place: Place) -> Point<Pixels> {
        point(
            px(((place.x - self.x) * self.zoom) as f32),
            px(((place.y - self.y) * self.zoom) as f32),
        )
    }

    /// The canvas's place under `at`, a point from the view's top left corner.
    pub fn to_canvas(self, at: Point<Pixels>) -> Place {
        Place {
            x: self.x + f64::from(at.x) / self.zoom,
            y: self.y + f64::from(at.y) / self.zoom,
        }
    }

    /// Looking at what `view` shows of the canvas.
    pub fn visible(self, view: Size<Pixels>) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            w: f64::from(view.width) / self.zoom,
            h: f64::from(view.height) / self.zoom,
        }
    }

    /// After dragging the canvas by `by`.
    pub fn panned(self, by: Point<Pixels>) -> Camera {
        Camera {
            x: self.x - f64::from(by.x) / self.zoom,
            y: self.y - f64::from(by.y) / self.zoom,
            ..self
        }
    }

    /// At `zoom`, held between [`ZOOM_MIN`] and [`ZOOM_MAX`], with the place under `about`
    /// staying there.
    pub fn zoomed_to(self, zoom: f64, about: Point<Pixels>) -> Camera {
        let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        let under = self.to_canvas(about);
        Camera {
            x: under.x - f64::from(about.x) / zoom,
            y: under.y - f64::from(about.y) / zoom,
            zoom,
        }
    }

    /// After a wheel turned `by` pixels, up being in, over `about`.
    pub fn wheeled(self, by: Pixels, about: Point<Pixels>) -> Camera {
        self.zoomed_to(self.zoom * (f64::from(by) * WHEEL_ZOOM).exp(), about)
    }

    /// The zoom + goes to: the next multiple of ten percent.
    pub fn step_in(self) -> f64 {
        // The nudge keeps 60% from counting as just under itself.
        ((self.zoom / ZOOM_STEP + 1e-6).floor() + 1.) * ZOOM_STEP
    }

    /// The zoom − goes to: the multiple of ten percent before.
    pub fn step_out(self) -> f64 {
        ((self.zoom / ZOOM_STEP - 1e-6).ceil() - 1.) * ZOOM_STEP
    }

    /// The level, as the controls show it: `60%`.
    pub fn level(self) -> String {
        format!("{:.0}%", self.zoom * 100.)
    }

    /// Whether an agent is its live terminal, not a card: once the level reads 80%.
    pub fn live(self) -> bool {
        (self.zoom * 100.).round() >= LIVE_FROM
    }

    /// Looking at `middle` from the middle of a view of `view`.
    pub fn centred_on(self, middle: Place, view: Size<Pixels>) -> Camera {
        let shown = self.visible(view);
        Camera {
            x: middle.x - shown.w / 2.,
            y: middle.y - shown.h / 2.,
            ..self
        }
    }

    /// Looking at all of `nodes` from the middle of a view of `view`, at 100% at most; `None`
    /// with none. Controls cover `corner` of it, at the bottom right: when a node would lie
    /// under them, all are beside or above them, whichever shows them larger.
    pub fn fitting(nodes: &[Rect], view: Size<Pixels>, corner: Size<Pixels>) -> Option<Camera> {
        let all = around(nodes.iter().copied())?;
        let whole = Camera::framing(all, view);
        let shown = whole.visible(view);
        let (w, h) = (whole.to_units(corner.width), whole.to_units(corner.height));
        let covered = Rect {
            x: shown.x + shown.w - w,
            y: shown.y + shown.h - h,
            w,
            h,
        };
        if !nodes.iter().any(|node| node.overlaps(covered)) {
            return Some(whole);
        }
        let beside = Camera::framing(all, size(view.width - corner.width, view.height));
        let above = Camera::framing(all, size(view.width, view.height - corner.height));
        Some(match beside.zoom > above.zoom {
            true => beside,
            false => above,
        })
    }

    /// `length` of the view, in the canvas's units.
    fn to_units(self, length: Pixels) -> f64 {
        f64::from(length) / self.zoom
    }

    /// Looking at `around` from the middle of a view of `view`, at 100% at most.
    fn framing(around: Rect, view: Size<Pixels>) -> Camera {
        let (width, height) = (f64::from(view.width), f64::from(view.height));
        let across = (width - 2. * FIT_MARGIN) / around.w;
        let down = (height - 2. * FIT_MARGIN) / around.h;
        let zoom = across.min(down).clamp(ZOOM_MIN, 1.);
        let middle = around.middle();
        Camera {
            x: middle.x - width / zoom / 2.,
            y: middle.y - height / zoom / 2.,
            zoom,
        }
    }

    /// Held to the zooms a canvas has: one read from a file may be anything.
    pub fn held(self) -> Camera {
        Camera {
            zoom: self.zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            ..self
        }
    }

    /// The grid as it shows: its first dot, from the view's top left corner, and how far apart
    /// its dots are, in pixels. It pans and zooms with the canvas, but every other dot goes
    /// each time they would come closer than [`GRID`].
    pub fn grid(self) -> (Point<f64>, f64) {
        let mut unit = GRID;
        while unit * self.zoom < GRID - 1e-6 {
            unit *= 2.;
        }
        let first = |edge: f64| ((edge / unit).ceil() * unit - edge) * self.zoom;
        (point(first(self.x), first(self.y)), unit * self.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: Camera = Camera {
        x: 100.,
        y: -50.,
        zoom: 0.5,
    };

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    mod transform {
        use super::*;

        #[test]
        fn should_show_a_place_from_the_views_corner_at_its_zoom() {
            let at = HALF.to_view(Place { x: 300., y: 150. });

            assert_eq!(at, point(px(100.), px(100.)));
        }

        #[test]
        fn should_find_the_place_under_a_point_again() {
            for zoom in [ZOOM_MIN, 0.6, 1., ZOOM_MAX] {
                let camera = Camera { zoom, ..HALF };
                let place = camera.to_canvas(point(px(321.), px(45.)));

                let at = camera.to_view(place);

                assert!(
                    close(at.x.into(), 321.) && close(at.y.into(), 45.),
                    "{zoom}"
                );
            }
        }

        #[test]
        fn should_say_what_part_of_the_canvas_shows() {
            let shown = HALF.visible(size(px(400.), px(200.)));

            assert_eq!((shown.x, shown.y), (100., -50.));
            assert_eq!((shown.w, shown.h), (800., 400.));
        }
    }

    mod panned {
        use super::*;

        #[test]
        fn should_move_the_canvas_with_the_pointer() {
            let place = Place { x: 300., y: 150. };
            let before = HALF.to_view(place);

            let after = HALF.panned(point(px(30.), px(-10.))).to_view(place);

            assert_eq!(after, before + point(px(30.), px(-10.)));
        }
    }

    mod zoomed_to {
        use super::*;

        #[test]
        fn should_keep_the_place_under_the_pointer_there() {
            let about = point(px(200.), px(80.));
            let under = HALF.to_canvas(about);

            let zoomed = HALF.zoomed_to(1.2, about);

            assert_eq!(zoomed.zoom, 1.2);
            let now = zoomed.to_canvas(about);
            assert!(close(now.x, under.x) && close(now.y, under.y));
        }

        #[test]
        fn should_stop_at_the_least_and_the_most_zoom() {
            let about = point(px(200.), px(80.));

            assert_eq!(HALF.zoomed_to(0.01, about).zoom, ZOOM_MIN);
            assert_eq!(HALF.zoomed_to(9., about).zoom, ZOOM_MAX);
        }

        #[test]
        fn should_zoom_in_as_the_wheel_turns_up_and_back_out_again() {
            let about = point(px(200.), px(80.));

            let inwards = HALF.wheeled(px(100.), about);
            let back = inwards.wheeled(px(-100.), about);

            assert!(inwards.zoom > HALF.zoom);
            assert!(close(back.zoom, HALF.zoom) && close(back.x, HALF.x));
        }
    }

    mod step {
        use super::*;

        #[test]
        fn should_go_to_the_next_multiple_of_ten_percent() {
            for (zoom, out, inwards) in [(0.6, 0.5, 0.7), (0.64, 0.6, 0.7), (1., 0.9, 1.1)] {
                let camera = Camera { zoom, ..HALF };

                assert!(close(camera.step_out(), out), "{zoom} out");
                assert!(close(camera.step_in(), inwards), "{zoom} in");
            }
        }

        #[test]
        fn should_read_as_a_whole_percent() {
            let camera = Camera {
                zoom: 0.4267,
                ..HALF
            };

            assert_eq!(camera.level(), "43%");
        }
    }

    mod live {
        use super::*;

        #[test]
        fn should_show_live_terminals_once_the_level_reads_80_percent() {
            for (zoom, live) in [(0.7, false), (0.794, false), (0.796, true), (0.8, true)] {
                let camera = Camera { zoom, ..HALF };
                assert_eq!(camera.live(), live, "{}", camera.level());
            }
            assert!(Camera { zoom: 0.7, ..HALF }.step_in() >= 0.8);
        }
    }

    mod centred_on {
        use super::*;

        #[test]
        fn should_put_the_place_in_the_middle_of_the_view() {
            let (view, middle) = (size(px(400.), px(200.)), Place { x: 300., y: 150. });

            let camera = HALF.centred_on(middle, view);

            assert_eq!(camera.to_view(middle), point(px(200.), px(100.)));
            assert_eq!(camera.zoom, HALF.zoom);
        }
    }

    mod fitting {
        use super::*;

        const VIEW: Size<Pixels> = Size {
            width: px(1179.),
            height: px(814.),
        };

        /// Looking at `nodes` with nothing over the view.
        fn fitting(nodes: &[Rect]) -> Camera {
            Camera::fitting(nodes, VIEW, Size::default()).expect("a node")
        }

        #[test]
        fn should_have_nothing_to_look_at_with_no_nodes() {
            assert_eq!(Camera::fitting(&[], VIEW, Size::default()), None);
        }

        #[test]
        fn should_keep_every_node_clear_of_what_covers_the_corner() {
            let corner = size(px(216.), px(200.));
            let node = |x, y| Rect::agent(Place { x, y });
            // A wide row, which fits best above the corner, and a tall column, beside it.
            let row: Vec<Rect> = (0..5).map(|n| node(f64::from(n) * 640., 0.)).collect();
            let block: Vec<Rect> = (row.iter().copied())
                .chain((0..2).map(|n| node(2560., 440. + f64::from(n) * 440.)))
                .collect();
            let column: Vec<Rect> = (0..4).map(|n| node(0., f64::from(n) * 440.)).collect();
            let two_columns: Vec<Rect> = (column.iter().copied())
                .chain(column.iter().map(|at| node(1400., at.y)))
                .collect();

            for nodes in [row, block, column, two_columns] {
                let camera = Camera::fitting(&nodes, VIEW, corner).expect("nodes");

                let shown = camera.visible(VIEW);
                let clear = |x: f64, y: f64| {
                    let at = point(
                        px(((x - camera.x) * camera.zoom) as f32),
                        px(((y - camera.y) * camera.zoom) as f32),
                    );
                    at.x <= VIEW.width - corner.width || at.y <= VIEW.height - corner.height
                };
                for node in &nodes {
                    assert!(shown.x < node.x && shown.x + shown.w > node.x + node.w);
                    assert!(shown.y < node.y && shown.y + shown.h > node.y + node.h);
                    assert!(
                        clear(node.x + node.w, node.y + node.h),
                        "{camera:?}: {node:?}"
                    );
                }
            }
        }

        #[test]
        fn should_look_from_the_middle_when_no_node_reaches_the_corner() {
            let node = |x, y| Rect::agent(Place { x, y });
            // The bottom right of what is around them all is empty.
            let nodes = [node(0., 0.), node(1800., 0.), node(0., 900.)];

            let camera = Camera::fitting(&nodes, VIEW, size(px(216.), px(200.)));

            assert_eq!(camera, Some(fitting(&nodes)));
        }

        #[test]
        fn should_show_all_of_it_in_the_middle() {
            let around = Rect {
                x: -600.,
                y: 200.,
                w: 2400.,
                h: 1200.,
            };

            let camera = fitting(&[around]);

            let shown = camera.visible(VIEW);
            assert!(shown.x < around.x && shown.x + shown.w > around.x + around.w);
            assert!(shown.y < around.y && shown.y + shown.h > around.y + around.h);
            let (middle, of) = (shown.middle(), around.middle());
            assert!(close(middle.x, of.x) && close(middle.y, of.y));
        }

        #[test]
        fn should_not_zoom_past_100_percent() {
            let around = Rect {
                x: 0.,
                y: 0.,
                w: 100.,
                h: 50.,
            };

            assert_eq!(fitting(&[around]).zoom, 1.);
        }

        #[test]
        fn should_stay_a_zoom_in_a_view_with_no_room() {
            let around = Rect {
                x: 0.,
                y: 0.,
                w: 600.,
                h: 392.,
            };

            let camera = Camera::fitting(&[around], size(px(20.), px(20.)), Size::default())
                .expect("a node");

            assert_eq!(camera.zoom, ZOOM_MIN);
        }
    }

    mod grid {
        use super::*;

        #[test]
        fn should_never_draw_its_dots_closer_than_the_designs() {
            for zoom in [ZOOM_MIN, 0.33, 0.5, 0.6, 1., ZOOM_MAX] {
                let (_, step) = Camera { zoom, ..HALF }.grid();

                assert!((GRID - 1e-3..2. * GRID).contains(&step), "{zoom}: {step}");
            }
        }

        #[test]
        fn should_pan_with_the_canvas() {
            let (first, step) = Camera::default().grid();
            let (panned, _) = Camera::default().panned(point(px(10.), px(30.))).grid();

            assert_eq!((first.x, first.y, step), (0., 0., 24.));
            assert!(close(panned.x, 10.) && close(panned.y, 6.));
        }
    }
}
