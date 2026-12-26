//! What is selected on the canvas (spec §15): nothing, one channel's hub, or any number of
//! agents' cards. A hub is only ever selected alone.

use agentdeck_core::{ChannelId, PaneId};

use super::places::Node;

/// What is selected.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Selection {
    /// Nothing.
    #[default]
    Nothing,
    /// This channel's hub.
    Channel(ChannelId),
    /// These agents' cards, at least one, in the order they were selected.
    Agents(Vec<PaneId>),
}

impl From<Node> for Selection {
    fn from(node: Node) -> Self {
        match node {
            Node::Agent(pane) => Selection::Agents(vec![pane]),
            Node::Channel(channel) => Selection::Channel(channel),
        }
    }
}

impl Selection {
    /// Whether `node` is selected, alone or with others.
    pub fn has(&self, node: Node) -> bool {
        match (self, node) {
            (Selection::Channel(channel), Node::Channel(other)) => *channel == other,
            (Selection::Agents(panes), Node::Agent(pane)) => panes.contains(&pane),
            _ => false,
        }
    }

    /// The one node selected; `None` with several, or none.
    pub fn only(&self) -> Option<Node> {
        match self {
            Selection::Channel(channel) => Some(Node::Channel(*channel)),
            Selection::Agents(panes) => match panes[..] {
                [pane] => Some(Node::Agent(pane)),
                _ => None,
            },
            Selection::Nothing => None,
        }
    }

    /// The node selected last.
    pub fn last(&self) -> Option<Node> {
        match self {
            Selection::Channel(channel) => Some(Node::Channel(*channel)),
            Selection::Agents(panes) => panes.last().map(|pane| Node::Agent(*pane)),
            Selection::Nothing => None,
        }
    }

    /// The agents selected.
    pub fn agents(&self) -> &[PaneId] {
        match self {
            Selection::Agents(panes) => panes,
            Selection::Nothing | Selection::Channel(_) => &[],
        }
    }

    /// With `node`'s card added, or taken out if it was in, as a Shift-click does. A hub, which
    /// is only selected alone, replaces the rest, and is replaced by a card.
    pub fn toggled(&self, node: Node) -> Selection {
        match (self, node) {
            (Selection::Agents(panes), Node::Agent(pane)) => {
                let mut panes = panes.clone();
                match panes.iter().position(|other| *other == pane) {
                    Some(at) => {
                        panes.remove(at);
                    }
                    None => panes.push(pane),
                }
                Selection::of_agents(panes)
            }
            _ => node.into(),
        }
    }

    /// Without the nodes `gone` says went.
    pub fn without(&self, gone: impl Fn(Node) -> bool) -> Selection {
        match self {
            Selection::Agents(panes) => {
                let left = panes.iter().filter(|pane| !gone(Node::Agent(**pane)));
                Selection::of_agents(left.copied().collect())
            }
            Selection::Channel(channel) if gone(Node::Channel(*channel)) => Selection::Nothing,
            kept => kept.clone(),
        }
    }

    fn of_agents(panes: Vec<PaneId>) -> Selection {
        match panes.is_empty() {
            true => Selection::Nothing,
            false => Selection::Agents(panes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overview::fixtures::id;

    fn card(n: u32) -> Node {
        Node::Agent(id(n))
    }

    fn hub(n: u32) -> Node {
        Node::Channel(id(n))
    }

    mod toggled {
        use super::*;

        #[test]
        fn should_add_a_card_then_take_it_out() {
            let one = Selection::from(card(1));

            let two = one.toggled(card(2));
            assert_eq!(two.agents(), [id(1), id(2)]);
            assert_eq!((two.only(), two.last()), (None, Some(card(2))));
            assert_eq!(two.toggled(card(2)), one);
            assert_eq!(one.toggled(card(1)), Selection::Nothing);
        }

        #[test]
        fn should_only_ever_hold_a_hub_alone() {
            let cards = Selection::from(card(1)).toggled(card(2));

            assert_eq!(cards.toggled(hub(5)), Selection::Channel(id(5)));
            let card = Selection::Channel(id(5)).toggled(card(1));
            assert_eq!(card.agents(), [id(1)]);
        }
    }

    mod without {
        use super::*;

        #[test]
        fn should_drop_what_went_and_keep_the_rest() {
            let cards = Selection::from(card(1)).toggled(card(2));

            assert_eq!(
                cards.without(|node| node == card(1)),
                Selection::from(card(2))
            );
            assert_eq!(cards.without(|_| true), Selection::Nothing);
            let hub = Selection::Channel(id(5));
            assert_eq!(hub.without(|node| node == card(5)), hub);
            assert_eq!(hub.without(|_| true), Selection::Nothing);
        }
    }
}
