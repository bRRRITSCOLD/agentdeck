//! An agent's last line (spec §15): the row of its screen a card shows, read with the `[line]`
//! table of its rule file.
//!
//! ```toml
//! [line]
//! above = ['^ >_ Agent v']                   # the row found, and what is above it, is left out
//! question = ['^\s*Do you want to ', '\?$']  # while `blocked`: the row to show, tried in order
//! below = ['^❯', '^✻ .*…']                   # each row found, and what is under it, is left out
//! skip = ['^─{3}']                           # rows that are never the line
//! ```

use std::ops::Range;

use regex::Regex;
use serde::Deserialize;

use super::AgentState;
use super::rules::RulesError;
use crate::channel::HINT_START;

/// The `[line]` table as the file has it. Every key may be left out; without the table, the line
/// is the screen's last non-blank row.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct LineEntry {
    above: Vec<String>,
    question: Vec<String>,
    below: Vec<String>,
    skip: Vec<String>,
}

/// Which row of an agent's screen is its last line.
#[derive(Debug, Clone, Default)]
pub(super) struct LineRules {
    above: Vec<Regex>,
    question: Vec<Regex>,
    below: Vec<Regex>,
    skip: Vec<Regex>,
}

impl LineRules {
    pub(super) fn new(entry: LineEntry) -> Result<Self, RulesError> {
        let compile = |key: &'static str, patterns: Vec<String>| {
            (patterns.iter())
                .map(|pattern| Regex::new(pattern))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|source| RulesError::Line { key, source })
        };
        Ok(Self {
            above: compile("above", entry.above)?,
            question: compile("question", entry.question)?,
            below: compile("below", entry.below)?,
            skip: compile("skip", entry.skip)?,
        })
    }

    /// The last line of the screen `rows` of an agent in `state`, its words one space apart;
    /// `None` when it shows nothing but the agent's own furniture.
    pub(super) fn read(&self, state: AgentState, rows: &[String]) -> Option<String> {
        let lowest =
            |pattern: &Regex, rows: &[String]| rows.iter().rposition(|row| pattern.is_match(row));
        let mut rows = rows;
        for above in &self.above {
            if let Some(at) = lowest(above, rows) {
                rows = &rows[at + 1..];
            }
        }
        if state == AgentState::Blocked
            && let Some(row) = self.question_in(rows)
        {
            return Some(one_spaced(row));
        }
        for below in &self.below {
            if let Some(at) = lowest(below, rows) {
                rows = &rows[..at];
            }
        }
        let hint = lowest_hint(rows);
        let own = |(at, row): &(usize, &String)| {
            !row.trim().is_empty()
                && !hint.contains(at)
                && !self.skip.iter().any(|skip| skip.is_match(row))
        };
        (rows.iter().enumerate())
            .rfind(own)
            .map(|(_, row)| one_spaced(row))
    }

    /// The lowest row the first `question` pattern to match any row matches.
    fn question_in<'a>(&self, rows: &'a [String]) -> Option<&'a String> {
        (self.question.iter()).find_map(|question| rows.iter().rfind(|row| question.is_match(row)))
    }
}

/// The rows of the lowest hint agentdeck typed under a channel's posts (spec §14), which wraps:
/// until the agent answers, the line is the post above it.
fn lowest_hint(rows: &[String]) -> Range<usize> {
    let starts = |row: &String| row.trim_start().starts_with(HINT_START);
    let Some(start) = rows.iter().rposition(starts) else {
        return 0..0;
    };
    let end = (rows[start..].iter()).position(|row| row.contains(')'));
    start..end.map_or(rows.len(), |end| start + end + 1)
}

/// `row` without the spaces around it, and with one space for each run of them in it: Claude Code
/// indents with no-break spaces.
fn one_spaced(row: &str) -> String {
    row.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(table: &str) -> LineRules {
        LineRules::new(toml::from_str(table).expect("a [line] table")).expect("patterns")
    }

    fn read(rules: &LineRules, state: AgentState, rows: &[&str]) -> Option<String> {
        let rows: Vec<String> = rows.iter().map(|row| (*row).to_owned()).collect();
        rules.read(state, &rows)
    }

    mod line_rules {
        use super::*;

        #[test]
        fn should_give_the_last_non_blank_row_without_a_table() {
            let line = read(
                &LineRules::default(),
                AgentState::Idle,
                &["one", "  two ", "", ""],
            );
            assert_eq!(line.as_deref(), Some("two"));
        }

        #[test]
        fn should_put_one_space_for_each_run_of_them() {
            let rows = ["  ⎿ \u{a0}Running…   now"];
            let line = read(&LineRules::default(), AgentState::Idle, &rows);
            assert_eq!(line.as_deref(), Some("⎿ Running… now"));
        }

        #[test]
        fn should_give_nothing_for_an_empty_screen() {
            assert_eq!(
                read(&LineRules::default(), AgentState::Idle, &["", " "]),
                None
            );
        }

        #[test]
        fn should_show_the_post_and_not_the_hint_under_it() {
            let rules = rules(r#"below = ['^❯$']"#);
            let rows = [
                "❯ #impl (lead): Ready?",
                "  (agentdeck channel, where your name is impl-1. Answer there only what is for",
                "  you or for everyone: agentdeck send impl \"<text>\")",
                "",
                "❯",
            ];

            let line = read(&rules, AgentState::Working, &rows);
            assert_eq!(line.as_deref(), Some("❯ #impl (lead): Ready?"));
        }

        #[test]
        fn should_show_what_the_agent_says_under_the_hint() {
            let rows = [
                "(agentdeck channel, where your name is a. …)",
                "● Posted (4)",
            ];

            let line = read(&LineRules::default(), AgentState::Idle, &rows);
            assert_eq!(line.as_deref(), Some("● Posted (4)"));
        }

        #[test]
        fn should_leave_out_the_lowest_row_above_names_and_all_over_it() {
            let rules = rules("above = ['^Agent v']\nquestion = ['\\?$']");
            let rows = ["$ sure?", "Agent v1", "$ agent", "Agent v1", ""];
            assert_eq!(read(&rules, AgentState::Idle, &rows), None);
            assert_eq!(read(&rules, AgentState::Blocked, &rows), None);
        }

        #[test]
        fn should_leave_out_the_lowest_row_below_names_and_all_under_it() {
            let rules = rules("below = ['^>']");
            let rows = ["> first", "answer", "> typing", "more typing", "hints"];
            assert_eq!(
                read(&rules, AgentState::Working, &rows).as_deref(),
                Some("answer")
            );
        }

        #[test]
        fn should_look_for_each_below_above_the_one_before() {
            let rules = rules("below = ['^>', '^\\* .*…']");
            let rows = ["answer", "* Thinking…", "a tip", "> typing", "* hint…"];
            assert_eq!(
                read(&rules, AgentState::Working, &rows).as_deref(),
                Some("answer")
            );
        }

        #[test]
        fn should_pass_over_the_rows_skip_names() {
            let rules = rules("skip = ['^--', '^took ']");
            let rows = ["answer", "took 3s", "-----"];
            assert_eq!(
                read(&rules, AgentState::Idle, &rows).as_deref(),
                Some("answer")
            );
        }

        mod while_blocked {
            use super::*;

            const ROWS: [&str; 4] = ["Is it ok?", "Run it?", "because?", "1. Yes"];

            #[test]
            fn should_give_the_row_of_the_first_question_that_matches() {
                let rules = rules("question = ['^Never', '^Run', '\\?$']");
                let line = read(&rules, AgentState::Blocked, &ROWS);
                assert_eq!(line.as_deref(), Some("Run it?"));
            }

            #[test]
            fn should_give_the_last_row_when_no_question_matches() {
                let rules = rules("question = ['^Never']");
                let line = read(&rules, AgentState::Blocked, &ROWS);
                assert_eq!(line.as_deref(), Some("1. Yes"));
            }

            #[test]
            fn should_not_look_for_a_question_in_another_state() {
                let rules = rules("question = ['^Run']");
                let line = read(&rules, AgentState::Done, &ROWS);
                assert_eq!(line.as_deref(), Some("1. Yes"));
            }
        }
    }
}
