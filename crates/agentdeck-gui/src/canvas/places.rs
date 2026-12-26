//! Where a canvas's nodes are, in its units, and where a new one goes (spec §15).

/// An agent's node: the size of its live terminal, whatever is drawn there.
pub const AGENT_W: f64 = 600.;

/// Its height.
pub const AGENT_H: f64 = 392.;

/// The room a node placed for the user keeps from the others.
const GAP: f64 = 40.;

/// A place on the canvas: a node's top left corner, or any other point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// Units right of the canvas's origin.
    pub x: f64,
    /// Units below it.
    pub y: f64,
}

/// A part of the canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub w: f64,
    /// Its height.
    pub h: f64,
}

impl Rect {
    /// The node of the agent at `place`.
    pub fn agent(place: Place) -> Rect {
        Rect {
            x: place.x,
            y: place.y,
            w: AGENT_W,
            h: AGENT_H,
        }
    }

    /// Its middle.
    pub fn middle(self) -> Place {
        Place {
            x: self.x + self.w / 2.,
            y: self.y + self.h / 2.,
        }
    }

    /// Whether the two overlap; sharing an edge isn't overlapping.
    pub fn overlaps(self, other: Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    /// The least that holds both.
    fn union(self, other: Rect) -> Rect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }
}

/// The least that holds every one of `nodes`; `None` with none.
pub fn around(nodes: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    nodes.into_iter().reduce(Rect::union)
}

/// The free place for an agent whose node's middle is nearest `middle`, [`GAP`] clear of every
/// one of `taken`. Of two as near, the lower one, then the one further right.
pub fn free_spot(middle: Place, taken: &[Rect]) -> Place {
    let ideal = Place {
        x: middle.x - AGENT_W / 2.,
        y: middle.y - AGENT_H / 2.,
    };
    // The nearest free place is the ideal one, or lines up with it or with a taken node's edge
    // on each axis: only those need trying.
    let xs: Vec<f64> = (std::iter::once(ideal.x))
        .chain((taken.iter()).flat_map(|t| [t.x + t.w + GAP, t.x - GAP - AGENT_W]))
        .collect();
    let ys: Vec<f64> = (std::iter::once(ideal.y))
        .chain((taken.iter()).flat_map(|t| [t.y + t.h + GAP, t.y - GAP - AGENT_H]))
        .collect();
    let free = |place: &Place| {
        let node = Rect {
            x: place.x - GAP,
            y: place.y - GAP,
            w: AGENT_W + 2. * GAP,
            h: AGENT_H + 2. * GAP,
        };
        !taken.iter().any(|taken| taken.overlaps(node))
    };
    let far = |place: &Place| (place.x - ideal.x).powi(2) + (place.y - ideal.y).powi(2);
    (xs.iter())
        .flat_map(|x| ys.iter().map(|y| Place { x: *x, y: *y }))
        .filter(free)
        .min_by(|a, b| {
            (far(a).total_cmp(&far(b)))
                .then(b.y.total_cmp(&a.y))
                .then(b.x.total_cmp(&a.x))
        })
        // Right of them all is always free.
        .unwrap_or(ideal)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: Place = Place { x: 0., y: 0. };

    /// `n` agents placed one after the other around the origin.
    fn placed(n: usize) -> Vec<Rect> {
        let mut taken = Vec::new();
        for _ in 0..n {
            taken.push(Rect::agent(free_spot(ORIGIN, &taken)));
        }
        taken
    }

    mod free_spot {
        use super::*;

        #[test]
        fn should_put_the_first_in_the_middle() {
            let place = free_spot(Place { x: 1000., y: 500. }, &[]);

            assert_eq!(place, Place { x: 700., y: 304. });
        }

        #[test]
        fn should_put_the_next_below_then_above_then_beside() {
            let places: Vec<Place> = (placed(4).iter())
                .map(|node| Place {
                    x: node.x + AGENT_W / 2.,
                    y: node.y + AGENT_H / 2.,
                })
                .collect();

            assert_eq!(
                places,
                [
                    ORIGIN,
                    Place { x: 0., y: 432. },
                    Place { x: 0., y: -432. },
                    Place { x: 640., y: 0. },
                ]
            );
        }

        #[test]
        fn should_keep_every_node_clear_of_the_others() {
            let nodes = placed(24);

            for (at, node) in nodes.iter().enumerate() {
                let roomy = Rect {
                    x: node.x - GAP + 1.,
                    y: node.y - GAP + 1.,
                    w: node.w + 2. * GAP - 2.,
                    h: node.h + 2. * GAP - 2.,
                };
                let clash = (nodes.iter().enumerate())
                    .find(|(other, rect)| *other != at && rect.overlaps(roomy));
                assert_eq!(clash, None, "node {at}");
            }
        }

        #[test]
        fn should_find_the_gap_between_nodes_the_user_put_anywhere() {
            // A gap just wide enough between two nodes, a little right of the middle.
            let left = Rect::agent(Place { x: -900., y: -196. });
            let right = Rect::agent(Place { x: 400., y: -196. });

            let place = free_spot(ORIGIN, &[left, right]);

            assert_eq!(place, Place { x: -260., y: -196. });
        }
    }

    mod around {
        use super::*;

        #[test]
        fn should_hold_every_node() {
            let nodes = [
                Rect::agent(ORIGIN),
                Rect::agent(Place { x: -100., y: 700. }),
            ];

            let all = around(nodes).expect("two nodes");

            assert_eq!((all.x, all.y, all.w, all.h), (-100., 0., 700., 1092.));
            assert_eq!(around([]), None);
        }
    }
}
