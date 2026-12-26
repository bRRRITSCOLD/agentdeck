//! Channels (spec §14): the names agents and channels go by, a member's role, and how long a
//! post may be.

use thiserror::Error;

use crate::pane::Agent;
use crate::text_enum::text_enum;

/// The longest name a channel or an agent may have, in characters.
pub const NAME_MAX: usize = 32;

/// The author of the user's own posts, so no agent may be called it.
pub const USER: &str = "user";

/// The longest a post may be, in bytes.
pub const POST_MAX: usize = 16 * 1024;

/// How the hint under the posts typed into an agent starts. It ends at its first `)`.
pub const HINT_START: &str = "(agentdeck channel";

text_enum! {
    /// What an agent's pane does in a channel (`channel_members.role`).
    #[derive(Default)]
    pub enum ChannelRole ("channel role") {
        /// It posts, and receives the others' posts.
        #[default]
        Member => "member",
        /// It only receives posts.
        Listener => "listener",
    }
}

/// Why text can't name a channel or an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InvalidName {
    /// It is empty, too long, or has a character a name can't.
    #[error("a name is 1 to 32 of a-z, 0-9 and -, starting with a letter or a digit")]
    Form,
    /// It is [`USER`], which an agent can't be called.
    #[error("`user` is the name your own posts go by, so an agent can't have it")]
    Reserved,
}

/// Checks that `name` can name a channel: 1 to [`NAME_MAX`] of `a-z`, `0-9` and `-`, starting
/// with a letter or a digit.
pub fn check_channel_name(name: &str) -> Result<(), InvalidName> {
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if name.is_empty()
        || name.len() > NAME_MAX
        || name.starts_with('-')
        || !name.bytes().all(allowed)
    {
        return Err(InvalidName::Form);
    }
    Ok(())
}

/// Checks that `name` can name an agent: a channel's form, but not [`USER`].
pub fn check_agent_name(name: &str) -> Result<(), InvalidName> {
    check_channel_name(name)?;
    if name == USER {
        return Err(InvalidName::Reserved);
    }
    Ok(())
}

/// The name a pane gets when `agent` first runs in it: `claude`, `codex`, or `agent` for any
/// other, then `claude-2`, `claude-3`, … past the ones its Workspace has `taken`.
pub fn default_agent_name(agent: Agent, taken: impl Fn(&str) -> bool) -> String {
    let base = match agent {
        Agent::Claude | Agent::Codex => agent.as_str(),
        Agent::Other => "agent",
    };
    std::iter::once(base.to_owned())
        .chain((2..).map(|n: u64| format!("{base}-{n}")))
        .find(|name| !taken(name))
        .expect("numbers don't run out")
}

#[cfg(test)]
mod tests {
    use super::*;

    mod check_channel_name {
        use super::*;

        #[test]
        fn should_take_lowercase_letters_digits_and_hyphens() {
            for name in ["impl", "2nd-look", "a", &"a".repeat(NAME_MAX)] {
                assert_eq!(check_channel_name(name), Ok(()), "{name}");
            }
        }

        #[test]
        fn should_refuse_any_other_form() {
            let long = "a".repeat(NAME_MAX + 1);
            for name in ["", "-impl", "Impl", "#impl", "two words", "café", &long] {
                assert_eq!(check_channel_name(name), Err(InvalidName::Form), "{name}");
            }
        }

        #[test]
        fn should_let_a_channel_be_called_user() {
            assert_eq!(check_channel_name(USER), Ok(()));
        }
    }

    mod check_agent_name {
        use super::*;

        #[test]
        fn should_keep_user_for_the_user() {
            assert_eq!(check_agent_name(USER), Err(InvalidName::Reserved));
            assert_eq!(check_agent_name("user-2"), Ok(()));
        }
    }

    mod default_agent_name {
        use super::*;

        #[test]
        fn should_name_the_first_after_its_agent() {
            assert_eq!(default_agent_name(Agent::Claude, |_| false), "claude");
            assert_eq!(default_agent_name(Agent::Codex, |_| false), "codex");
            assert_eq!(default_agent_name(Agent::Other, |_| false), "agent");
        }

        #[test]
        fn should_take_the_first_free_number_after_that() {
            let taken = ["claude", "claude-2", "claude-4"];

            let name = default_agent_name(Agent::Claude, |name| taken.contains(&name));

            assert_eq!(name, "claude-3");
        }
    }
}
