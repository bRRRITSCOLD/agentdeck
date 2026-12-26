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

/// The line under the posts typed into the agent called `name`, from `channels`: each once,
/// with the agent's role in it. It names the agent, which nothing else tells it, and asks for
/// no more than an answer to what is for it, so a channel doesn't answer itself.
pub fn hint(name: &str, channels: &[(&str, ChannelRole)]) -> String {
    let several = channels.len() > 1;
    let plural = if several { "s" } else { "" };
    let mut hint = format!("{HINT_START}{plural}, where your name is {name}.");
    let in_role = |role| channels.iter().filter(move |channel| channel.1 == role);
    if let Some((channel, _)) = in_role(ChannelRole::Member).next() {
        hint += &if several {
            " Answer in the channel a post came from, and only what is for you or for everyone: \
             agentdeck send <channel> \"<text>\""
                .to_owned()
        } else {
            format!(
                " Answer there only what is for you or for everyone: \
                 agentdeck send {channel} \"<text>\""
            )
        };
    }
    let heard: Vec<String> = in_role(ChannelRole::Listener)
        .map(|(channel, _)| format!("#{channel}"))
        .collect();
    if let Some((last, others)) = heard.split_last() {
        if hint.ends_with('"') {
            hint.push('.');
        }
        let heard = match others {
            [] => last.clone(),
            others => format!("{} and {last}", others.join(", ")),
        };
        hint += &format!(" You only listen to {heard}, so you can't post there.");
    }
    hint + ")"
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
        fn should_say_who_the_agent_is_and_how_to_answer() {
            assert_eq!(
                hint("impl-1", &[("impl", Member)]),
                "(agentdeck channel, where your name is impl-1. Answer there only what is for \
                 you or for everyone: agentdeck send impl \"<text>\")"
            );
        }

        #[test]
        fn should_have_each_post_answered_in_its_own_channel() {
            assert_eq!(
                hint("impl-1", &[("impl", Member), ("review", Member)]),
                "(agentdeck channels, where your name is impl-1. Answer in the channel a post \
                 came from, and only what is for you or for everyone: agentdeck send <channel> \
                 \"<text>\")"
            );
        }

        #[test]
        fn should_not_tell_a_listener_to_post() {
            assert_eq!(
                hint("impl-1", &[("impl", Listener)]),
                "(agentdeck channel, where your name is impl-1. You only listen to #impl, so \
                 you can't post there.)"
            );
            assert_eq!(
                hint("impl-1", &[("impl", Listener), ("review", Listener)]),
                "(agentdeck channels, where your name is impl-1. You only listen to #impl and \
                 #review, so you can't post there.)"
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

            assert_eq!(
                hint("impl-1", &channels),
                "(agentdeck channels, where your name is impl-1. Answer in the channel a post \
                 came from, and only what is for you or for everyone: agentdeck send <channel> \
                 \"<text>\". You only listen to #a, #c and #d, so you can't post there.)"
            );
        }
    }
}
