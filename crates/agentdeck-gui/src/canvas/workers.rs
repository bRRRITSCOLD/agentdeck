//! An orchestrator's workers (spec §16): the agents it can post to in a channel, counted for its
//! card. Nothing about them is stored; they follow from the panes and the channels.

use agentdeck_client::types::{Channel, Pane};
use agentdeck_core::{AgentState, ChannelRole};
use gpui::SharedString;

use super::card;
use super::view::role_in;
use crate::overview::AgentCounts;

/// An orchestrator's workers, counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Workers {
    /// Those that work and those that wait for the user.
    pub agents: AgentCounts,
    /// All of them.
    pub total: usize,
}

impl Workers {
    /// The workers of `pane`'s agent among its Workspace's `panes`, by its `channels`; `None`
    /// unless it is an orchestrator.
    pub fn of(pane: &Pane, panes: &[Pane], channels: &[Channel]) -> Option<Workers> {
        if !pane.orchestrator {
            return None;
        }
        let posts_to: Vec<&Channel> = (channels.iter())
            .filter(|channel| role_in(channel, pane.id) == Some(ChannelRole::Member))
            .collect();
        let mut workers = Workers::default();
        for other in panes {
            let shares = || (posts_to.iter()).any(|channel| role_in(channel, other.id).is_some());
            // Itself is left out as every orchestrator is.
            if other.orchestrator || card::agent(other).is_none() || !shares() {
                continue;
            }
            workers.total += 1;
            match other.state {
                AgentState::Working => workers.agents.working += 1,
                AgentState::Blocked => workers.agents.blocked += 1,
                _ => {}
            }
        }
        Some(workers)
    }

    /// What the card says in place of the counts while they are all 0.
    pub fn note(&self) -> Option<SharedString> {
        if self.agents != AgentCounts::default() {
            return None;
        }
        Some(match self.total {
            0 => "No workers yet".into(),
            1 => "1 worker".into(),
            total => format!("{total} workers").into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use agentdeck_core::{Agent, AgentState};

    use super::super::view::tests::{LISTENER, MEMBER, agent, channel};
    use super::*;
    use crate::overview::fixtures::id;
    use crate::pane::fixtures::shell_pane;

    fn orchestrator(n: u32) -> Pane {
        Pane {
            orchestrator: true,
            ..agent(n, "lead")
        }
    }

    fn in_state(n: u32, state: AgentState) -> Pane {
        Pane {
            state,
            ..agent(n, "worker")
        }
    }

    /// How many workers pane 1's agent, an orchestrator, has beside `others`.
    fn total(others: &[Pane], channels: &[Channel]) -> usize {
        let mut panes = vec![orchestrator(1)];
        panes.extend_from_slice(others);
        let workers = Workers::of(&panes[0], &panes, channels);
        workers.expect("an orchestrator").total
    }

    mod of {
        use super::*;

        #[test]
        fn should_count_the_agents_it_shares_a_channel_with() {
            let others = [agent(2, "a"), agent(3, "b"), agent(4, "elsewhere")];
            let channels = [
                channel(5, "impl", &[(1, MEMBER), (2, MEMBER), (3, LISTENER)]),
                channel(6, "review", &[(4, MEMBER)]),
            ];

            assert_eq!(total(&others, &channels), 2);
        }

        #[test]
        fn should_count_one_once_however_many_channels_it_shares() {
            let channels = [
                channel(5, "impl", &[(1, MEMBER), (2, MEMBER)]),
                channel(6, "review", &[(1, MEMBER), (2, LISTENER)]),
            ];

            assert_eq!(total(&[agent(2, "a")], &channels), 1);
        }

        #[test]
        fn should_count_none_where_it_only_listens() {
            let channels = [channel(5, "impl", &[(1, LISTENER), (2, MEMBER)])];

            assert_eq!(total(&[agent(2, "a")], &channels), 0);
        }

        #[test]
        fn should_leave_out_another_orchestrator() {
            let others = [orchestrator(2), agent(3, "a")];
            let channels = [channel(5, "impl", &[(1, MEMBER), (2, MEMBER), (3, MEMBER)])];

            assert_eq!(total(&others, &channels), 1);
        }

        #[test]
        fn should_leave_out_a_shell_until_it_hosts_an_agent_again() {
            let shell = shell_pane(2, id(1));
            let hosting = Pane {
                hosted_agent: Some(Agent::Codex),
                ..shell.clone()
            };
            let channels = [channel(5, "impl", &[(1, MEMBER), (2, MEMBER)])];

            assert_eq!(total(&[shell], &channels), 0);
            assert_eq!(total(&[hosting], &channels), 1);
        }

        #[test]
        fn should_count_those_that_work_and_those_that_are_blocked() {
            let panes = [
                orchestrator(1),
                in_state(2, AgentState::Working),
                in_state(3, AgentState::Working),
                in_state(4, AgentState::Blocked),
                in_state(6, AgentState::Idle),
                // Its own state, and another's elsewhere, aren't its workers'.
                in_state(7, AgentState::Working),
            ];
            let members = [1, 2, 3, 4, 6].map(|pane| (pane, MEMBER));

            let workers = Workers::of(&panes[0], &panes, &[channel(5, "impl", &members)]);

            let agents = AgentCounts {
                working: 2,
                blocked: 1,
            };
            assert_eq!(workers, Some(Workers { agents, total: 4 }));
        }

        #[test]
        fn should_be_none_for_an_agent_that_isnt_an_orchestrator() {
            let panes = [agent(1, "a"), agent(2, "b")];
            let channels = [channel(5, "impl", &[(1, MEMBER), (2, MEMBER)])];

            assert_eq!(Workers::of(&panes[0], &panes, &channels), None);
        }
    }

    mod note {
        use super::*;

        fn note(total: usize, blocked: usize) -> Option<String> {
            let agents = AgentCounts {
                blocked,
                ..Default::default()
            };
            Some(Workers { agents, total }.note()?.to_string())
        }

        #[test]
        fn should_say_how_many_there_are_when_none_works_or_is_blocked() {
            assert_eq!(note(3, 0).as_deref(), Some("3 workers"));
            assert_eq!(note(1, 0).as_deref(), Some("1 worker"));
            assert_eq!(note(0, 0).as_deref(), Some("No workers yet"));
        }

        #[test]
        fn should_leave_it_to_the_counts_otherwise() {
            assert_eq!(note(3, 1), None);
        }
    }
}
