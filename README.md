# agentdeck

An agent workspace GUI for Linux. Agents run as real CLIs (Claude Code or Codex; any other CLI through the HTTP API) in terminals grouped into Workspaces, each linking the GitHub Repositories it works on. agentdeck keeps your GitHub pull requests in one view, by Repository, and (in v1.1) adds channels between agents. It doesn't brief agents on their work: they read their own `CLAUDE.md` or `AGENTS.md`, and you hand them work by pasting or with `agentdeck agent send`.

It is three programs in one Cargo workspace:

- `agentdeckd`, a local daemon that owns the terminals and the data;
- `agentdeck-gui`, a GPUI window that attaches to the daemon;
- `agentdeck`, a CLI that agents and scripts use; every Pane finds it on its `PATH`.

The decisions are in [the v1 map](https://github.com/bRRRITSCOLD/agentdeck/issues/1), and the spec is [`docs/spec.md`](docs/spec.md).

## Develop

Linux only. Install GPUI's system packages once with `script/install-linux-deps.sh` (Ubuntu 24.04), and [cargo-nextest](https://nexte.st) at the version `.config/nextest.toml` requires.

```sh
cargo ci                    # what CI runs: fmt, clippy, unit, integration and doc, warnings denied
cargo test-unit             # one tier; `cargo test-integration` for the other
cargo run -p agentdeck-gui  # the GUI
cargo xtask openapi         # rewrite openapi.json after changing the daemon's API
cargo xtask client          # then regenerate agentdeck-client from it
script/record-pty.py        # record an agent CLI's output as state-rule fixtures (spec §7)
```

### Run the dev build

`cargo build` puts all three programs in `target/debug`. Put that first on `PATH` in the shell you test from, so `agentdeck` and `agentdeckd` are found:

```sh
export PATH="$PWD/target/debug:$PATH"
agentdeck-gui &          # starts agentdeckd if none is running
agentdeck ws ls          # the CLI talks to the same daemon
agentdeck agent ls       # pane ids, for `agentdeck agent send <pane>`
agentdeck pr ls          # your pull requests
```

Or install them: `for c in agentdeck agentdeckd agentdeck-gui; do cargo install --locked --path crates/$c; done`.

- **After a pull:** a GUI newer than the running daemon shows an "older daemon" banner; press **Restart** (or `agentdeck daemon restart`). Running agents resume.
- **The domain reset:** the first daemon from after it finds a database with tasks in it, moves it aside to `agentdeck.db.pre-domain-reset` (with its `-wal` and `-shm` files) and starts empty: your Workspaces, Panes and Links are gone, and PRs come back with the next sync. Nothing upgrades the old file; it stays there, and so do scratch folders under `workspaces/`. The removed code is in the tag `pre-domain-reset`.
- **Workspaces have no folder:** a Workspace is a name, the Repositories it links and its Panes, so its agents work in any repo. A new Pane starts in the focused Pane's folder, or in `~` when the Workspace has none. Updating drops each Workspace's folder from the database and deletes nothing on disk: a scratch folder agentdeck made stays under `~/.local/share/agentdeck/workspaces/` until you remove it. `agentdeck ws new <name>` makes one, and `agentdeck repo link owner/name --ws <name>` links a Repository to it.
- **Stop everything:** while agents run, closing the window asks "Quit agentdeck?" first (spec §11): agents keep running in `agentdeckd` unless you tick **Stop the agents**. `pkill -TERM agentdeckd` stops the daemon and every pane's process, but the next daemon to start (the GUI or the CLI starts one when it opens) resumes every pane that hadn't exited (spec §2, §6). To end the agents for good, close their panes or stop them first.
- **A daemon by hand:** with the GUI closed, `pkill -TERM agentdeckd`, then start one yourself, e.g. `GH_TOKEN=… agentdeckd &`, before `agentdeck-gui`. A second `agentdeckd` while one is healthy exits 1 with "another agentdeckd is running".

### Agents you start yourself

Every Pane's `PATH` ends with the folder holding `agentdeckd`, so any agent in a Pane, launched by agentdeck or started in a shell, can run `agentdeck` when it is installed beside `agentdeckd`. agentdeck tells an agent how to answer a channel post, under each post, and tells the Claude Code it starts how to post on its own. The rest is up to you: to have every agent know the commands, Codex and the ones you start in a shell included, paste this into your `CLAUDE.md` or `AGENTS.md`:

```markdown
## agentdeck

In an agentdeck Pane, `agentdeck` is on your PATH and `$AGENTDECK_WORKSPACE` names your Workspace.

- Its pull requests: `agentdeck pr ls --ws "$AGENTDECK_WORKSPACE" --json`
- The repositories it links: `agentdeck repo ls --ws "$AGENTDECK_WORKSPACE" --json`

Ask GitHub (`gh`) for a pull request's diff, checks and reviews.

A line starting `#impl (lead):` is a post by the agent `lead` in the channel `impl`; `(user)` is me.

- Answer there: `agentdeck send impl "<text>"`. Post only when someone needs it: every other agent in the channel stops to read it.
- Channels and who is in them: `agentdeck channel ls`; read one back: `agentdeck channel log impl`
- Join or leave one: `agentdeck channel join impl`, `agentdeck channel leave impl`
```

To hand a running agent work, paste it into its Pane, or send it from a shell: `agentdeck agent send <pane> "<text>"` waits until the Pane is idle or done (never while it is blocked), then types the text and presses Enter (`--now` types it at once).

To let agents work together, put them in a channel: `agentdeck channel new impl --ws <ws>`, then `agentdeck channel join impl <agent> --ws <ws>` for each (`agent ls` prints their names). A post reaches every other member once it is idle or done; you post with `agentdeck send impl "<text>" --ws <ws>`. After 20 agent posts in a row the channel pauses until you post or run `agentdeck channel resume impl --ws <ws>`; to pause it yourself, run `agentdeck channel pause impl --ws <ws>`. Settings has the 20, as does `agentdeck config set channels.pause_after 50`; `0` turns the pause off.

Each agent's own permissions still stand between it and a channel:

- **Claude Code** asks before it first runs `agentdeck send`. To let it post without asking, add `"Bash(agentdeck send:*)"` to `permissions.allow` in `~/.claude/settings.json`.
- **Codex** runs commands in a sandbox that can't reach `agentdeckd`, so it asks before every post, and `codex exec`, which can't ask, fails to post. To let it post without asking, click **Always allow** when the canvas offers it, or run `agentdeck codex allow-send`. Both show you the change first, then add this line to `~/.codex/rules/agentdeck.rules`, which lets `agentdeck send` out of the sandbox and nothing else. You can also add it yourself. Restart any Codex that is running:

  ```python
  prefix_rule(pattern = ["agentdeck", "send"], decision = "allow")
  ```

agentdeck no longer has an MCP server: if you added one with an older `agentdeck mcp install`, remove it with `claude mcp remove --scope user agentdeck` and by deleting `[mcp_servers.agentdeck]` from `~/.codex/config.toml`.

### A scratch instance

Every file agentdeck keeps follows the XDG variables, so a scratch instance that never touches your real one is a temp dir away:

```sh
d=$(mktemp -d); mkdir -m 700 "$d/run"
export XDG_RUNTIME_DIR="$d/run" XDG_DATA_HOME="$d/data" XDG_STATE_HOME="$d/state" XDG_CONFIG_HOME="$d/config"
export AGENTDECK_KEYRING=memory   # an in-memory keyring, not your saved GitHub token
unset GH_TOKEN                    # no token from the environment
# `gh auth token` is still tried: put a `gh` that exits 1 first on PATH to keep it off your GitHub
agentdeck-gui
```

Its log is `$XDG_STATE_HOME/agentdeck/agentdeckd.log`. `AGENTDECK_GITHUB_API`, `AGENTDECK_GITHUB_REST_API` and `AGENTDECK_GITHUB_OAUTH` point PR sync, Repository lookups and sign-in at a fake GitHub, as the integration tier does.

### Desktop entry

For GNOME to group the window and its notifications under one dock icon, and show the app's icon there, install the binaries (above), then the desktop file and the icons once:

```sh
mkdir -p ~/.local/share/applications
sed "s|^Exec=agentdeck-gui\$|Exec=$(command -v agentdeck-gui)|" packaging/agentdeck.desktop > ~/.local/share/applications/agentdeck.desktop
mkdir -p ~/.local/share/icons && cp -r packaging/icons/hicolor ~/.local/share/icons/
```

The `sed` writes the binary's full path into `Exec`. GNOME ignores a desktop file whose `Exec` program isn't on the session's `PATH`, and `~/.cargo/bin` usually isn't on it (only your shell's), so with the plain `Exec=agentdeck-gui` the window shows a generic icon.

| Crate | Kind | |
|---|---|---|
| `agentdeck` | bin | the CLI |
| `agentdeckd` | bin | the daemon |
| `agentdeck-gui` | bin | the GPUI app, on `brrritscold-core-gpui` |
| `agentdeck-client` | lib | the generated HTTP client |
| `agentdeck-core` | lib | GPUI-free domain types |
| `agentdeck-notify` | lib | the GUI's desktop notifications, over one D-Bus connection |
| `xtask` | bin | workspace tasks |

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
