//! A pane's published state over time: settling, the done/idle turn and exit (spec §7).

use std::time::Duration;

use super::AgentState;
use super::rules::{Observation, RuleSet};

/// Turns a stream of observations into published states. Time is passed in, as a monotonic
/// offset from any origin the caller picks, so nothing here reads a clock.
///
/// - A new state is published only once it has held for the rules' settle time, so a short
///   flicker publishes nothing.
/// - `working` turning `idle` publishes `done`, which holds until [`StateTracker::focus`] or
///   until the screen shows another state. It publishes `idle` instead under a shell's own
///   rules ([`RuleSet::for_shell`]), and for a resumed agent ([`StateTracker::resumed`])
///   before its first prompt.
/// - [`StateTracker::exit`] publishes `exited` at once, and nothing is published after it.
#[derive(Debug, Clone)]
pub struct StateTracker {
    rules: RuleSet,
    published: AgentState,
    pending: Option<(AgentState, Duration)>,
    /// Whether the agent is resuming a session and hasn't reached its first prompt yet.
    resuming: bool,
}

impl StateTracker {
    /// A tracker for a pane that has published nothing yet: its state is `unknown`.
    pub fn new(rules: RuleSet) -> Self {
        Self {
            rules,
            published: AgentState::Unknown,
            pending: None,
            resuming: false,
        }
    }

    /// This tracker, for an agent resuming a session (spec §7, done vs idle): what it prints
    /// before its first prompt redraws the session and is no turn, so until the pane first
    /// reads `idle` or `blocked`, working → idle publishes `idle`, not `done`.
    pub fn resumed(mut self) -> Self {
        self.resuming = true;
        self
    }

    /// The last published state.
    pub fn state(&self) -> AgentState {
        self.published
    }

    /// What the agent last wrote on the screen `rows`, under the rules running now and in the
    /// published state ([`RuleSet::last_line`]).
    pub fn last_line(&self, rows: &[String]) -> Option<String> {
        self.rules.last_line(self.published, rows)
    }

    /// Reads one observation taken at `now`. Returns the state when it publishes a new one.
    pub fn observe(&mut self, observation: &Observation, now: Duration) -> Option<AgentState> {
        if self.published == AgentState::Exited {
            return None;
        }
        let seen = match self.rules.evaluate(observation) {
            // Idle is what a done pane's screen shows; done holds until something else does.
            AgentState::Idle if self.published == AgentState::Done => AgentState::Done,
            seen => seen,
        };
        if seen == self.published {
            self.pending = None;
            return None;
        }
        let since = match self.pending {
            Some((pending, since)) if pending == seen => since,
            _ => now,
        };
        self.pending = Some((seen, since));
        if now.saturating_sub(since) < self.rules.settle() {
            return None;
        }
        let next = match (self.published, seen) {
            (AgentState::Working, AgentState::Idle) if self.rules.has_turns() && !self.resuming => {
                AgentState::Done
            }
            (_, seen) => seen,
        };
        Some(self.publish(next))
    }

    /// Runs `rules` from now on, as when an agent starts or stops being hosted in a shell
    /// pane (spec §7): the state starts over at `unknown`, so what the old rules saw can't turn
    /// into a `done` under the new ones. With `resuming`, the agent they are for is resuming a
    /// session, as [`StateTracker::resumed`]; otherwise it isn't, whatever the old one was.
    /// Returns `unknown` when the published state changed. An exited pane stays exited.
    pub fn switch_rules(&mut self, rules: RuleSet, resuming: bool) -> Option<AgentState> {
        self.rules = rules;
        self.pending = None;
        self.resuming = resuming;
        let starts_over = !matches!(self.published, AgentState::Unknown | AgentState::Exited);
        starts_over.then(|| self.publish(AgentState::Unknown))
    }

    /// The user focused the pane: a `done` pane turns `idle`. Returns the state when it changed.
    pub fn focus(&mut self) -> Option<AgentState> {
        (self.published == AgentState::Done).then(|| self.publish(AgentState::Idle))
    }

    /// The process died. Returns `exited` the first time.
    pub fn exit(&mut self) -> Option<AgentState> {
        (self.published != AgentState::Exited).then(|| self.publish(AgentState::Exited))
    }

    fn publish(&mut self, state: AgentState) -> AgentState {
        if matches!(state, AgentState::Idle | AgentState::Blocked) {
            self.resuming = false;
        }
        self.published = state;
        self.pending = None;
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = r#"
agent = "test"

[[rule]]
state = "blocked"
contains = ["Esc to cancel"]

[[rule]]
state = "working"
title_regex = '^◐'

[[rule]]
state = "idle"
title_regex = '^✳'

[settle]
min_ms = 400
"#;

    fn tracker() -> StateTracker {
        StateTracker::new(RuleSet::from_toml(RULES).expect("parse"))
    }

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn working() -> Observation {
        Observation {
            title: "◐ agent".to_owned(),
            ..Observation::default()
        }
    }

    fn idle() -> Observation {
        Observation {
            title: "✳ agent".to_owned(),
            ..Observation::default()
        }
    }

    fn blocked() -> Observation {
        Observation {
            rows: vec!["Enter to confirm · Esc to cancel".to_owned()],
            ..idle()
        }
    }

    /// Holds `observation` from `at` until the settle time has passed, as the daemon's ticks would.
    fn settle(
        tracker: &mut StateTracker,
        observation: &Observation,
        at: u64,
    ) -> Option<AgentState> {
        tracker.observe(observation, ms(at));
        tracker.observe(observation, ms(at + 400))
    }

    mod state_tracker {
        use super::*;

        mod settle_time {
            use super::*;

            #[test]
            fn should_start_unknown() {
                assert_eq!(tracker().state(), AgentState::Unknown);
            }

            #[test]
            fn should_not_publish_a_state_younger_than_settle() {
                let mut tracker = tracker();
                assert_eq!(tracker.observe(&working(), ms(0)), None);
                assert_eq!(tracker.observe(&working(), ms(399)), None);
                assert_eq!(tracker.state(), AgentState::Unknown);
            }

            #[test]
            fn should_publish_a_state_once_it_has_held_for_settle() {
                let mut tracker = tracker();
                tracker.observe(&working(), ms(0));
                assert_eq!(
                    tracker.observe(&working(), ms(400)),
                    Some(AgentState::Working)
                );
                assert_eq!(tracker.observe(&working(), ms(900)), None);
            }

            #[test]
            fn should_drop_a_flicker_shorter_than_settle() {
                let mut tracker = tracker();
                settle(&mut tracker, &working(), 0);
                assert_eq!(tracker.observe(&blocked(), ms(1_000)), None);
                assert_eq!(tracker.observe(&working(), ms(1_200)), None);
                assert_eq!(tracker.observe(&blocked(), ms(1_300)), None);
                assert_eq!(tracker.observe(&blocked(), ms(1_699)), None);
                assert_eq!(tracker.state(), AgentState::Working);
            }

            #[test]
            fn should_publish_at_once_with_a_zero_settle() {
                let rules = RULES.replace("min_ms = 400", "min_ms = 0");
                let mut tracker = StateTracker::new(RuleSet::from_toml(&rules).expect("parse"));
                assert_eq!(
                    tracker.observe(&blocked(), ms(0)),
                    Some(AgentState::Blocked)
                );
            }
        }

        mod done {
            use super::*;

            fn done_tracker() -> StateTracker {
                let mut tracker = tracker();
                settle(&mut tracker, &working(), 0);
                tracker
            }

            #[test]
            fn should_publish_done_when_working_turns_idle() {
                let mut tracker = done_tracker();
                assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Done));
            }

            #[test]
            fn should_stay_done_while_the_screen_reads_idle() {
                let mut tracker = done_tracker();
                settle(&mut tracker, &idle(), 1_000);
                assert_eq!(settle(&mut tracker, &idle(), 5_000), None);
                assert_eq!(tracker.state(), AgentState::Done);
            }

            #[test]
            fn should_turn_idle_on_focus() {
                let mut tracker = done_tracker();
                settle(&mut tracker, &idle(), 1_000);
                assert_eq!(tracker.focus(), Some(AgentState::Idle));
                assert_eq!(settle(&mut tracker, &idle(), 2_000), None);
                assert_eq!(tracker.state(), AgentState::Idle);
            }

            #[test]
            fn should_turn_working_on_a_new_prompt() {
                let mut tracker = done_tracker();
                settle(&mut tracker, &idle(), 1_000);
                assert_eq!(
                    settle(&mut tracker, &working(), 2_000),
                    Some(AgentState::Working)
                );
            }

            #[test]
            fn should_ignore_focus_when_not_done() {
                let mut tracker = done_tracker();
                assert_eq!(tracker.focus(), None);
                assert_eq!(tracker.state(), AgentState::Working);
            }

            #[test]
            fn should_publish_idle_not_done_when_blocked_turns_idle() {
                let mut tracker = tracker();
                settle(&mut tracker, &blocked(), 0);
                assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Idle));
            }

            mod under_a_shells_rules {
                use super::*;

                fn shell_rules() -> RuleSet {
                    RuleSet::from_toml(RULES).expect("parse").for_shell()
                }

                #[test]
                fn should_publish_idle_not_done_when_working_turns_idle() {
                    let mut tracker = StateTracker::new(shell_rules());
                    settle(&mut tracker, &working(), 0);
                    assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Idle));
                }

                #[test]
                fn should_publish_done_again_once_an_agents_rules_run() {
                    let mut tracker = StateTracker::new(shell_rules());
                    tracker.switch_rules(RuleSet::from_toml(RULES).expect("parse"), false);
                    settle(&mut tracker, &working(), 0);
                    assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Done));
                }

                #[test]
                fn should_publish_idle_not_done_once_back_from_an_agents_rules() {
                    let mut tracker = tracker();
                    settle(&mut tracker, &working(), 0);
                    tracker.switch_rules(shell_rules(), false);
                    settle(&mut tracker, &working(), 1_000);
                    assert_eq!(settle(&mut tracker, &idle(), 2_000), Some(AgentState::Idle));
                }
            }
        }

        mod resumed {
            use super::*;

            fn resumed() -> StateTracker {
                tracker().resumed()
            }

            #[test]
            fn should_publish_idle_not_done_when_its_redraw_turns_idle() {
                let mut tracker = resumed();
                settle(&mut tracker, &working(), 0);
                assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Idle));
            }

            #[test]
            fn should_publish_done_for_a_turn_after_its_first_prompt() {
                let mut tracker = resumed();
                settle(&mut tracker, &working(), 0);
                settle(&mut tracker, &idle(), 1_000);
                settle(&mut tracker, &working(), 2_000);
                assert_eq!(settle(&mut tracker, &idle(), 3_000), Some(AgentState::Done));
            }

            #[test]
            fn should_count_a_dialog_as_its_first_prompt() {
                let mut tracker = resumed();
                settle(&mut tracker, &blocked(), 0);
                settle(&mut tracker, &working(), 1_000);
                assert_eq!(settle(&mut tracker, &idle(), 2_000), Some(AgentState::Done));
            }
        }

        mod switch_rules {
            use super::*;

            /// Rules under which every observation reads idle.
            fn always_idle() -> RuleSet {
                RuleSet::from_toml(
                    "agent = \"test\"\n[[rule]]\nstate = \"idle\"\ntitle_regex = ''\n",
                )
                .expect("parse")
            }

            #[test]
            fn should_start_over_at_unknown() {
                let mut tracker = tracker();
                settle(&mut tracker, &working(), 0);

                assert_eq!(
                    tracker.switch_rules(always_idle(), false),
                    Some(AgentState::Unknown)
                );
                assert_eq!(tracker.state(), AgentState::Unknown);
            }

            #[test]
            fn should_not_turn_the_old_rules_working_into_done() {
                let mut tracker = tracker();
                settle(&mut tracker, &working(), 0);
                tracker.switch_rules(always_idle(), false);

                assert_eq!(
                    settle(&mut tracker, &working(), 1_000),
                    Some(AgentState::Idle)
                );
            }

            #[test]
            fn should_publish_idle_not_done_when_a_resume_it_switched_to_redraws() {
                let mut tracker = tracker();
                tracker.switch_rules(RuleSet::from_toml(RULES).expect("parse"), true);
                settle(&mut tracker, &working(), 0);

                assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Idle));
            }

            #[test]
            fn should_publish_done_again_once_switched_to_rules_that_dont_resume() {
                let mut tracker = tracker().resumed();
                tracker.switch_rules(RuleSet::from_toml(RULES).expect("parse"), false);
                settle(&mut tracker, &working(), 0);

                assert_eq!(settle(&mut tracker, &idle(), 1_000), Some(AgentState::Done));
            }

            #[test]
            fn should_publish_nothing_when_already_unknown() {
                assert_eq!(tracker().switch_rules(always_idle(), false), None);
            }

            #[test]
            fn should_leave_an_exited_pane_exited() {
                let mut tracker = tracker();
                tracker.exit();

                assert_eq!(tracker.switch_rules(always_idle(), false), None);
                assert_eq!(tracker.state(), AgentState::Exited);
            }
        }

        mod exit {
            use super::*;

            #[test]
            fn should_publish_exited_at_once_whatever_the_screen_shows() {
                let mut tracker = tracker();
                settle(&mut tracker, &working(), 0);
                tracker.observe(&idle(), ms(1_000));
                assert_eq!(tracker.exit(), Some(AgentState::Exited));
                assert_eq!(tracker.observe(&idle(), ms(2_000)), None);
                assert_eq!(tracker.state(), AgentState::Exited);
            }

            #[test]
            fn should_publish_exited_only_once() {
                let mut tracker = tracker();
                tracker.exit();
                assert_eq!(tracker.exit(), None);
            }
        }
    }
}
