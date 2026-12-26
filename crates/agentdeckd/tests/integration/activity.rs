//! What an agent's card shows that the daemon supplies (spec §15): its last line and when it
//! last printed, over REST and as `activity`, when its state last changed, and the branch and
//! Repository of its folder. The agents are the stubs in `support::agents`.

use std::time::{Duration, Instant};

use agentdeck_client::Client;
use agentdeck_client::types::{InputWhen, Pane, PaneInput};
use agentdeck_core::ws::{Entity, ServerMessage};
use agentdeck_core::{Agent, AgentState, PaneId};

use crate::support::TestDaemon;
use crate::support::agents::print;
use crate::support::git::{git, init_with_commit};
use crate::support::terminal::{Place, eventually, in_state, printed, sh};
use crate::support::ws::{Frame, Ws};

async fn read(client: &Client, pane: PaneId) -> Pane {
    let read = client.pane_get().id(pane).send().await;
    read.expect("read the pane").into_inner()
}

/// Types `text` into the pane at once, with `submit` as a message then Enter.
async fn input(client: &Client, pane: PaneId, text: &str, submit: bool) {
    let body = PaneInput {
        text: text.into(),
        when: InputWhen::Now,
        submit,
    };
    let typed = client.pane_input().id(pane).body(body).send().await;
    typed.expect("type into the pane");
}

/// The next `activity` of `pane` that says `line`, and the time it gives.
async fn told(ws: &mut Ws, pane: PaneId, line: &str) -> Option<String> {
    ws.until(|frame| match frame {
        Frame::Message(ServerMessage::Activity {
            pane: of,
            line: Some(said),
            at,
        }) if of == pane && said == line => Some(at),
        _ => None,
    })
    .await
}

/// Claude Code at its prompt, idle.
async fn idle_claude(daemon: &TestDaemon, place: &Place) -> PaneId {
    let pane = place.launch(&daemon.client, Agent::Claude).await.id;
    in_state(&daemon.client, pane, AgentState::Idle).await;
    pane
}

/// A permission prompt, on a cleared screen.
const DIALOG: &str = "\x1b[2J\x1b[H Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No\r\n\r\n \
                      Esc to cancel · Tab to amend";

mod last_line {
    use super::*;

    #[tokio::test]
    async fn should_tell_every_client_what_an_agent_writes_and_when() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle_claude(&daemon, &place).await;
        let mut ws = Ws::connect(&daemon).await;
        let before = chrono::Utc::now();

        print(
            &daemon,
            pane,
            "\r\n● Updated tabs.tsx\r\n────────\r\n❯ \r\n",
        );

        let at = told(&mut ws, pane, "● Updated tabs.tsx")
            .await
            .expect("a time");
        let printed: chrono::DateTime<chrono::Utc> = at.parse().expect("an RFC 3339 time");
        // The daemon reads the pane's clock and the wall clock one after the other.
        let slack = chrono::TimeDelta::milliseconds(50);
        assert!(
            printed >= before - slack && printed <= chrono::Utc::now() + slack,
            "{at}"
        );
        let read = read(&daemon.client, pane).await;
        assert_eq!(read.last_line.as_deref(), Some("● Updated tabs.tsx"));
        assert_eq!(read.active_at, Some(at));
    }

    #[tokio::test]
    async fn should_tell_at_most_once_a_second_and_always_the_last_line() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle_claude(&daemon, &place).await;
        let mut ws = Ws::connect(&daemon).await;
        let started = Instant::now();

        for n in 1..=30 {
            print(&daemon, pane, &format!("\r\n● line {n}"));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut told = 0;
        ws.until(|frame| match frame {
            Frame::Message(ServerMessage::Activity { line, .. }) => {
                told += 1;
                (line.as_deref() == Some("● line 30")).then_some(())
            }
            _ => None,
        })
        .await;

        let seconds = started.elapsed().as_secs();
        assert!(told <= seconds + 1, "{told} in {seconds} s");
    }

    #[tokio::test]
    async fn should_be_the_question_while_the_agent_is_blocked() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle_claude(&daemon, &place).await;
        let mut ws = Ws::connect(&daemon).await;

        print(&daemon, pane, DIALOG);

        told(&mut ws, pane, "Do you want to proceed?").await;
        let blocked = read(&daemon.client, pane).await;
        assert_eq!(blocked.state, AgentState::Blocked);
    }

    #[tokio::test]
    async fn should_say_nothing_for_a_shell_hosting_no_agent() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let mut ws = Ws::connect(&daemon).await;
        let shell = place
            .spawn(&daemon.client, &sh("echo hi; exec sleep 600"))
            .await;
        printed(&daemon.client, shell.id, "hi").await;
        // An agent that starts and writes after it: what the shell printed would come first.
        let agent = idle_claude(&daemon, &place).await;
        print(&daemon, agent, "\r\n● hello\r\n");

        let first = ws
            .until(|frame| match frame {
                Frame::Message(ServerMessage::Activity { pane, line, .. }) => {
                    assert_ne!(pane, shell.id, "said {line:?}");
                    (line.as_deref() == Some("● hello")).then_some(pane)
                }
                _ => None,
            })
            .await;

        assert_eq!(first, agent);
        let shell = read(&daemon.client, shell.id).await;
        assert_eq!((shell.last_line, shell.active_at), (None, None));
    }

    #[tokio::test]
    async fn should_be_a_hosted_agents_until_it_leaves_its_shell() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let shell = place.spawn(&daemon.client, &["sh"]).await.id;
        printed(&daemon.client, shell, "$ ").await;
        input(&daemon.client, shell, "claude\r", false).await;
        in_state(&daemon.client, shell, AgentState::Idle).await;
        let mut ws = Ws::connect(&daemon).await;
        print(&daemon, shell, "\r\n● hosted\r\n");
        told(&mut ws, shell, "● hosted").await;

        input(&daemon.client, shell, "/exit", true).await;

        eventually("the shell to say nothing", || async {
            let shell = read(&daemon.client, shell).await;
            (shell.last_line.is_none() && shell.active_at.is_none()).then_some(())
        })
        .await;
    }

    #[tokio::test]
    async fn should_stay_once_the_agent_has_exited() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let pane = idle_claude(&daemon, &place).await;
        let mut ws = Ws::connect(&daemon).await;
        print(&daemon, pane, "\r\n● done\r\n");
        told(&mut ws, pane, "● done").await;

        let stopped = daemon.client.pane_stop().id(pane).send().await;
        stopped.expect("stop the agent");

        let exited = in_state(&daemon.client, pane, AgentState::Exited).await;
        assert_eq!(exited.last_line.as_deref(), Some("● done"));
    }
}

mod state_at {
    use super::*;

    #[tokio::test]
    async fn should_be_when_the_state_last_changed() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        let launched = place.launch(&daemon.client, Agent::Claude).await;
        let idle = in_state(&daemon.client, launched.id, AgentState::Idle).await;
        print(&daemon, launched.id, DIALOG);
        let blocked = in_state(&daemon.client, launched.id, AgentState::Blocked).await;

        assert_eq!(launched.state_at, None, "it has had no state yet");
        let idle = idle.state_at.expect("a time");
        assert!(launched.created_at < idle, "times sort as text");
        assert!(idle < blocked.state_at.expect("a time"));
    }
}

mod checkout {
    use super::*;

    #[tokio::test]
    async fn should_be_the_branch_and_repository_of_the_panes_folder() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        init_with_commit(&place.dir);
        let origin = "https://github.com/acme/widgets.git";
        git(&place.dir, &["remote", "add", "origin", origin]);

        let pane = place.launch(&daemon.client, Agent::Claude).await.id;

        let read = eventually("the branch to be read", || async {
            let pane = read(&daemon.client, pane).await;
            pane.branch.is_some().then_some(pane)
        })
        .await;
        assert_eq!(read.branch.as_deref(), Some("main"));
        let repository = read.repository.map(|name| name.to_string());
        assert_eq!(repository.as_deref(), Some("acme/widgets"));
    }

    #[tokio::test]
    async fn should_be_read_again_once_the_pane_prints_and_sent_as_a_changed_pane() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;
        init_with_commit(&place.dir);
        let pane = idle_claude(&daemon, &place).await;
        assert_eq!(
            read(&daemon.client, pane).await.branch.as_deref(),
            Some("main")
        );
        let mut ws = Ws::connect(&daemon).await;

        git(&place.dir, &["switch", "--quiet", "-c", "feat/tabs"]);
        print(&daemon, pane, "\r\n● Switched\r\n");

        ws.expect(ServerMessage::Changed {
            entity: Entity::Pane,
            id: pane.to_string(),
        })
        .await;
        let read = read(&daemon.client, pane).await;
        assert_eq!(read.branch.as_deref(), Some("feat/tabs"));
    }

    #[tokio::test]
    async fn should_be_nothing_outside_a_repo() {
        let daemon = TestDaemon::start().await;
        let place = Place::new(&daemon).await;

        let pane = idle_claude(&daemon, &place).await;

        let read = read(&daemon.client, pane).await;
        assert_eq!((read.branch, read.repository), (None, None));
    }
}
