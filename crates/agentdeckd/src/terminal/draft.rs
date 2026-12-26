//! Whether a pane holds something a client typed and hasn't sent (spec §14): a channel's post
//! ends with Enter, which would send both.

use std::time::Duration;

/// How long unsent text holds a post back after the last typing: by then it was left behind.
const ABANDONED: Duration = Duration::from_secs(120);

/// How long after any typing a post waits. An Enter can open a dialog, and the state timer only
/// reads it as blocked once it has settled.
const QUIET: Duration = Duration::from_secs(1);

/// How often to look again while text waits to be sent: a cleared line sends no event.
const RECHECK: Duration = Duration::from_secs(1);

const ESC: u8 = 0x1b;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// What clients typed into a pane since the last Enter. Times are the pane's own clock's.
#[derive(Debug, Default)]
pub struct Draft {
    /// Whether there is text not sent yet.
    unsent: bool,
    /// Whether a bracketed paste has started and not ended.
    pasting: bool,
    /// When a client last typed anything.
    typed_at: Option<Duration>,
}

impl Draft {
    /// A client typed `bytes` at `now`. Text and pastes are unsent; Enter, Ctrl-C and Ctrl-U
    /// send or clear the line; other keys, the mouse and focus reports change nothing.
    pub fn typed(&mut self, bytes: &[u8], now: Duration) {
        self.typed_at = Some(now);
        let mut rest = bytes;
        while let Some((&byte, after)) = rest.split_first() {
            if self.pasting {
                if let Some(after) = rest.strip_prefix(PASTE_END) {
                    self.pasting = false;
                    rest = after;
                } else {
                    self.unsent = true;
                    rest = after;
                }
                continue;
            }
            if let Some(after) = rest.strip_prefix(PASTE_START) {
                self.pasting = true;
                rest = after;
                continue;
            }
            match byte {
                ESC => rest = after_escape(after),
                b'\r' | 0x03 | 0x15 => {
                    self.unsent = false;
                    rest = after;
                }
                b'\n' | 0x20..=0x7e | 0x80.. => {
                    self.unsent = true;
                    rest = after;
                }
                _ => rest = after,
            }
        }
    }

    /// A message was submitted into the pane at `now`, its Enter sending whatever was there.
    pub fn submitted(&mut self, now: Duration) {
        self.unsent = false;
        self.typed_at = Some(now);
    }

    /// Nothing is unsent any more: the agent took it and works, or another program runs.
    pub fn clear(&mut self) {
        self.unsent = false;
        self.pasting = false;
    }

    /// How long a post still has to wait at `now` before it is worth looking again; `None` when
    /// nothing typed holds it back.
    pub fn holds_for(&self, now: Duration) -> Option<Duration> {
        let since = now.saturating_sub(self.typed_at?);
        if self.unsent && since < ABANDONED {
            return Some(RECHECK.min(ABANDONED - since));
        }
        (since < QUIET).then(|| QUIET - since)
    }
}

/// What follows the escape sequence whose ESC came just before `rest`: a CSI sequence up to its
/// final byte (with the three bytes an X10 mouse report adds), an SS3 one, or one key with Alt.
fn after_escape(rest: &[u8]) -> &[u8] {
    match rest {
        [b'[', b'M', after @ ..] => after.get(3..).unwrap_or_default(),
        [b'[', params @ ..] => {
            let end = params.iter().position(|b| (0x40..=0x7e).contains(b));
            end.map_or(&[], |end| &params[end + 1..])
        }
        [b'O', _, after @ ..] | [_, after @ ..] => after,
        [] => rest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_secs(1000);
    const LATER: Duration = Duration::from_secs(1010);

    /// Whether `typed`, one write after another, leaves text unsent 10 s on.
    fn held(typed: &[&[u8]]) -> bool {
        let mut draft = Draft::default();
        for bytes in typed {
            draft.typed(bytes, NOW);
        }
        draft.holds_for(LATER).is_some()
    }

    mod holds_for {
        use super::*;

        #[test]
        fn should_hold_nothing_back_before_anything_is_typed() {
            assert_eq!(Draft::default().holds_for(NOW), None);
        }

        #[test]
        fn should_wait_out_a_second_after_any_key() {
            let mut draft = Draft::default();
            draft.typed(b"\r", NOW);

            let soon = NOW + Duration::from_millis(400);
            assert_eq!(draft.holds_for(soon), Some(Duration::from_millis(600)));
            assert_eq!(draft.holds_for(NOW + QUIET), None);
        }

        #[test]
        fn should_give_up_on_text_left_for_two_minutes() {
            let mut draft = Draft::default();
            draft.typed(b"half a prom", NOW);

            assert_eq!(draft.holds_for(NOW + ABANDONED - QUIET), Some(QUIET));
            assert_eq!(draft.holds_for(NOW + ABANDONED), None);
        }
    }

    mod typed {
        use super::*;

        #[test]
        fn should_hold_text_until_it_is_sent_or_cleared() {
            assert!(held(&[b"half a prom"]));
            assert!(held(&["é".as_bytes()]));
            for end in [b"\r", b"\x03", b"\x15"] {
                assert!(!held(&[b"half a prom", end]), "{end:?}");
            }
            assert!(held(&[b"one\rtwo"]), "more after the Enter");
        }

        #[test]
        fn should_hold_a_paste_whatever_it_contains() {
            assert!(held(&[b"\x1b[200~one\rtwo\r\x1b[201~"]));
            assert!(
                held(&[b"\x1b[200~one\r", b"two\r\x1b[201~"]),
                "in two writes"
            );
            assert!(!held(&[b"\x1b[200~one\r\x1b[201~", b"\r"]));
        }

        #[test]
        fn should_ignore_keys_and_reports_that_type_nothing() {
            for keys in [
                b"\x1b[A".as_slice(), // Up
                b"\x1bOB",            // Down, application mode
                b"\x1b[1;5C",         // Ctrl-Right
                b"\x1b",              // Escape
                b"\t",                // Tab
                b"\x1b[<64;10;5M",    // the wheel, SGR
                b"\x1b[M !!",         // a click, X10
                b"\x1b[I\x1b[O",      // focus in and out
            ] {
                assert!(!held(&[keys]), "{keys:?}");
            }
        }

        #[test]
        fn should_keep_text_a_newline_key_is_added_to() {
            assert!(held(&[b"one", b"\x1b\r"]), "Alt-Enter");
            assert!(held(&[b"one", b"\n"]), "Ctrl-J");
        }
    }

    mod submitted {
        use super::*;

        #[test]
        fn should_leave_nothing_unsent() {
            let mut draft = Draft::default();
            draft.typed(b"half a prom", NOW);

            draft.submitted(NOW);

            assert_eq!(draft.holds_for(LATER), None);
        }
    }
}
