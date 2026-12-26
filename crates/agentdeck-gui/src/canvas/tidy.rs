//! Where Tidy puts a canvas's nodes (spec §15): each channel's hub with its members in columns
//! beside it, channels that share agents side by side with those between them, and the agents in
//! no channel in rows below. It looks only at who is in what, so tidying twice changes nothing.

use agentdeck_core::{ChannelId, PaneId};

use super::places::{AGENT_H, AGENT_W, GAP, HUB_H, HUB_W, Node, Place, Rect, around};

/// The room edges get between a hub and the agents beside it.
const LANE: f64 = 80.;

/// The room between one block of nodes and the next.
const BLOCK_GAP: f64 = 120.;

/// How much wider than high it all is at best: about as a window's canvas is.
const ASPECT: f64 = 1.6;

/// A channel, and the agents in it that have a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Members {
    /// The channel.
    pub channel: ChannelId,
    /// Its agents' panes.
    pub panes: Vec<PaneId>,
}

impl Members {
    fn has(&self, pane: PaneId) -> bool {
        self.panes.contains(&pane)
    }

    fn shares_with(&self, other: &Members) -> bool {
        self.panes.iter().any(|pane| other.has(*pane))
    }
}

/// Nodes placed together, from its top left corner at the origin.
struct Block {
    nodes: Vec<(Node, Place)>,
    w: f64,
    h: f64,
}

/// A place for each of `agents` and each of `channels`' hubs, none overlapping, the middle of
/// them all at the canvas's origin. `agents` and `channels` are in the order they are shown.
pub fn tidied(agents: &[PaneId], channels: &[Members]) -> Vec<(Node, Place)> {
    let blocks: Vec<Block> = (joined(channels).iter())
        .map(|group| block(agents, group))
        .collect();
    let loose: Vec<PaneId> = (agents.iter())
        .filter(|pane| !channels.iter().any(|channel| channel.has(**pane)))
        .copied()
        .collect();
    let row = row_width(&blocks, loose.len());

    let mut nodes = Vec::new();
    // Blocks left to right, starting another row once one doesn't fit.
    let (mut x, mut y, mut row_h) = (0., 0., 0f64);
    for block in blocks {
        if x > 0. && x + block.w > row {
            (x, y, row_h) = (0., y + row_h + BLOCK_GAP, 0.);
        }
        nodes.extend((block.nodes.into_iter()).map(|(node, at)| (node, moved(at, x, y))));
        x += block.w + BLOCK_GAP;
        row_h = row_h.max(block.h);
    }
    if !nodes.is_empty() {
        y += row_h + BLOCK_GAP;
    }
    let across = (((row + GAP) / (AGENT_W + GAP)).round() as usize).max(1);
    for (at, pane) in loose.into_iter().enumerate() {
        let (column, line) = ((at % across) as f64, (at / across) as f64);
        let place = Place {
            x: column * (AGENT_W + GAP),
            y: y + line * (AGENT_H + GAP),
        };
        nodes.push((Node::Agent(pane), place));
    }

    let rects = nodes.iter().map(|(node, place)| node.rect(*place));
    let middle = around(rects).map_or(Place { x: 0., y: 0. }, Rect::middle);
    for (_, place) in &mut nodes {
        let Place { x, y } = moved(*place, -middle.x, -middle.y);
        *place = Place {
            x: x.round(),
            y: y.round(),
        };
    }
    nodes
}

fn moved(place: Place, x: f64, y: f64) -> Place {
    Place {
        x: place.x + x,
        y: place.y + y,
    }
}

/// How wide a row of blocks, and of `loose` agents, may be for it all to be about [`ASPECT`].
fn row_width(blocks: &[Block], loose: usize) -> f64 {
    let area: f64 = (blocks.iter())
        .map(|block| (block.w + BLOCK_GAP) * (block.h + BLOCK_GAP))
        .sum();
    let area = area + loose as f64 * (AGENT_W + GAP) * (AGENT_H + GAP);
    let widest = blocks.iter().map(|block| block.w).fold(0., f64::max);
    (area * ASPECT).sqrt().max(widest)
}

/// `channels` in groups that share agents, each in the order its hubs go from left to right:
/// from one that shares with the fewest others, each next to one it shares with if it can be.
fn joined(channels: &[Members]) -> Vec<Vec<&Members>> {
    let mut left: Vec<&Members> = channels.iter().collect();
    let mut groups = Vec::new();
    while let Some(first) = left.first() {
        // All that the first one leads to.
        let mut group = vec![*first];
        loop {
            let more: Vec<&Members> = (left.iter().copied())
                .filter(|channel| !group.contains(channel))
                .filter(|channel| group.iter().any(|other| channel.shares_with(other)))
                .collect();
            if more.is_empty() {
                break;
            }
            group.extend(more);
        }
        left.retain(|channel| !group.contains(channel));

        let shares = |channel: &Members| group.iter().filter(|c| channel.shares_with(c)).count();
        let start = (group.iter().copied())
            .min_by_key(|channel| shares(channel))
            .expect("a group has a channel");
        let mut rest: Vec<&Members> = (group.iter().copied()).filter(|c| *c != start).collect();
        let mut ordered = vec![start];
        while !rest.is_empty() {
            let next = (ordered.iter().rev())
                .find_map(|last| rest.iter().position(|channel| channel.shares_with(last)))
                .unwrap_or(0);
            ordered.push(rest.remove(next));
        }
        groups.push(ordered);
    }
    groups
}

/// `group`'s hubs in a row, with its agents in columns before, between and after them: one in
/// several channels after the first of its hubs, one in a single channel in the shorter column
/// beside its hub.
fn block(agents: &[PaneId], group: &[&Members]) -> Block {
    let mut columns: Vec<Vec<PaneId>> = vec![Vec::new(); group.len() + 1];
    let mut single = Vec::new();
    for pane in agents {
        let mut hubs = (group.iter().enumerate())
            .filter(|(_, channel)| channel.has(*pane))
            .map(|(hub, _)| hub);
        match (hubs.next(), hubs.next()) {
            (Some(first), Some(_)) => columns[first + 1].push(*pane),
            (Some(only), None) => single.push((only, *pane)),
            (None, _) => {}
        }
    }
    for (hub, pane) in single {
        let beside = match columns[hub].len() <= columns[hub + 1].len() {
            true => hub,
            false => hub + 1,
        };
        columns[beside].push(pane);
    }

    let height = |rows: usize| rows as f64 * (AGENT_H + GAP) - GAP;
    let longest = columns.iter().map(Vec::len).max().unwrap_or(0);
    let h = height(longest).max(HUB_H);
    let mut nodes = Vec::new();
    let mut x = 0.;
    for (at, column) in columns.iter().enumerate() {
        let top = (h - height(column.len())) / 2.;
        for (row, pane) in column.iter().enumerate() {
            let y = top + row as f64 * (AGENT_H + GAP);
            nodes.push((Node::Agent(*pane), Place { x, y }));
        }
        if !column.is_empty() {
            x += AGENT_W;
        }
        if let Some(channel) = group.get(at) {
            // No lane outside a hub with no agents on that side.
            x += if x > 0. { LANE } else { 0. };
            let place = Place {
                x: x + HUB_W / 2.,
                y: h / 2.,
            };
            nodes.push((Node::Channel(channel.channel), place));
            x += HUB_W;
            let last = columns[at + 1..].iter().all(Vec::is_empty) && at + 1 == group.len();
            x += if last { 0. } else { LANE };
        }
    }
    Block { nodes, w: x, h }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::fixtures::id;

    fn panes(numbers: impl IntoIterator<Item = u32>) -> Vec<PaneId> {
        numbers.into_iter().map(id).collect()
    }

    fn channel(n: u32, members: impl IntoIterator<Item = u32>) -> Members {
        Members {
            channel: id(n),
            panes: panes(members),
        }
    }

    fn agent_at(nodes: &[(Node, Place)], n: u32) -> Rect {
        rect_of(nodes, Node::Agent(id(n)))
    }

    fn hub_at(nodes: &[(Node, Place)], n: u32) -> Rect {
        rect_of(nodes, Node::Channel(id(n)))
    }

    fn rect_of(nodes: &[(Node, Place)], node: Node) -> Rect {
        let place = nodes.iter().find(|(other, _)| *other == node);
        node.rect(place.expect("a place").1)
    }

    /// Fails if any two of `nodes` overlap, or a node is placed twice.
    fn assert_clear(nodes: &[(Node, Place)]) {
        for (at, (node, place)) in nodes.iter().enumerate() {
            for (other, elsewhere) in &nodes[at + 1..] {
                assert_ne!(node, other);
                let clash = node.rect(*place).overlaps(other.rect(*elsewhere));
                assert!(!clash, "{node:?} over {other:?}");
            }
        }
    }

    mod tidied {
        use super::*;

        #[test]
        fn should_never_overlap_nodes() {
            // Every way four channels can share three agents, beside two in none.
            for bits in 0u32..1 << 12 {
                let channels: Vec<Members> = (0..4)
                    .map(|c| channel(100 + c, (0..3).filter(|a| bits >> (c * 3 + a) & 1 == 1)))
                    .collect();

                let nodes = tidied(&panes(0..5), &channels);

                assert_eq!(nodes.len(), 9, "{bits:b}");
                assert_clear(&nodes);
            }
        }

        #[test]
        fn should_put_many_agents_and_channels_clear_of_each_other() {
            let channels: Vec<Members> = (0..8)
                .map(|c| channel(100 + c, (0..40).filter(|a| (a * 7 + c) % 11 == 0)))
                .collect();

            let nodes = tidied(&panes(0..40), &channels);

            assert_eq!(nodes.len(), 48);
            assert_clear(&nodes);
        }

        #[test]
        fn should_put_the_middle_of_it_all_at_the_origin() {
            let nodes = tidied(&panes([1, 2, 3]), &[channel(9, [1, 2])]);

            let all = around(nodes.iter().map(|(node, place)| node.rect(*place)));
            let middle = all.expect("nodes").middle();
            assert!(middle.x.abs() <= 1. && middle.y.abs() <= 1., "{middle:?}");
        }

        #[test]
        fn should_place_nothing_on_an_empty_canvas() {
            assert_eq!(tidied(&[], &[]), []);
        }
    }

    mod channels {
        use super::*;

        #[test]
        fn should_put_a_channels_members_on_both_sides_of_its_hub() {
            let nodes = tidied(&panes([1, 2, 3, 4]), &[channel(9, [1, 2, 3, 4])]);

            let hub = hub_at(&nodes, 9);
            let left = (1..5).filter(|n| agent_at(&nodes, *n).x < hub.x).count();
            assert_eq!(left, 2);
        }

        #[test]
        fn should_put_agents_two_channels_share_between_their_hubs() {
            // The design's: lead in impl, three in both, one more in review.
            let channels = [channel(8, [1, 2, 3, 4]), channel(9, [2, 3, 4, 5])];

            let nodes = tidied(&panes([1, 2, 3, 4, 5]), &channels);

            let x = |rect: Rect| rect.x;
            let (implementing, review) = (x(hub_at(&nodes, 8)), x(hub_at(&nodes, 9)));
            assert!(x(agent_at(&nodes, 1)) < implementing);
            for shared in [2, 3, 4] {
                let shared = x(agent_at(&nodes, shared));
                assert!(implementing < shared && shared < review);
            }
            assert!(review < x(agent_at(&nodes, 5)));
        }

        #[test]
        fn should_keep_a_chain_of_channels_in_its_order() {
            // 7 shares with both others, though it comes first.
            let channels = [channel(7, [1, 2]), channel(8, [1]), channel(9, [2])];

            let nodes = tidied(&panes([1, 2]), &channels);

            let (a, b, c) = (hub_at(&nodes, 8), hub_at(&nodes, 7), hub_at(&nodes, 9));
            assert!(a.x < b.x && b.x < c.x);
        }
    }

    mod loose {
        use super::*;

        #[test]
        fn should_put_agents_in_no_channel_in_rows_below() {
            let nodes = tidied(&panes(1..8), &[channel(9, [1, 2])]);

            let joined = agent_at(&nodes, 1).y + AGENT_H;
            for loose in 3..8 {
                assert!(agent_at(&nodes, loose).y > joined, "{loose}");
            }
            assert_eq!(agent_at(&nodes, 3).y, agent_at(&nodes, 4).y);
        }

        #[test]
        fn should_fill_a_wide_shape_with_no_channels() {
            for (count, across) in [(1, 1), (2, 2), (4, 2), (6, 3), (10, 3)] {
                let nodes = tidied(&panes(0..count), &[]);
                let top = agent_at(&nodes, 0).y;
                let row = (0..count).filter(|n| agent_at(&nodes, *n).y == top);
                assert_eq!(row.count(), across, "{count} agents");
            }
        }
    }
}
