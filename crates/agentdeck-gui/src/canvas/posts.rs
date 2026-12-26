//! A channel's posts as its panel has read them (spec §15): the newest page and any older ones
//! asked for since, in one unbroken run up to the newest.

use agentdeck_client::types::Message;
use agentdeck_core::channel::USER;
use chrono::{DateTime, TimeZone};
use gpui::SharedString;

use crate::api::POSTS_PAGE;

/// The posts read, oldest first.
#[derive(Debug, Default)]
pub struct Posts {
    read: Vec<Message>,
    /// Whether older ones may be left.
    older: bool,
}

/// What a newest page did to the posts read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    /// This many are new, after the ones there; the page may have none.
    Added(usize),
    /// None of the ones there is in the page: it took their place.
    Replaced,
}

impl Posts {
    /// The posts read, oldest first.
    pub fn read(&self) -> &[Message] {
        &self.read
    }

    /// Takes the newest page: the posts since the last one read go after it. More of them than
    /// a page holds would leave a gap, so then the page replaces them all.
    pub fn take_newest(&mut self, page: Vec<Message>) -> Took {
        let known = (self.read.last())
            .and_then(|last| page.iter().position(|post| post.id == last.id))
            .map(|at| at + 1);
        match known {
            Some(known) => {
                let before = self.read.len();
                self.read.extend(page.into_iter().skip(known));
                Took::Added(self.read.len() - before)
            }
            None => {
                self.older = page.len() == POSTS_PAGE;
                self.read = page;
                Took::Replaced
            }
        }
    }

    /// The post to read the page before; `None` when there are no older ones.
    pub fn before(&self) -> Option<i64> {
        let oldest = self.read.first().filter(|_| self.older)?;
        Some(oldest.id)
    }

    /// Takes the page before the oldest one read; how many posts it had.
    pub fn take_older(&mut self, mut page: Vec<Message>) -> usize {
        let added = page.len();
        self.older = added == POSTS_PAGE;
        page.append(&mut self.read);
        self.read = page;
        added
    }

    /// Whether the post at `index` is among the newest `held`.
    pub fn is_held(&self, index: usize, held: usize) -> bool {
        index + held >= self.read.len()
    }
}

/// Who wrote `post`, as its panel says it: "You" for the user.
pub fn author(post: &Message) -> SharedString {
    match post.author.as_str() {
        USER => "You".into(),
        agent => agent.to_owned().into(),
    }
}

/// When `post` was posted, in `now`'s time zone: the time, after its day unless that is today.
pub fn time<Tz: TimeZone<Offset: std::fmt::Display>>(post: &Message, now: &DateTime<Tz>) -> String {
    let Ok(at) = DateTime::parse_from_rfc3339(&post.created_at) else {
        return String::new();
    };
    let at = at.with_timezone(&now.timezone());
    let format = match at.date_naive() == now.date_naive() {
        true => "%H:%M",
        false => "%b %-d %H:%M",
    };
    at.format(format).to_string()
}

#[cfg(test)]
mod tests {
    use chrono::FixedOffset;

    use super::*;
    use crate::overview::fixtures::id;

    fn post(number: i64) -> Message {
        Message {
            author: "impl".into(),
            channel_id: id(5),
            created_at: "2026-12-25T23:30:00Z".into(),
            id: number,
            pane: None,
            text: format!("post {number}"),
        }
    }

    fn page(ids: impl IntoIterator<Item = i64>) -> Vec<Message> {
        ids.into_iter().map(post).collect()
    }

    fn ids(posts: &Posts) -> Vec<i64> {
        posts.read().iter().map(|post| post.id).collect()
    }

    mod take_newest {
        use super::*;

        #[test]
        fn should_add_only_the_posts_since_the_last_one_read() {
            let mut posts = Posts::default();
            assert_eq!(posts.take_newest(page([1, 2])), Took::Replaced);

            assert_eq!(posts.take_newest(page([1, 2, 5, 6])), Took::Added(2));
            assert_eq!(posts.take_newest(page([5, 6])), Took::Added(0));

            assert_eq!(ids(&posts), [1, 2, 5, 6]);
        }

        #[test]
        fn should_start_over_rather_than_leave_a_gap() {
            let mut posts = Posts::default();
            posts.take_newest(page([1, 2]));

            assert_eq!(posts.take_newest(page(10..60)), Took::Replaced);

            assert_eq!(ids(&posts), (10..60).collect::<Vec<_>>());
            assert_eq!(posts.before(), Some(10));
        }
    }

    mod take_older {
        use super::*;

        #[test]
        fn should_go_before_the_rest_until_a_page_is_short() {
            let mut posts = Posts::default();
            posts.take_newest(page(101..151));
            assert_eq!(posts.before(), Some(101));

            assert_eq!(posts.take_older(page(51..101)), 50);
            assert_eq!(posts.before(), Some(51));
            assert_eq!(posts.take_older(page(49..51)), 2);

            assert_eq!(posts.before(), None);
            assert_eq!(ids(&posts), (49..151).collect::<Vec<_>>());
        }

        #[test]
        fn should_not_be_asked_for_when_the_newest_page_is_short() {
            let mut posts = Posts::default();
            posts.take_newest(page([1, 2]));

            assert_eq!(posts.before(), None);
        }
    }

    #[test]
    fn should_hold_the_newest_posts() {
        let mut posts = Posts::default();
        posts.take_newest(page([1, 2, 3]));

        let held = |count| [0, 1, 2].map(|index| posts.is_held(index, count));
        assert_eq!(held(0), [false, false, false]);
        assert_eq!(held(2), [false, true, true]);
        assert_eq!(held(9), [true, true, true], "more than were read");
    }

    #[test]
    fn should_call_the_user_you() {
        let mine = Message {
            author: "user".into(),
            ..post(1)
        };

        assert_eq!(author(&mine), "You");
        assert_eq!(author(&post(1)), "impl");
    }

    mod time {
        use super::*;

        #[test]
        fn should_be_local_with_the_day_unless_it_is_today() {
            let east = FixedOffset::east_opt(2 * 3600).unwrap();
            let on = |day| east.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap();

            assert_eq!(time(&post(1), &on(26)), "01:30");
            assert_eq!(time(&post(1), &on(27)), "Dec 26 01:30");
        }
    }
}
