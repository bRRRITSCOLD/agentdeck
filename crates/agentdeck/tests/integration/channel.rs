//! `agentdeck send`, `agentdeck channel …` and agents' names (spec §14), run as the user would
//! from any shell, and as an agent would inside its pane: with the environment a pane has.

use std::ffi::OsString;

use serde_json::Value;

use crate::support::{Run, TestEnv, agent_typed, eventually, shell_pane, short, text};

/// A workspace `web` and its id.
fn web(env: &TestEnv) -> Value {
    env.workspace("web")
}

/// Launches Claude Code in `web`; the pane's id. The first is `claude`, then `claude-2`, ….
fn launch(env: &TestEnv) -> String {
    text(&env.json(&["agent", "new", "--ws", "web"]), "id").to_owned()
}

/// Runs `agentdeck <args>` inside `pane` of `workspace`.
fn inside(env: &TestEnv, workspace: &Value, pane: &str, args: &[&str]) -> Run {
    env.run_with(
        args,
        &[
            ("AGENTDECK_PANE", &OsString::from(pane)),
            (
                "AGENTDECK_WORKSPACE",
                &OsString::from(text(workspace, "id")),
            ),
        ],
    )
}

/// What `run`, which must have succeeded, printed.
fn printed(run: Run) -> String {
    assert!(run.success, "{}{}", run.stdout, run.stderr);
    run.stdout
}

/// `author: text` of each post in `web`'s channel `impl`, oldest first.
fn log(env: &TestEnv) -> Vec<String> {
    let log = env.json(&["channel", "log", "impl", "--ws", "web"]);
    (log.as_array().expect("a list").iter())
        .map(|post| format!("{}: {}", text(post, "author"), text(post, "text")))
        .collect()
}

mod send {
    use super::*;

    #[test]
    fn should_post_as_the_panes_agent_and_reach_the_others() {
        let env = TestEnv::new();
        let web = web(&env);
        let (lead, other) = (launch(&env), launch(&env));
        printed(inside(&env, &web, &lead, &["channel", "new", "impl"]));
        for pane in [&lead, &other] {
            let joined = printed(inside(&env, &web, pane, &["channel", "join", "impl"]));
            assert!(joined.ends_with(" joined #impl\n"), "{joined}");
        }

        let sent = inside(&env, &web, &lead, &["send", "#impl", "Ready for review"]);

        assert_eq!(printed(sent), "posted to #impl\n");
        assert_eq!(log(&env), ["claude: Ready for review"]);
        let post = "#impl (claude): Ready for review\n(agentdeck channel. You are claude-2;";
        eventually("the post to reach the other agent", || {
            agent_typed(&env, &other).starts_with(post).then_some(())
        });
        assert_eq!(agent_typed(&env, &lead), "");
    }

    #[test]
    fn should_post_as_the_user_outside_a_pane_and_at_a_plain_shell_in_one() {
        let env = TestEnv::new();
        let web = web(&env);
        env.ok(&["channel", "new", "impl", "--ws", "web"]);
        let shell = shell_pane(&env, &web, "sleep 60");

        env.ok(&["send", "impl", "from outside", "--ws", "web"]);
        printed(inside(
            &env,
            &web,
            &shell,
            &["send", "impl", "from a shell"],
        ));

        assert_eq!(log(&env), ["user: from outside", "user: from a shell"]);
    }

    #[test]
    fn should_refuse_a_listeners_post() {
        let env = TestEnv::new();
        let web = web(&env);
        let pane = launch(&env);
        env.ok(&["channel", "new", "impl", "--ws", "web"]);
        let join = [
            "channel", "join", "impl", "claude", "--listen", "--ws", "web",
        ];
        assert_eq!(env.ok(&join), "claude joined #impl, listening\n");

        let refused = inside(&env, &web, &pane, &["send", "impl", "hi"]);

        assert!(!refused.success);
        assert!(
            refused.stderr.contains("(listen_only)"),
            "{}",
            refused.stderr
        );
    }

    #[test]
    fn should_say_a_paused_channel_holds_an_agents_post_until_the_user_resumes_it() {
        let env = TestEnv::new();
        let web = web(&env);
        let pane = launch(&env);
        printed(inside(&env, &web, &pane, &["channel", "new", "impl"]));
        printed(inside(&env, &web, &pane, &["channel", "join", "impl"]));
        for n in 1..=20 {
            let sent = inside(&env, &web, &pane, &["send", "impl", &format!("post {n}")]);
            assert_eq!(printed(sent), "posted to #impl\n");
        }

        let held = inside(&env, &web, &pane, &["send", "impl", "one more"]);

        assert_eq!(
            printed(held),
            "held: #impl is paused until the user resumes it\n"
        );
        let listed = env.ok(&["channel", "ls"]);
        assert!(
            listed.contains("#impl (paused, 1 held)  web        claude"),
            "{listed}"
        );
        let refused = inside(&env, &web, &pane, &["channel", "resume", "impl"]);
        assert!(!refused.success);
        assert_eq!(
            refused.stderr,
            "agentdeck: only the user can resume a paused channel\n"
        );
        let resume = ["channel", "resume", "impl", "--ws", "web"];
        assert_eq!(env.ok(&resume), "resumed #impl\n");
        assert_eq!(env.ok(&resume), "#impl isn't paused\n");
    }

    #[test]
    fn should_be_held_once_the_user_pauses_the_channel_which_an_agent_cannot() {
        let env = TestEnv::new();
        let web = web(&env);
        let pane = launch(&env);
        printed(inside(&env, &web, &pane, &["channel", "new", "impl"]));
        printed(inside(&env, &web, &pane, &["channel", "join", "impl"]));

        let refused = inside(&env, &web, &pane, &["channel", "pause", "impl"]);
        assert!(!refused.success);
        assert_eq!(
            refused.stderr,
            "agentdeck: only the user can pause a channel\n"
        );
        let pause = ["channel", "pause", "impl", "--ws", "web"];
        assert_eq!(env.ok(&pause), "paused #impl\n");
        assert_eq!(env.ok(&pause), "#impl is already paused\n");

        let held = inside(&env, &web, &pane, &["send", "impl", "hi"]);

        assert_eq!(
            printed(held),
            "held: #impl is paused until the user resumes it\n"
        );
        let listed = env.ok(&["channel", "ls"]);
        assert!(listed.contains("#impl (paused, 1 held)"), "{listed}");
    }

    #[test]
    fn should_ask_for_a_workspace_when_a_name_has_none() {
        let env = TestEnv::new();
        web(&env);
        let made = env.json(&["channel", "new", "impl", "--ws", "web"]);

        let refused = env.fails(&["send", "impl", "hi"]);

        assert!(refused.contains("pass --ws"), "{refused}");
        env.ok(&["send", text(&made, "id"), "by its id"]);
        assert_eq!(log(&env), ["user: by its id"]);
    }

    #[test]
    fn should_fail_for_a_channel_its_workspace_does_not_have() {
        let env = TestEnv::new();
        web(&env);
        env.workspace("api");
        env.ok(&["channel", "new", "impl", "--ws", "web"]);

        let err = env.fails(&["send", "impl", "hi", "--ws", "api"]);

        assert!(
            err.contains("no channel #impl in that workspace (not_found)"),
            "{err}"
        );
    }
}

mod commands {
    use super::*;

    #[test]
    fn should_list_them_with_their_workspace_and_members() {
        let env = TestEnv::new();
        web(&env);
        env.workspace("api");
        assert_eq!(env.ok(&["channel", "ls"]), "no channels\n");
        let (first, _) = (launch(&env), launch(&env));
        env.ok(&["channel", "new", "impl", "--ws", "web"]);
        env.ok(&["channel", "new", "#review", "--ws", "api"]);
        // By its pane's short id, and by its name.
        env.ok(&["channel", "join", "impl", short(&first), "--ws", "web"]);
        env.ok(&[
            "channel", "join", "impl", "claude-2", "--listen", "--ws", "web",
        ]);

        let all = env.ok(&["channel", "ls"]);
        let one = env.ok(&["channel", "ls", "--ws", "api"]);

        assert_eq!(
            all,
            "CHANNEL  WORKSPACE  MEMBERS\n\
             #impl    web        claude, claude-2 (listening)\n\
             #review  api        -\n"
        );
        assert_eq!(one, "CHANNEL  WORKSPACE  MEMBERS\n#review  api        -\n");
    }

    #[test]
    fn should_rename_leave_and_delete_one() {
        let env = TestEnv::new();
        let web = web(&env);
        let pane = launch(&env);
        env.ok(&["channel", "new", "impl", "--ws", "web"]);
        printed(inside(&env, &web, &pane, &["channel", "join", "impl"]));

        let renamed = env.ok(&["channel", "rename", "impl", "build", "--ws", "web"]);
        assert_eq!(renamed, "renamed #impl to #build\n");
        let left = inside(&env, &web, &pane, &["channel", "leave", "build"]);
        assert_eq!(printed(left), "claude left #build\n");
        let again = env.fails(&["channel", "leave", "build", "claude", "--ws", "web"]);
        assert!(again.contains("(not_found)"), "{again}");
        let deleted = env.ok(&["channel", "rm", "build", "--ws", "web"]);
        assert_eq!(deleted, "deleted #build\n");
        assert_eq!(env.ok(&["channel", "ls"]), "no channels\n");
    }

    #[test]
    fn should_ask_for_the_pane_to_join_outside_one() {
        let env = TestEnv::new();
        web(&env);
        env.ok(&["channel", "new", "impl", "--ws", "web"]);

        let refused = env.fails(&["channel", "join", "impl", "--ws", "web"]);

        assert!(refused.contains("name the pane"), "{refused}");
        let unknown = env.fails(&["channel", "join", "impl", "lead", "--ws", "web"]);
        assert!(unknown.contains("no agent is called `lead`"), "{unknown}");
    }

    #[test]
    fn should_print_the_newest_posts_oldest_first() {
        let env = TestEnv::new();
        web(&env);
        env.ok(&["channel", "new", "impl", "--ws", "web"]);
        assert_eq!(
            env.ok(&["channel", "log", "impl", "--ws", "web"]),
            "no posts\n"
        );
        for post in ["one", "two\nlines", "three"] {
            env.ok(&["send", "impl", post, "--ws", "web"]);
        }

        let log = env.ok(&["channel", "log", "impl", "--limit", "2", "--ws", "web"]);

        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert!(lines[0].ends_with("  user: two"), "{log}");
        assert_eq!(lines[1], "    lines");
        assert!(lines[2].ends_with("  user: three"), "{log}");
    }
}

mod agent_names {
    use super::*;

    #[test]
    fn should_launch_an_agent_by_a_name_and_rename_it() {
        let env = TestEnv::new();
        web(&env);
        let pane = env.json(&["agent", "new", "--ws", "web", "--name", "lead"]);
        assert_eq!(text(&pane, "name"), "lead");
        let id = text(&pane, "id");

        let renamed = env.ok(&["agent", "rename", short(id), "boss"]);

        assert_eq!(renamed, format!("renamed {id} to boss\n"));
        let listed = env.json(&["agent", "ls"]);
        assert_eq!(listed[0]["name"], "boss");
    }

    /// An agent may take the lead itself (spec §16).
    #[test]
    fn should_let_an_agent_make_itself_an_orchestrator_inside_its_pane() {
        let env = TestEnv::new();
        let web = web(&env);
        let lead = launch(&env);

        let marked = printed(inside(&env, &web, &lead, &["agent", "orchestrator", &lead]));

        assert_eq!(marked, "claude is an orchestrator\n");
    }

    #[test]
    fn should_refuse_a_name_another_agent_has() {
        let env = TestEnv::new();
        web(&env);
        launch(&env);

        let taken = env.fails(&["agent", "new", "--ws", "web", "--name", "claude"]);

        assert!(taken.contains("(name_taken)"), "{taken}");
    }
}
