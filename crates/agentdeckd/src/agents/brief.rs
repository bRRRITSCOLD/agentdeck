//! What agentdeck tells an agent about channels (spec §14): [`LAUNCH`] as Claude Code starts,
//! and a [`hint`] under the posts typed into any agent. Without them an agent takes a post for
//! its user's prompt and answers in its own pane, where nobody in the channel reads it (#507).

use agentdeck_core::channel::HINT_START;
use agentdeck_core::{Agent, ChannelRole};

/// Told to Claude Code as it starts, so that it can start a conversation too, and not only
/// answer one.
const LAUNCH: &str = "\
You run in an agentdeck pane, beside other agents. You and they can talk in agentdeck channels, \
which the user reads too. A message line starting \"#impl (lead):\" is a post in the channel impl \
by the agent lead; \"(user)\" is the user. What you write here reaches nobody in a channel. To \
post: agentdeck send impl \"<text>\". Every other member stops to read a post, so post only what \
one of them needs. \"agentdeck channel ls\" lists the channels and who is in them, and \
\"agentdeck channel --help\" the rest.";

/// The arguments that tell `agent` about channels as it starts or resumes. None for Codex,
/// which has no flag for it: the [`hint`] is all it gets.
pub fn launch_args(agent: Agent) -> Vec<String> {
    match agent {
        Agent::Claude => vec!["--append-system-prompt".to_owned(), LAUNCH.to_owned()],
        Agent::Codex | Agent::Other => Vec::new(),
    }
}

/// The line under the `posts` posts typed into the agent called `name`, from `channels`: each
/// once, with the agent's role in it. `others` are the other agents in those channels, by name.
///
/// It names the agent, which nothing else tells it, and the others: told only to answer what is
/// for it, Codex also answered what was asked of another one by name (#516).
pub fn hint(name: &str, channels: &[(&str, ChannelRole)], posts: usize, others: &[&str]) -> String {
    let several = channels.len() > 1;
    let mut hint = opening(name, several);
    let in_role = |role| channels.iter().filter(move |channel| channel.1 == role);
    if let Some((channel, _)) = in_role(ChannelRole::Member).next() {
        let channel = if several { "<its channel>" } else { channel };
        hint += &how_to_answer(name, channel, posts, others);
    }
    let heard: Vec<String> = in_role(ChannelRole::Listener)
        .map(|(channel, _)| format!("#{channel}"))
        .collect();
    if !heard.is_empty() {
        let heard: Vec<&str> = heard.iter().map(String::as_str).collect();
        let heard = listed(&heard);
        hint += &format!(". You only listen to {heard}, so you can't post there.");
    }
    hint + ")"
}

/// The line in the [`hint`]'s place when every post is [for another agent](for_another): one of
/// `whom` each. It leaves out how to post, which Codex takes as being asked to.
pub fn not_for_you(name: &str, several_channels: bool, posts: usize, whom: &[&str]) -> String {
    let opening = opening(name, several_channels);
    let whom = listed(whom);
    match posts {
        1 => format!("{opening}. This post is for {whom}, so do nothing.)"),
        _ => format!("{opening}. These posts are for {whom}, so do nothing.)"),
    }
}

/// Which of `others` the post `text` is for, and not for the agent called `name`: the one whose
/// name it starts with, as `codex-2, …`, `codex-2: …` or `@codex-2 …`, unless it has `name` in
/// it too. A name alone at the start isn't enough, since "review the fix" may be meant for all.
pub fn for_another<'a>(name: &str, others: &[&'a str], text: &str) -> Option<&'a str> {
    let text = text.trim_start().to_lowercase();
    let in_name = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if text.split(|c| !in_name(c)).any(|word| word == name) {
        return None;
    }
    let (at, text) = match text.strip_prefix('@') {
        Some(text) => (true, text),
        None => (false, text.as_str()),
    };
    let end = text.find(|c| !in_name(c)).unwrap_or(text.len());
    let (first, rest) = text.split_at(end);
    let called = at || rest.starts_with([',', ':']);
    others
        .iter()
        .find(|other| called && **other == first)
        .copied()
}

/// How each line under posts starts.
fn opening(name: &str, several_channels: bool) -> String {
    let plural = if several_channels { "s" } else { "" };
    format!("{HINT_START}{plural}. You are {name}")
}

/// Who else is there, and when and how to post to `channel`.
fn how_to_answer(name: &str, channel: &str, posts: usize, others: &[&str]) -> String {
    let answer = format!("answer by running: agentdeck send {channel} \"<text>\"");
    let (it, these, for_it) = match posts {
        1 => ("it", "this", ""),
        _ => ("a post", "these", " for it"),
    };
    let (who, them) = match others {
        [] => {
            return format!(
                ". If {it} asks something, {answer}. If not, run nothing and write nothing{for_it}"
            );
        }
        [other] => (format!("{other} is another agent"), *other),
        others => (
            format!("{} are other agents", listed(others)),
            "one of them",
        ),
    };
    format!(
        "; {who} who got {these} too. If {it} names {them}, or asks nothing, run nothing and write \
         nothing{for_it}. If {it} asks {name}, or asks without naming anyone, {answer}"
    )
}

/// `names`, at least one, as a sentence has them: "a, b and c".
fn listed(names: &[&str]) -> String {
    match names {
        [names @ .., last] if !names.is_empty() => format!("{} and {last}", names.join(", ")),
        names => names.concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod launch_args {
        use super::*;

        #[test]
        fn should_tell_claude_how_to_post_beside_its_own_system_prompt() {
            let args = launch_args(Agent::Claude);

            assert_eq!(args.len(), 2, "{args:?}");
            assert_eq!(args[0], "--append-system-prompt");
            assert!(args[1].contains("agentdeck send impl \"<text>\""));
        }

        #[test]
        fn should_leave_every_other_agent_as_it_is() {
            assert!(launch_args(Agent::Codex).is_empty());
            assert!(launch_args(Agent::Other).is_empty());
        }
    }

    mod hint {
        use ChannelRole::{Listener, Member};

        use super::*;

        #[test]
        fn should_name_the_others_and_say_how_to_answer() {
            assert_eq!(
                hint(
                    "codex",
                    &[("impl", Member)],
                    1,
                    &["lead", "review", "codex-2"]
                ),
                "(agentdeck channel. You are codex; lead, review and codex-2 are other agents who \
                 got this too. If it names one of them, or asks nothing, run nothing and write \
                 nothing. If it asks codex, or asks without naming anyone, answer by running: agentdeck send impl \
                 \"<text>\")"
            );
        }

        #[test]
        fn should_name_the_only_other_one() {
            assert_eq!(
                hint("codex", &[("impl", Member)], 1, &["codex-2"]),
                "(agentdeck channel. You are codex; codex-2 is another agent who got this too. If \
                 it names codex-2, or asks nothing, run nothing and write nothing. If it asks codex, or asks without naming anyone, answer by running: agentdeck send impl \"<text>\")"
            );
        }

        #[test]
        fn should_name_nobody_to_an_agent_alone_in_its_channel() {
            assert_eq!(
                hint("codex", &[("impl", Member)], 1, &[]),
                "(agentdeck channel. You are codex. If it asks something, answer by running: \
                 agentdeck send impl \"<text>\". If not, run nothing and write nothing)"
            );
        }

        #[test]
        fn should_take_each_of_several_posts_on_its_own() {
            assert_eq!(
                hint("codex", &[("impl", Member)], 2, &["lead", "review"]),
                "(agentdeck channel. You are codex; lead and review are other agents who got \
                 these too. If a post names one of them, or asks nothing, run nothing and write \
                 nothing for it. If a post asks codex, or asks without naming anyone, answer by running: agentdeck \
                 send impl \"<text>\")"
            );
        }

        #[test]
        fn should_have_each_post_answered_in_its_own_channel() {
            assert_eq!(
                hint(
                    "codex",
                    &[("impl", Member), ("review", Member)],
                    2,
                    &["lead"]
                ),
                "(agentdeck channels. You are codex; lead is another agent who got these too. If \
                 a post names lead, or asks nothing, run nothing and write nothing for it. If a \
                 post asks codex, or asks without naming anyone, answer by running: agentdeck send <its channel> \
                 \"<text>\")"
            );
        }

        #[test]
        fn should_not_tell_a_listener_to_post() {
            assert_eq!(
                hint("codex", &[("impl", Listener)], 1, &["lead"]),
                "(agentdeck channel. You are codex. You only listen to #impl, so you can't post \
                 there.)"
            );
            assert_eq!(
                hint(
                    "codex",
                    &[("impl", Listener), ("review", Listener)],
                    2,
                    &["lead"]
                ),
                "(agentdeck channels. You are codex. You only listen to #impl and #review, so you \
                 can't post there.)"
            );
        }

        #[test]
        fn should_go_on_to_what_it_listens_to_when_alone() {
            let hint = hint("codex", &[("impl", Member), ("review", Listener)], 1, &[]);

            assert!(
                hint.ends_with(
                    "write nothing. You only listen to #review, so you can't post there.)"
                ),
                "{hint}"
            );
        }

        #[test]
        fn should_name_the_channels_it_only_listens_to_beside_the_others() {
            let channels = [
                ("a", Listener),
                ("b", Member),
                ("c", Listener),
                ("d", Listener),
            ];

            let hint = hint("codex", &channels, 4, &["lead"]);

            assert!(
                hint.ends_with(
                    "answer by running: agentdeck send <its channel> \"<text>\". You only listen \
                     to #a, #c and #d, so you can't post there.)"
                ),
                "{hint}"
            );
        }
    }

    mod not_for_you {
        use super::*;

        #[test]
        fn should_say_who_the_post_is_for_and_not_how_to_post() {
            assert_eq!(
                not_for_you("codex", false, 1, &["codex-2"]),
                "(agentdeck channel. You are codex. This post is for codex-2, so do nothing.)"
            );
        }

        #[test]
        fn should_name_each_agent_several_posts_are_for() {
            assert_eq!(
                not_for_you("codex", true, 3, &["codex-2", "review"]),
                "(agentdeck channels. You are codex. These posts are for codex-2 and review, so \
                 do nothing.)"
            );
        }
    }

    mod for_another {
        use super::*;

        fn whom(text: &str) -> Option<&'static str> {
            for_another("codex", &["review", "codex-2"], text)
        }

        #[test]
        fn should_find_the_agent_a_post_starts_with() {
            for text in [
                "codex-2, what is 2+2?",
                "codex-2: run the tests",
                " Codex-2, hi",
                "@codex-2 hi",
                "@codex-2",
            ] {
                assert_eq!(whom(text), Some("codex-2"), "{text}");
            }
        }

        #[test]
        fn should_find_nobody_in_a_post_that_names_this_agent_too() {
            for text in [
                "codex, what is 2+2?",
                "review, codex: run the tests",
                "review, is Codex done?",
            ] {
                assert_eq!(whom(text), None, "{text}");
            }
        }

        #[test]
        fn should_find_nobody_in_a_name_that_may_be_a_word_or_is_not_a_member() {
            for text in [
                "review the tabs fix",
                "Can review check it?",
                "codex-22, hi",
                "lead, hi",
                "",
            ] {
                assert_eq!(whom(text), None, "{text}");
            }
        }
    }
}
