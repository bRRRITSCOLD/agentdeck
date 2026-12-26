//! The minimap's transform (spec §15), Penpot `Minimap`: between the canvas's units and the
//! pixels of a card that shows every node and the part of the canvas in view.

use brrritscold_core_gpui_tokens::primitive::space;
use gpui::{Bounds, Pixels, Point, Size, point, px, size};

use super::places::{Place, Rect, around};

/// The minimap's size. Raw in Penpot too: no sizing token is 200 or 136px.
pub const SIZE: Size<Pixels> = Size {
    width: px(200.),
    height: px(136.),
};

/// The room it keeps around what it shows.
const INSET: Pixels = space::S1_5;

/// The least a node draws at, so one on a canvas spread far still shows.
const LEAST: f64 = 3.;

/// How a minimap shows its canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Map {
    /// The canvas's place at the minimap's top left corner.
    from: Place,
    /// Pixels to a unit.
    scale: f64,
}

impl Map {
    /// The map that shows every one of `nodes` and the part of the canvas in view, `visible`,
    /// as large as fits, in its middle; `None` with no nodes, when there is nothing to find.
    pub fn of(nodes: impl IntoIterator<Item = Rect>, visible: Rect) -> Option<Map> {
        let all = around([around(nodes)?, visible])?;
        let room = |side: Pixels| f64::from(side - INSET * 2.);
        let scale = (room(SIZE.width) / all.w).min(room(SIZE.height) / all.h);
        let middle = all.middle();
        let from = Place {
            x: middle.x - f64::from(SIZE.width) / scale / 2.,
            y: middle.y - f64::from(SIZE.height) / scale / 2.,
        };
        Some(Map { from, scale })
    }

    /// Where `part` of the canvas shows, from the minimap's top left corner.
    pub fn bounds(self, part: Rect) -> Bounds<Pixels> {
        let Place { x, y } = part.middle();
        let side = |units: f64| px((units * self.scale).max(LEAST) as f32);
        let middle = point(
            px(((x - self.from.x) * self.scale) as f32),
            px(((y - self.from.y) * self.scale) as f32),
        );
        Bounds::centered_at(middle, size(side(part.w), side(part.h)))
    }

    /// The canvas's place under `at`, a point from the minimap's top left corner.
    pub fn place(self, at: Point<Pixels>) -> Place {
        Place {
            x: self.from.x + f64::from(at.x) / self.scale,
            y: self.from.y + f64::from(at.y) / self.scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VISIBLE: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 1200.,
        h: 800.,
    };

    fn agent(x: f64, y: f64) -> Rect {
        Rect::agent(Place { x, y })
    }

    #[test]
    fn should_show_every_node_and_what_is_in_view_inside_its_edges() {
        let nodes = [agent(-3000., 200.), agent(900., 2400.)];

        let map = Map::of(nodes, VISIBLE).expect("a map");

        let inside = Bounds::new(Point::default(), SIZE).inset(INSET - px(0.01));
        for part in nodes.into_iter().chain([VISIBLE]) {
            let bounds = map.bounds(part);
            assert!(bounds.is_contained_within(&inside), "{part:?}: {bounds:?}");
        }
    }

    #[test]
    fn should_find_the_place_under_a_point_again() {
        let map = Map::of([agent(-3000., 200.)], VISIBLE).expect("a map");

        let middle = map.place(map.bounds(VISIBLE).center());

        let off = (middle.x - 600.).abs().max((middle.y - 400.).abs());
        assert!(off < 0.1, "{middle:?}");
    }

    #[test]
    fn should_keep_a_far_node_big_enough_to_see() {
        let far = [agent(0., 0.), agent(900_000., 0.)];

        let bounds = Map::of(far, VISIBLE).expect("a map").bounds(far[1]);

        assert_eq!(bounds.size, size(px(3.), px(3.)));
    }

    #[test]
    fn should_not_show_with_no_nodes() {
        assert_eq!(Map::of([], VISIBLE), None);
    }
}
