//! The WebSocket at `/v1/ws` (spec §5), with `sh` in real PTYs.

use std::time::Duration;

use agentdeck_core::AgentState;
use agentdeck_core::ws::{ClientMessage, Entity, ServerMessage};
use tokio_tungstenite::tungstenite;

use crate::support::TestDaemon;
use crate::support::terminal::{Place, daemon_with_shell_rules, printed, sh};
use crate::support::ws::{Frame, Ws, request};

mod get_v1_ws {
    use super::*;

    #[tokio::test]
    async fn should_refuse_an_upgrade_without_the_token_401() {
        let daemon = TestDaemon::start().await;

        let result = tokio_tungstenite::connect_async(request(&daemon, None)).await;

        match result {
            Err(tungstenite::Error::Http(response)) => assert_eq!(response.status(), 401),
            other => panic!("expected 401, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn should_refuse_a_wrong_token_401() {
        let daemon = TestDaemon::start().await;

        let result = tokio_tungstenite::connect_async(request(&daemon, Some("nope"))).await;

        assert!(matches!(result, Err(tungstenite::Error::Http(r)) if r.status() == 401));
    }

    mod attach {
        use super::*;

        #[tokio::test]
        async fn should_send_attached_then_the_screen_so_far() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place
                .spawn(
                    &daemon.client,
                    &sh("printf 'before \\033[1;31mattach'; sleep 60"),
                )
                .await;
            printed(&daemon.client, pane.id, "attach").await;
            let mut ws = Ws::connect(&daemon).await;

            ws.send(ClientMessage::Attach {
                pane: pane.id,
                channel: 3,
            })
            .await;

            let (channel, attached_pane, cols, rows, title) = ws
                .until(|frame| match frame {
                    Frame::Message(ServerMessage::Attached {
                        channel,
                        pane,
                        cols,
                        rows,
                        title,
                        ..
                    }) => Some((channel, pane, cols, rows, title)),
                    _ => None,
                })
                .await;
            assert_eq!(
                (channel, attached_pane, cols, rows, title.as_str()),
                (3, pane.id, 80, 24, "")
            );
            let Frame::Bytes(3, snapshot) = ws.next().await else {
                panic!("expected the snapshot on channel 3");
            };
            assert!(String::from_utf8_lossy(&snapshot).contains("\x1b[0;1;31ma"));
        }

        #[tokio::test]
        async fn should_end_the_snapshot_with_the_dir_the_shell_last_reported() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place
                .spawn(
                    &daemon.client,
                    &sh("printf '\\033]7;file://box/first\\007\\033]7;file://box/w/repo\\033\\\\$ '; sleep 60"),
                )
                .await;
            printed(&daemon.client, pane.id, "$ ").await;
            let mut ws = Ws::connect(&daemon).await;
            ws.attach(pane.id, 1).await;
            ws.send(ClientMessage::Detach { channel: 1 }).await;

            // A reattach, as after a `lagged` or a GUI restart, still carries it.
            ws.send(ClientMessage::Attach {
                pane: pane.id,
                channel: 2,
            })
            .await;

            let snapshot = ws
                .until(|frame| match frame {
                    Frame::Bytes(2, bytes) => Some(bytes),
                    _ => None,
                })
                .await;
            assert!(
                snapshot.ends_with(b"\x1b]7;file://box/w/repo\x1b\\"),
                "{:?}",
                String::from_utf8_lossy(&snapshot)
            );
        }

        #[tokio::test]
        async fn should_render_the_snapshot_like_the_pane() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place
                .spawn(&daemon.client, &sh("printf 'one\\ntwo\\n'; sleep 60"))
                .await;
            printed(&daemon.client, pane.id, "two").await;
            let mut ws = Ws::connect(&daemon).await;

            let screen = ws.attach(pane.id, 1).await;

            assert_eq!(screen.rows()[..2], ["one", "two"]);
        }

        #[tokio::test]
        async fn should_lose_and_double_nothing_between_the_snapshot_and_live_output() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place
                .spawn(
                    &daemon.client,
                    &sh(
                        "i=0; while [ $i -lt 3000 ]; do echo line$i; i=$((i+1)); done; \
                         echo end; sleep 60",
                    ),
                )
                .await;
            // Attach mid-stream.
            printed(&daemon.client, pane.id, "line200\r\n").await;
            let mut ws = Ws::connect(&daemon).await;

            let mut screen = ws.attach(pane.id, 1).await;
            screen.until(&mut ws, |screen| screen.shows("end")).await;

            let lines: Vec<String> = screen
                .all_rows()
                .into_iter()
                .filter(|row| row.starts_with("line"))
                .collect();
            let expected: Vec<String> = (0..3000).map(|i| format!("line{i}")).collect();
            assert_eq!(lines, expected);
        }

        #[tokio::test]
        async fn should_type_bytes_into_the_pane() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["cat"]).await;
            let mut ws = Ws::connect(&daemon).await;
            let mut screen = ws.attach(pane.id, 5).await;

            ws.type_bytes(5, b"ping\r").await;

            // The terminal's echo, then cat's copy.
            screen
                .until(&mut ws, |screen| {
                    screen.rows().iter().filter(|row| *row == "ping").count() == 2
                })
                .await;
        }

        #[tokio::test]
        async fn should_answer_not_found_for_an_unknown_pane() {
            let daemon = TestDaemon::start().await;
            let mut ws = Ws::connect(&daemon).await;

            ws.send(ClientMessage::Attach {
                pane: uuid::Uuid::now_v7().into(),
                channel: 2,
            })
            .await;

            let code = ws
                .until(|frame| match frame {
                    Frame::Message(ServerMessage::Error { channel, code, .. }) => {
                        Some((channel, code))
                    }
                    _ => None,
                })
                .await;
            assert_eq!(code, (Some(2), "not_found".to_owned()));
        }

        #[tokio::test]
        async fn should_stop_sending_after_detach() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["cat"]).await;
            let mut ws = Ws::connect(&daemon).await;
            ws.attach(pane.id, 1).await;

            ws.send(ClientMessage::Detach { channel: 1 }).await;
            ws.send(ClientMessage::Detach { channel: 1 }).await;

            // The second detach's error proves the first was handled; nothing else follows.
            ws.until(|frame| match frame {
                Frame::Message(ServerMessage::Error { code, .. }) if code == "not_attached" => {
                    Some(())
                }
                Frame::Bytes(..) => panic!("bytes after detach"),
                _ => None,
            })
            .await;
            daemon
                .client
                .pane_input()
                .id(pane.id)
                .body(agentdeck_client::types::PaneInput {
                    text: "after\r".into(),
                    when: agentdeck_client::types::InputWhen::Now,
                    submit: false,
                })
                .send()
                .await
                .expect("input");
            printed(&daemon.client, pane.id, "after").await;
            assert!(
                ws.quiet_but_for_pr_sync(Duration::from_millis(300))
                    .await
                    .is_none()
            );
        }
    }

    mod resize {
        use super::*;

        /// Types `stty size` and waits for `<rows> <cols>` to show `times` times.
        async fn stty_size(
            ws: &mut Ws,
            screen: &mut crate::support::ws::Screen,
            size: &str,
            times: usize,
        ) {
            ws.type_bytes(1, b"stty size\r").await;
            screen
                .until(ws, |screen| {
                    screen.rows().iter().filter(|row| *row == size).count() == times
                })
                .await;
        }

        /// Sends `primary` for the screen's channel and waits until the daemon has applied it,
        /// drawing what arrives meanwhile. The daemon handles one connection's messages in
        /// order but two connections' in any order, so another client's `resize` sent after
        /// this returns is the one that comes second (spec §5). The marker is the
        /// `not_attached` answer to a detach of a channel nothing is on.
        async fn make_primary(ws: &mut Ws, screen: &mut crate::support::ws::Screen, channel: u32) {
            const UNUSED: u32 = u32::MAX;
            ws.send(ClientMessage::Primary { channel }).await;
            ws.send(ClientMessage::Detach { channel: UNUSED }).await;
            ws.until(|frame| {
                screen.take(&frame);
                matches!(
                    frame,
                    Frame::Message(ServerMessage::Error { channel: Some(UNUSED), ref code, .. })
                        if code == "not_attached"
                )
                .then_some(())
            })
            .await;
        }

        #[tokio::test]
        async fn should_follow_the_primary_client_and_tell_the_others() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut primary = Ws::connect(&daemon).await;
            let mut other = Ws::connect(&daemon).await;
            let mut screen = primary.attach(pane.id, 1).await;
            other.attach(pane.id, 7).await;

            primary.send(ClientMessage::Primary { channel: 1 }).await;
            primary
                .send(ClientMessage::Resize {
                    channel: 1,
                    cols: 100,
                    rows: 30,
                })
                .await;

            other
                .expect(ServerMessage::Resize {
                    channel: 7,
                    cols: 100,
                    rows: 30,
                })
                .await;
            // The primary's own screen follows the size it asked for.
            screen.take(&Frame::Message(ServerMessage::Resize {
                channel: 1,
                cols: 100,
                rows: 30,
            }));
            stty_size(&mut primary, &mut screen, "30 100", 1).await;
        }

        /// As the GUI's canvas, which shows a pane's own grid beside the terminal that sizes it.
        #[tokio::test]
        async fn should_tell_a_clients_other_stream_of_the_same_pane() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut ws = Ws::connect(&daemon).await;
            ws.attach(pane.id, 1).await;
            ws.attach(pane.id, 7).await;

            let (cols, rows) = (100, 30);
            ws.send(ClientMessage::Primary { channel: 1 }).await;
            ws.send(ClientMessage::Resize {
                channel: 1,
                cols,
                rows,
            })
            .await;

            ws.expect(ServerMessage::Resize {
                channel: 7,
                cols,
                rows,
            })
            .await;
        }

        #[tokio::test]
        async fn should_refuse_a_resize_from_a_client_that_is_not_primary() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut primary = Ws::connect(&daemon).await;
            let mut other = Ws::connect(&daemon).await;
            let mut screen = primary.attach(pane.id, 1).await;
            other.attach(pane.id, 7).await;
            make_primary(&mut primary, &mut screen, 1).await;

            other
                .send(ClientMessage::Resize {
                    channel: 7,
                    cols: 50,
                    rows: 10,
                })
                .await;

            other
                .expect(ServerMessage::Resize {
                    channel: 7,
                    cols: 80,
                    rows: 24,
                })
                .await;
            stty_size(&mut primary, &mut screen, "24 80", 1).await;
        }

        #[tokio::test]
        async fn should_apply_the_size_a_client_asked_for_when_it_becomes_primary() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut first = Ws::connect(&daemon).await;
            let mut second = Ws::connect(&daemon).await;
            let mut screen = first.attach(pane.id, 1).await;
            second.attach(pane.id, 2).await;
            make_primary(&mut first, &mut screen, 1).await;
            second
                .send(ClientMessage::Resize {
                    channel: 2,
                    cols: 90,
                    rows: 20,
                })
                .await;
            second
                .expect(ServerMessage::Resize {
                    channel: 2,
                    cols: 80,
                    rows: 24,
                })
                .await;

            second.send(ClientMessage::Primary { channel: 2 }).await;

            first
                .until(|frame| {
                    screen.take(&frame);
                    matches!(
                        frame,
                        Frame::Message(ServerMessage::Resize {
                            cols: 90,
                            rows: 20,
                            ..
                        })
                    )
                    .then_some(())
                })
                .await;
            stty_size(&mut first, &mut screen, "20 90", 1).await;
        }
    }

    mod events {
        use super::*;

        #[tokio::test]
        async fn should_send_the_title_on_the_channel() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut ws = Ws::connect(&daemon).await;
            ws.attach(pane.id, 4).await;

            ws.type_bytes(4, b"printf '\\033]0;%s\\007' titled\r").await;

            ws.expect(ServerMessage::Title {
                channel: 4,
                title: "titled".into(),
            })
            .await;
        }

        #[tokio::test]
        async fn should_send_state_and_exit_to_clients_that_are_not_attached() {
            let daemon = daemon_with_shell_rules().await;
            let place = Place::new(&daemon).await;
            let mut ws = Ws::connect(&daemon).await;
            let mut sh_ws = Ws::connect(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            sh_ws.attach(pane.id, 1).await;

            sh_ws
                .type_bytes(1, b"printf '\\033]0;idle\\007'; echo set\r")
                .await;
            ws.expect(ServerMessage::State {
                pane: pane.id,
                state: AgentState::Idle,
            })
            .await;
            sh_ws.type_bytes(1, b"exit 4\r").await;

            ws.expect(ServerMessage::State {
                pane: pane.id,
                state: AgentState::Exited,
            })
            .await;
            ws.expect(ServerMessage::Exit {
                pane: pane.id,
                code: Some(4),
            })
            .await;
        }

        #[tokio::test]
        async fn should_send_changed_when_an_entity_changes() {
            let daemon = TestDaemon::start().await;
            let mut ws = Ws::connect(&daemon).await;

            let workspace = daemon
                .client
                .workspace_create()
                .body_map(|new| new.name("w"))
                .send()
                .await
                .expect("create a workspace")
                .into_inner();

            ws.expect(ServerMessage::Changed {
                entity: Entity::Workspace,
                id: workspace.id.to_string(),
            })
            .await;
        }

        #[tokio::test]
        async fn should_send_an_event_published_right_after_the_upgrade() {
            let daemon = TestDaemon::start().await;
            // Warm the client's connection pool, so the change below goes out at once.
            daemon
                .client
                .workspace_list()
                .send()
                .await
                .expect("list workspaces");

            for round in 0..20 {
                let mut ws = Ws::connect(&daemon).await;
                // No await between the 101 and the change: the daemon must already be
                // subscribed when the client sees the connection open.
                let workspace = daemon
                    .client
                    .workspace_create()
                    .body_map(|new| new.name(format!("w{round}")))
                    .send()
                    .await
                    .expect("create a workspace")
                    .into_inner();

                ws.expect(ServerMessage::Changed {
                    entity: Entity::Workspace,
                    id: workspace.id.to_string(),
                })
                .await;
            }
        }

        #[tokio::test]
        async fn should_send_changed_when_a_workspace_is_muted() {
            let daemon = TestDaemon::start().await;
            let workspace = daemon
                .client
                .workspace_create()
                .body_map(|new| new.name("w"))
                .send()
                .await
                .expect("create a workspace")
                .into_inner();
            let mut ws = Ws::connect(&daemon).await;

            daemon
                .client
                .workspace_update()
                .id(workspace.id)
                .body_map(|patch| patch.muted(Some(true)))
                .send()
                .await
                .expect("mute");

            ws.expect(ServerMessage::Changed {
                entity: Entity::Workspace,
                id: workspace.id.to_string(),
            })
            .await;
        }

        #[tokio::test]
        async fn should_send_changed_when_a_pane_is_created() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let mut ws = Ws::connect(&daemon).await;

            let pane = place.spawn(&daemon.client, &["cat"]).await;

            ws.expect(ServerMessage::Changed {
                entity: Entity::Pane,
                id: pane.id.to_string(),
            })
            .await;
        }
    }

    /// A shell pane with no `shell.toml` reads `working` only for output that is work (spec
    /// §7): what a command prints, not the shell's own prompt or the echo of what is typed at
    /// it, and not a redraw for a resize.
    mod shell_state {
        use agentdeck_core::PaneId;

        use super::*;
        use crate::support::ws::Screen;

        /// Output would publish `working` a tick and a settle (500 ms) after it; this is twice
        /// that.
        const SETTLED: Duration = Duration::from_secs(1);

        /// A command at work: in front of the shell, it prints a line every 200 ms for 3 s.
        const PRINTING: &[u8] = b"sh -c 'for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do echo tick; sleep 0.2; done'\r";

        fn is_state(frame: &Frame, pane: PaneId, state: AgentState) -> bool {
            matches!(
                frame,
                Frame::Message(ServerMessage::State { pane: p, state: s }) if *p == pane && *s == state
            )
        }

        /// Draws frames for `wait`, failing on a `working` state for `pane`.
        async fn never_working(ws: &mut Ws, screen: &mut Screen, pane: PaneId, wait: Duration) {
            let until = tokio::time::Instant::now() + wait;
            while let Some(left) = until.checked_duration_since(tokio::time::Instant::now()) {
                let Some(frame) = ws.quiet_for(left).await else {
                    return;
                };
                assert!(
                    !is_state(&frame, pane, AgentState::Working),
                    "read as working"
                );
                screen.take(&frame);
            }
        }

        /// Draws frames until `pane`'s state is `state`.
        async fn until_state(ws: &mut Ws, screen: &mut Screen, pane: PaneId, state: AgentState) {
            ws.until(|frame| {
                screen.take(&frame);
                is_state(&frame, pane, state).then_some(())
            })
            .await;
        }

        /// Draws frames until `pane`'s next state, and returns it.
        async fn next_state(ws: &mut Ws, screen: &mut Screen, pane: PaneId) -> AgentState {
            ws.until(|frame| {
                screen.take(&frame);
                match frame {
                    Frame::Message(ServerMessage::State { pane: p, state }) if p == pane => {
                        Some(state)
                    }
                    _ => None,
                }
            })
            .await
        }

        async fn resize(ws: &mut Ws, screen: &mut Screen) {
            ws.send(ClientMessage::Resize {
                channel: 1,
                cols: 100,
                rows: 30,
            })
            .await;
            screen.until(ws, |screen| screen.shows("redrawn")).await;
        }

        /// An interactive `sh` pane, attached on channel 1, at its prompt.
        async fn shell(daemon: &TestDaemon) -> (PaneId, Ws, Screen) {
            let place = Place::new(daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            printed(&daemon.client, pane.id, "$ ").await;
            let mut ws = Ws::connect(daemon).await;
            let screen = ws.attach(pane.id, 1).await;
            (pane.id, ws, screen)
        }

        #[tokio::test]
        async fn should_not_read_a_new_shell_as_working_for_what_it_prints_at_start_or_a_resize() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            // With job control on (`-m`), the inner `sh` is in front, as a command an rc file
            // runs is: what it prints before anything is typed doesn't count.
            let pane = place
                .spawn(
                    &daemon.client,
                    &sh("set -m; \
                         sh -c \"trap 'echo redrawn' WINCH; echo ready; sleep 60 & wait\"; \
                         exec sh"),
                )
                .await;
            let mut ws = Ws::connect(&daemon).await;
            let mut screen = ws.attach(pane.id, 1).await;
            screen.until(&mut ws, |screen| screen.shows("ready")).await;

            resize(&mut ws, &mut screen).await;

            never_working(&mut ws, &mut screen, pane.id, SETTLED).await;
            ws.type_bytes(1, PRINTING).await;
            until_state(&mut ws, &mut screen, pane.id, AgentState::Working).await;
        }

        #[tokio::test]
        async fn should_not_read_a_redraw_for_a_resize_as_working() {
            let daemon = TestDaemon::start().await;
            let (pane, mut ws, mut screen) = shell(&daemon).await;
            // A command in front that prints once, then redraws on a resize, and 2 s after it
            // prints again for 3 s. Its `""` keeps the echo of this line from showing
            // `redrawn`.
            ws.type_bytes(
                1,
                b"sh -c \"trap 'echo re\\\"\\\"drawn' WINCH; sleep 0.5; echo started; \
                  sleep 60 & wait; sleep 2; \
                  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do echo tick; sleep 0.2; done; \
                  sleep 60\"\r",
            )
            .await;
            until_state(&mut ws, &mut screen, pane, AgentState::Working).await;
            until_state(&mut ws, &mut screen, pane, AgentState::Unknown).await;

            resize(&mut ws, &mut screen).await;

            never_working(&mut ws, &mut screen, pane, SETTLED).await;
            // What it prints long after the resize counts again.
            until_state(&mut ws, &mut screen, pane, AgentState::Working).await;
        }

        #[tokio::test]
        async fn should_not_read_typing_at_the_prompt_as_working() {
            let daemon = TestDaemon::start().await;
            let (pane, mut ws, mut screen) = shell(&daemon).await;

            // One key at a time, as the user types: each echo is the shell's own output.
            for key in b"echo hi\r" {
                ws.type_bytes(1, &[*key]).await;
                never_working(&mut ws, &mut screen, pane, Duration::from_millis(150)).await;
            }
            never_working(&mut ws, &mut screen, pane, SETTLED).await;

            ws.type_bytes(1, PRINTING).await;
            until_state(&mut ws, &mut screen, pane, AgentState::Working).await;
        }

        #[tokio::test]
        async fn should_not_read_a_program_answering_each_key_as_working() {
            let daemon = TestDaemon::start().await;
            let (pane, mut ws, mut screen) = shell(&daemon).await;
            // In front, `cat` answers each line at once, as `less` redraws for each arrow key
            // the wheel sends.
            ws.type_bytes(1, b"cat\r").await;
            never_working(&mut ws, &mut screen, pane, Duration::from_millis(500)).await;

            for _ in 0..12 {
                ws.type_bytes(1, b"line\r").await;
                never_working(&mut ws, &mut screen, pane, Duration::from_millis(150)).await;
            }
            never_working(&mut ws, &mut screen, pane, SETTLED).await;
        }

        #[tokio::test]
        async fn should_turn_unknown_not_done_at_the_prompt_after_a_command() {
            let daemon = TestDaemon::start().await;
            let (pane, mut ws, mut screen) = shell(&daemon).await;
            ws.type_bytes(1, PRINTING).await;
            until_state(&mut ws, &mut screen, pane, AgentState::Working).await;

            assert_eq!(
                next_state(&mut ws, &mut screen, pane).await,
                AgentState::Unknown
            );
        }

        #[tokio::test]
        async fn should_turn_idle_not_done_when_a_shell_rule_reads_idle_after_a_command() {
            let daemon = daemon_with_shell_rules().await;
            let (pane, mut ws, mut screen) = shell(&daemon).await;
            // Prints for 3 s, then sets the title `shell.toml` reads as idle.
            ws.type_bytes(
                1,
                b"sh -c 'for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do echo tick; sleep 0.2; \
                  done; printf \"\\033]0;idle\\007\"'\r",
            )
            .await;
            until_state(&mut ws, &mut screen, pane, AgentState::Working).await;

            assert_eq!(
                next_state(&mut ws, &mut screen, pane).await,
                AgentState::Idle
            );
        }
    }

    mod lagged {
        use super::*;

        #[tokio::test]
        async fn should_tell_a_client_that_fell_more_than_1_mib_behind() {
            let daemon = TestDaemon::start().await;
            let place = Place::new(&daemon).await;
            let pane = place.spawn(&daemon.client, &["sh"]).await;
            let mut ws = Ws::connect_with_small_buffer(&daemon).await;
            ws.attach(pane.id, 1).await;

            // Stop reading while the pane prints far more than the socket buffers hold. The
            // quotes keep the terminal's echo of the command from matching `printed-it-all`.
            ws.type_bytes(
                1,
                b"head -c 24000000 /dev/zero | tr '\\0' x; echo; echo printed-''it-all\r",
            )
            .await;
            printed(&daemon.client, pane.id, "printed-it-all").await;

            ws.until(|frame| match frame {
                Frame::Message(ServerMessage::Lagged { channel: 1 }) => Some(()),
                _ => None,
            })
            .await;
        }
    }
}
