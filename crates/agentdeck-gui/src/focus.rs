//! The focus log (spec §11): with `RUST_LOG=agentdeck_gui::focus=debug`, the GUI logs where
//! the keyboard focus goes, to catch a Tab whose focus flashes and is lost (#443). Each line
//! names the key context path that holds focus (`Root > Workspace > Terminal`, or
//! `Root > AgentdeckDialog > Dialog`) and the focused handle's id. Of the keys, it names only Tab
//! and Shift-Tab, never what was typed. With the target off it installs nothing, so it costs
//! nothing.

use std::time::Duration;

use gpui::{App, Context, FocusHandle, KeyContext, Keystroke, Subscription, Window};

/// How long after a Tab the log looks at focus again, to catch focus taken a moment later.
const SETTLE: Duration = Duration::from_millis(250);

/// Starts logging focus in the window of the view `cx` belongs to, whose element tracks
/// `root`: each Tab and Shift-Tab with where focus was, which action took it and where focus
/// is right after, a frame later and 250 ms later; focus entering and leaving `root`; and
/// focus lost, as when the focused element leaves the window. The log lasts while the view
/// holds the subscriptions; none are made while the target is off.
pub fn watch<V: 'static>(
    root: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Vec<Subscription> {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return Vec::new();
    }
    let pressed = cx.intercept_keystrokes(|event, window, cx| {
        let Some(key) = navigation(&event.keystroke) else {
            return;
        };
        tracing::debug!(
            "{key} pressed at {}",
            place(&event.context_stack, window, cx)
        );
        window.defer(cx, move |window, cx| {
            tracing::debug!("after {key}: {}", focused(window, cx));
        });
        window.on_next_frame(move |window, cx| {
            tracing::debug!("a frame after {key}: {}", focused(window, cx));
        });
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = handle.update(cx, |_, window, cx| {
                tracing::debug!("{SETTLE:?} after {key}: {}", focused(window, cx));
            });
        })
        .detach();
    });
    let handled = cx.observe_keystrokes(|_, event, _, _| {
        let Some(key) = navigation(&event.keystroke) else {
            return;
        };
        let by = event
            .action
            .as_ref()
            .map_or("no binding", |action| action.name());
        tracing::debug!("{key} handled by {by} in {}", path(&event.context_stack));
    });
    let entered = cx.on_focus_in(root, window, |_, window, cx| {
        tracing::debug!("focus entered the app: {}", focused(window, cx));
    });
    let left = cx.on_focus_out(root, window, |_, _, window, cx| {
        tracing::debug!("focus left the app: {}", focused(window, cx));
    });
    let lost = cx.on_focus_lost(window, |_, window, cx| {
        tracing::debug!(
            "focus lost: the focused element left the window; {}",
            focused(window, cx)
        );
    });
    vec![pressed, handled, entered, left, lost]
}

/// `"tab"` or `"shift-tab"` for those keys with no other modifier, else `None`: the log never
/// names any other key.
fn navigation(keystroke: &Keystroke) -> Option<&'static str> {
    let m = &keystroke.modifiers;
    if keystroke.key != "tab" || m.control || m.alt || m.platform || m.function {
        return None;
    }
    Some(if m.shift { "shift-tab" } else { "tab" })
}

/// A key context path, outermost first: `Root > Workspace > Terminal`; `(none)` when empty.
fn path(stack: &[KeyContext]) -> String {
    if stack.is_empty() {
        return "(none)".into();
    }
    (stack.iter())
        .map(|context| format!("{context:?}"))
        .collect::<Vec<_>>()
        .join(" > ")
}

/// Where `stack` puts focus, with the focused handle: `Root > Dialog (FocusHandle(3v1))`.
fn place(stack: &[KeyContext], window: &Window, cx: &App) -> String {
    match window.focused(cx) {
        Some(handle) => format!("{} ({handle:?})", path(stack)),
        None => "nothing focused".into(),
    }
}

/// Where focus is now.
fn focused(window: &Window, cx: &App) -> String {
    place(&window.context_stack(), window, cx)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use brrritscold_core_gpui::Root;
    use gpui::{
        AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        Styled as _, TestAppContext, VisualTestContext, div,
    };
    use tracing_subscriber::EnvFilter;

    use super::*;

    mod navigation {
        use super::*;

        fn key(text: &'static str) -> Keystroke {
            Keystroke::parse(text).expect("a keystroke")
        }

        #[test]
        fn should_name_tab_and_shift_tab() {
            assert_eq!(navigation(&key("tab")), Some("tab"));
            assert_eq!(navigation(&key("shift-tab")), Some("shift-tab"));
        }

        #[test]
        fn should_name_no_other_key() {
            for text in [
                "a",
                "enter",
                "ctrl-tab",
                "ctrl-shift-tab",
                "alt-tab",
                "space",
            ] {
                assert_eq!(navigation(&key(text)), None, "{text}");
            }
        }
    }

    mod path {
        use super::*;

        #[test]
        fn should_join_the_contexts_outermost_first() {
            let stack = ["Root", "Workspace", "Terminal"].map(|name| {
                let mut context = KeyContext::default();
                context.add(name);
                context
            });

            assert_eq!(path(&stack), "Root > Workspace > Terminal");
        }

        #[test]
        fn should_say_none_for_an_empty_stack() {
            assert_eq!(path(&[]), "(none)");
        }
    }

    /// A buffer the log writes into.
    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Captured {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    impl Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A view with two fields to Tab between, logging focus as the shell does.
    struct Page {
        root: FocusHandle,
        first: FocusHandle,
        second: FocusHandle,
        _log: Vec<Subscription>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("Page")
                .track_focus(&self.root)
                .size_full()
                .child(
                    div()
                        .key_context("First")
                        .track_focus(&self.first)
                        .child("first"),
                )
                .child(
                    div()
                        .key_context("Second")
                        .track_focus(&self.second)
                        .child("second"),
                )
        }
    }

    /// Opens a [`Page`] with `filter` as `RUST_LOG`, its first field focused; returns what the
    /// log wrote, the subscriber's guard and the page.
    fn open<'a>(
        filter: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Captured,
        tracing::subscriber::DefaultGuard,
        gpui::Entity<Page>,
        &'a mut VisualTestContext,
    ) {
        let captured = Captured::default();
        let writer = captured.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_env_filter(EnvFilter::new(filter))
            .with_writer(move || writer.clone())
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        cx.update(brrritscold_core_gpui::init);
        let mut page = None;
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                let root = cx.focus_handle();
                let log = watch(&root, window, cx);
                Page {
                    root,
                    first: cx.focus_handle().tab_stop(true),
                    second: cx.focus_handle().tab_stop(true),
                    _log: log,
                }
            });
            page = Some(view.clone());
            Root::new(view, window, cx)
        });
        let cx = VisualTestContext::from_window(*window, cx).into_mut();
        let page = page.unwrap();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.focus(&page.read(cx).first.clone(), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (captured, guard, page, cx)
    }

    #[gpui::test]
    fn should_log_where_a_tab_moved_focus(cx: &mut TestAppContext) {
        let (captured, _guard, page, cx) = open("agentdeck_gui::focus=debug", cx);

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();

        let text = captured.text();
        assert!(
            cx.update(|window, cx| page.read(cx).second.is_focused(window)),
            "Tab didn't move focus"
        );
        assert!(
            text.contains("tab pressed at Root > Page > First"),
            "{text}"
        );
        assert!(text.contains("tab handled by root::Tab"), "{text}");
        assert!(text.contains("after tab: Root > Page > Second"), "{text}");
    }

    #[gpui::test]
    fn should_log_shift_tab_by_name(cx: &mut TestAppContext) {
        let (captured, _guard, _, cx) = open("agentdeck_gui::focus=debug", cx);

        cx.simulate_keystrokes("shift-tab");
        cx.run_until_parked();

        let text = captured.text();
        assert!(text.contains("shift-tab pressed at"), "{text}");
    }

    #[gpui::test]
    fn should_never_name_another_key(cx: &mut TestAppContext) {
        let (captured, _guard, _, cx) = open("agentdeck_gui::focus=debug", cx);

        cx.simulate_keystrokes("x enter");
        cx.run_until_parked();

        let text = captured.text();
        assert!(!text.contains("pressed"), "{text}");
        assert!(!text.contains("enter"), "{text}");
    }

    #[gpui::test]
    fn should_log_nothing_without_the_target(cx: &mut TestAppContext) {
        let (captured, _guard, page, cx) = open("info", cx);

        cx.simulate_keystrokes("tab");
        cx.run_until_parked();

        assert_eq!(captured.text(), "");
        assert!(page.read_with(cx, |page, _| page._log.is_empty()));
    }
}
