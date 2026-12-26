//! The edges between a canvas's cards and its hubs (spec §15), in the view's pixels: where each
//! starts and ends, the curve between, and its arrowheads.

use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px};

/// A port's width at a card's normal size.
pub const PORT: f32 = 10.;

/// How far beside a hub a port is at least for its edge to meet the hub's side.
const BESIDE: f32 = 16.;

/// How many times further up or down than beside an edge goes at most to meet the hub's side.
/// A steeper one would run straight down along the card, so it meets the hub's top or bottom.
const STEEP: f32 = 5.;

/// How far an edge leaves each end before it turns, against the way it has to go that way.
const PULL: f32 = 0.6;

/// The least it does.
const PULL_MIN: f32 = 24.;

/// An arrowhead's length, and half its width, against its edge's width; Penpot's
/// `triangle-arrow`.
const ARROW: f32 = 4.;

/// A dash of an edge being drawn, and the gap after it.
const DASH: f32 = 10.;

/// The side of a card a port is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    /// On its left edge.
    Left,
    /// On its right edge.
    Right,
}

impl Port {
    /// The way it faces, out of its card.
    fn out(self) -> Point<f32> {
        match self {
            Port::Left => point(-1., 0.),
            Port::Right => point(1., 0.),
        }
    }

    /// Its middle, on `card`'s edge.
    pub fn middle(self, card: Bounds<Pixels>) -> Point<Pixels> {
        let x = match self {
            Port::Left => card.left(),
            Port::Right => card.right(),
        };
        point(x, card.center().y)
    }
}

/// One end of an edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct End {
    /// Where it touches.
    pub at: Point<Pixels>,
    /// The way the edge leaves from there, one long.
    pub out: Point<f32>,
}

impl End {
    /// `far` along the way out.
    fn along(self, far: f32) -> Point<Pixels> {
        self.at + point(px(self.out.x * far), px(self.out.y * far))
    }

    /// Where the curve to `other` is pulled towards on leaving here.
    fn control(self, other: End) -> Point<Pixels> {
        let to = other.at - self.at;
        let ahead = f32::from(to.x) * self.out.x + f32::from(to.y) * self.out.y;
        let least = PULL_MIN.min(to.magnitude() as f32 / 2.);
        self.along((ahead.abs() * PULL).max(least))
    }
}

/// An edge from a card's port to a hub, or to the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    /// Its end at the card's port.
    pub card: End,
    /// Its end at the hub or the pointer.
    pub hub: End,
}

/// How an edge draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    /// Its colour.
    pub color: Hsla,
    /// Its width.
    pub width: Pixels,
    /// Whether it is dashed: one that isn't there yet.
    pub dashed: bool,
    /// Whether it has an arrowhead at the card.
    pub at_card: bool,
    /// Whether it has one at the hub.
    pub at_hub: bool,
}

impl Edge {
    /// The edge between `card` and `hub`, from the port on the hub's side of the card, whose
    /// size is `scale` of the normal one.
    pub fn between(card: Bounds<Pixels>, scale: f32, hub: Bounds<Pixels>) -> Edge {
        let port = match hub.center().x < card.center().x {
            true => Port::Left,
            false => Port::Right,
        };
        Edge::from_port(card, scale, port, hub)
    }

    /// The edge from `port` of `card` to `hub`: to the side facing the port when it is far
    /// enough beside it, else to its top or bottom.
    pub fn from_port(card: Bounds<Pixels>, scale: f32, port: Port, hub: Bounds<Pixels>) -> Edge {
        let card = Edge::port_end(card, scale, port);
        let middle = hub.center();
        let (side, beside) = match port {
            Port::Left => (hub.right(), card.at.x - hub.right()),
            Port::Right => (hub.left(), hub.left() - card.at.x),
        };
        let away = (card.at.y - middle.y).abs();
        let hub = match (beside >= px(BESIDE) && away <= beside * STEEP, port) {
            (true, port) => End {
                at: point(side, middle.y),
                out: point(-port.out().x, 0.),
            },
            (false, _) if card.at.y < middle.y => End {
                at: point(middle.x, hub.top()),
                out: point(0., -1.),
            },
            (false, _) => End {
                at: point(middle.x, hub.bottom()),
                out: point(0., 1.),
            },
        };
        Edge { card, hub }
    }

    /// The edge from `port` of `card` to the pointer at `to`, arriving from where it turned.
    pub fn loose(card: Bounds<Pixels>, scale: f32, port: Port, to: Point<Pixels>) -> Edge {
        let card = Edge::port_end(card, scale, port);
        let back = |out| End { at: to, out };
        let from = card.control(back(-port.out())) - to;
        let far = from.magnitude() as f32;
        let out = match far > 0. {
            true => point(f32::from(from.x) / far, f32::from(from.y) / far),
            false => -port.out(),
        };
        Edge {
            card,
            hub: back(out),
        }
    }

    /// Where an edge leaves `port`: at its outer rim.
    fn port_end(card: Bounds<Pixels>, scale: f32, port: Port) -> End {
        let middle = End {
            at: port.middle(card),
            out: port.out(),
        };
        End {
            at: middle.along(PORT / 2. * scale),
            ..middle
        }
    }

    /// What it can cover, but for its width.
    pub fn bounds(self) -> Bounds<Pixels> {
        // A curve stays within its ends and the points pulling it.
        let points = [
            self.card.at,
            self.hub.at,
            self.card.control(self.hub),
            self.hub.control(self.card),
        ];
        let (first, rest) = (points[0], &points[1..]);
        let (least, most) = rest.iter().fold((first, first), |(least, most), at| {
            (least.min(at), most.max(at))
        });
        Bounds::from_corners(least, most)
    }

    /// Draws it as `stroke` says, `origin` being the view's top left corner.
    pub fn paint(self, origin: Point<Pixels>, stroke: Stroke, window: &mut Window) {
        let moved = |end: End| End {
            at: end.at + origin,
            ..end
        };
        let (card, hub) = (moved(self.card), moved(self.hub));
        let long = f32::from(stroke.width) * ARROW;
        // The line stops where its arrowhead starts, so its square end doesn't cover the tip.
        let foot = |end: End, arrow: bool| End {
            at: end.along(if arrow { long } else { 0. }),
            ..end
        };
        let (from, to) = (foot(card, stroke.at_card), foot(hub, stroke.at_hub));
        let mut line = PathBuilder::stroke(stroke.width);
        if stroke.dashed {
            line = line.dash_array(&[px(DASH), px(DASH)]);
        }
        line.move_to(from.at);
        line.cubic_bezier_to(to.at, from.control(to), to.control(from));
        let arrow = |end: End| {
            let (foot, wide) = (end.along(long), point(-end.out.y, end.out.x));
            let half = point(px(wide.x * long), px(wide.y * long));
            let mut head = PathBuilder::fill();
            head.move_to(end.at);
            head.line_to(foot + half);
            head.line_to(foot - half);
            head.close();
            head
        };
        let heads = [(card, stroke.at_card), (hub, stroke.at_hub)]
            .into_iter()
            .filter(|(_, shown)| *shown)
            .map(|(end, _)| arrow(end));
        for path in std::iter::once(line).chain(heads) {
            // A path too short to have an outline draws nothing.
            if let Ok(path) = path.build() {
                window.paint_path(path, stroke.color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    /// A card at its normal size with its top left corner at `x`, `y`.
    fn card(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(256.), px(109.)))
    }

    /// Penpot's `#impl`, its middle at `x`, `y`.
    fn hub(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::centered_at(point(px(x), px(y)), size(px(88.), px(34.)))
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    mod between {
        use super::*;

        #[test]
        fn should_join_the_facing_sides_of_a_card_and_a_hub_beside_it() {
            // Penpot "Canvas — overview": `#impl`, with `lead` left of it and `impl-tabs` right.
            let hub = hub(724., 494.);

            let right = Edge::between(card(821., 227.5), 1., hub);
            assert_eq!(right.card.at, at(816., 282.));
            assert_eq!(right.card.out, point(-1., 0.));
            assert_eq!(right.hub.at, at(768., 494.));
            assert_eq!(right.hub.out, point(1., 0.));

            let left = Edge::between(card(364., 439.5), 1., hub);
            assert_eq!(left.card.at, at(625., 494.));
            assert_eq!(left.hub.at, at(680., 494.));
            assert_eq!(left.hub.out, point(-1., 0.));
        }

        #[test]
        fn should_meet_a_hubs_top_or_bottom_when_its_port_is_over_or_under_it() {
            let hub = hub(500., 400.);

            let above = Edge::between(card(480., 100.), 1., hub);
            assert_eq!(above.hub.at, at(500., 383.));
            assert_eq!(above.hub.out, point(0., -1.));

            let below = Edge::between(card(480., 600.), 1., hub);
            assert_eq!(below.hub.at, at(500., 417.));
            assert_eq!(below.hub.out, point(0., 1.));
        }

        #[test]
        fn should_meet_the_bottom_when_the_side_would_be_too_steep() {
            // Penpot's `#review → impl-play`: 56px beside the hub, 318px below it.
            let edge = Edge::between(card(821., 667.5), 1., hub(1188., 402.));

            assert_eq!(edge.card.at, at(1082., 722.));
            assert_eq!(edge.hub.at, at(1188., 419.));
        }

        #[test]
        fn should_leave_a_shrunk_cards_port_at_its_rim() {
            let edge = Edge::between(card(500., 0.), 0.5, hub(200., 54.));

            assert_eq!(edge.card.at, at(497.5, 54.5));
        }
    }

    mod loose {
        use super::*;

        #[test]
        fn should_end_at_the_pointer_pointing_the_way_it_was_going() {
            let edge = Edge::loose(card(0., 0.), 1., Port::Right, at(361., 54.5));

            assert_eq!(edge.card.at, at(261., 54.5));
            assert_eq!(edge.hub.at, at(361., 54.5));
            assert_eq!(edge.hub.out, point(-1., 0.));
        }

        #[test]
        fn should_have_a_way_to_go_with_the_pointer_on_the_port() {
            let edge = Edge::loose(card(0., 0.), 1., Port::Left, at(-5., 54.5));

            assert_eq!(edge.hub.at, edge.card.at);
            assert_eq!(edge.hub.out, point(1., 0.));
        }
    }

    mod bounds {
        use super::*;

        #[test]
        fn should_hold_the_curve_where_it_goes_out_beyond_its_ends() {
            // The hub is right above the card's left port, which faces away from it.
            let edge = Edge::from_port(card(500., 600.), 1., Port::Left, hub(600., 400.));

            let bounds = edge.bounds();

            assert_eq!(edge.hub.at, at(600., 417.));
            assert!(bounds.left() < edge.card.at.x);
            assert_eq!(bounds.right(), px(600.));
            assert_eq!(bounds.top(), px(417.));
        }
    }
}
