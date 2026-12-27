# What breaks when agentdeck builds on macOS

Research for [issue #523](https://github.com/bRRRITSCOLD/agentdeck/issues/523), part of the map in [issue #521](https://github.com/bRRRITSCOLD/agentdeck/issues/521). Facts, not decisions, and not a port: the code changes on this branch are throwaway stubs.

- **Date of the runs:** 2026-12-27. **Base:** `main` at `fc60f20`; every `file:line` below is at that commit.
- **Measured** means a run linked here shows it. **Reading** means I concluded it from the source or from the shape of the failures.
- All of it ran on GitHub's hosted Apple silicon runners (a virtual M1), none of it on a real MacBook.

## In short

1. Six of the seven crates compile for macOS unchanged. `agentdeck-gui`'s app compiles too; only its **test target** doesn't: three calls to GPUI's primary-selection methods, which exist on Linux and FreeBSD only.
2. The app starts, but shows **no text at all** until `gpui-platform`'s `font-kit` feature is on. With it, the window and a terminal pane render.
3. Unit tier: 2162 of 2167 pass. Integration tier: 649 of 726 pass as it is, 708 with stubs and a prepared environment. 11 of the last 18 failures are D-Bus.
4. One **real difference in the kernel's behaviour** shows up: macOS revokes a terminal when its shell exits, so agentdeckd has nothing that tells it to hang up on what the shell left running. Four tests fail there.
5. `rust-packages` v0.3.0 builds and passes all its tests. Its gallery can't capture without `font-kit`.
6. Building needs nothing installed on the runner image. Getting a runner was the bigger problem: jobs were cancelled seven times after 15 to 32 minutes without one.

## The runs

| Run | Commit | What it measured |
|---|---|---|
| [1](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52160383165) | `9c7f269` | Each crate, clippy, doc, both tiers, the CLI, daemon and GUI, rust-packages, the images; no cache |
| [2](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623) | `7bf765a` | Both tiers "as is" (`213b467`) and "stubbed" (`90ff278`), with a cache; unit tier on macOS 27 |
| [3](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52166764576) | `b6af7b9` | Integration tier with the known causes removed (`915416d`); clippy past the compile errors |
| [4](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52168215203) | `db51ff0` | Backtraces of the two crashes, process names, the GUI with stubs |
| [5](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52169720185) | `d2bc99b` | What outlives a terminal's shell, on macOS and Linux; the event two tests don't expect |

The test steps carry `continue-on-error`, so a green job doesn't mean its tests passed: read the summary in the log. Runs 1 and 2 end red or cancelled because of jobs that never got a runner. Run 2's `probe` job was cancelled by me: its first step hung, and run 4 replaced it.

## 1. What fails to compile

Measured in run 1, [check](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52160383165/job/161304174371), `cargo check --all-targets` per crate:

| Crate | Result |
|---|---|
| agentdeck-core, agentdeck-client, agentdeck, agentdeckd, agentdeck-notify, xtask | compile, no warnings |
| agentdeck-gui, the app | compiles |
| agentdeck-gui, the tests | 3 errors, all E0599, one cause |

**The one cause:** `read_from_primary` (`crates/agentdeck-gui/src/terminal/view.rs:1895`) and `write_to_primary` (`view.rs:2065`, `view.rs:2394`) don't exist on macOS. GPUI compiles them for Linux and FreeBSD only. The app's own calls are already behind a `cfg` (`view.rs:497`, `631`, `855`); the tests' aren't. macOS has no primary selection, so middle-click paste has nothing to paste from.

`cargo doc` with `-D warnings` passes. `cargo clippy --workspace --all-targets -- -D warnings` stops at the same three errors, and is clean once those are gated ([run 3, gui](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52166764576/job/161319291525)).

## 2. What it does when it runs

Measured in run 1, [smoke](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52160383165/job/161304184145), and run 4, [probe](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52168215203/job/161316880801):

- **No runtime directory.** `agentdeck ws ls` exits 1 with `XDG_RUNTIME_DIR is not set to an absolute path`. macOS sets no `XDG_*` variable. The daemon needs it at `crates/agentdeckd/src/paths.rs:36`. With the variable set by hand, the CLI and the daemon work.
- **No text.** The GUI logs `gpui_macos was compiled without the font-kit feature, so no text will be rendered`, and that is what the screenshot shows. `crates/agentdeck-gui/Cargo.toml:27` turns on only `x11` and `wayland`. With `--features gpui-platform/font-kit` all text renders, and the lockfile doesn't change.
- **The native title bar** sits above the app's own content.
- **No notifications, no keyring.** Both look for a D-Bus session bus and log that there is none.
- **The file opener** defaults to `xdg-open {path}` (`crates/agentdeck-core/src/opener.rs:9`), which macOS doesn't have; it has `open`.

### Where the code reads `/proc`

macOS has no `/proc`. Nothing fails loudly: each read is treated as "unknown". What that means in each place is my reading of the code, except where a test below shows it.

| Place | Asks for | Result on macOS |
|---|---|---|
| `agentdeckd/src/terminal/pane.rs:1203`, `1204` | the foreground process's name and arguments | an agent typed into a shell is never noticed (measured) |
| `pane.rs:1218` | a process's working directory | a pane's folder stays where it started unless the shell reports it (measured) |
| `pane.rs:1229`, `agentdeck-gui/src/terminal/path.rs:88` | the hostname | a folder report or link naming this host isn't recognised as local |
| `pane.rs:1249`, `1267`, `1278` | the processes in a session or holding a terminal | leftovers aren't found, so aren't hung up on or killed |
| `agentdeck-client/src/daemon.rs:206` | whether the daemon's binary was replaced | always "no", so a reinstalled daemon is noticed only when the API version differs |
| `agentdeck-client/src/daemon.rs:401` | whether a process is a zombie | always "no", so a dead, unreaped daemon counts as alive |

The workspace forbids `unsafe` code, so calling macOS's process APIs directly isn't possible in these crates.

## 3. The unit tier

Measured: **2167 run, 2162 passed, 5 failed.** The same five fail as is, stubbed, and on macOS 27 ([as is](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623/job/161311960036), [stubbed](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623/job/161311960531), [macOS 27](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623/job/161311960767)).

| Test | Where | Cause | Kind |
|---|---|---|---|
| `binary_replaced::should_say_so_once_its_binary_is_removed`, `should_not_say_so_of_a_process_whose_binary_is_still_there` | `agentdeck-client/src/daemon.rs:596` | copies `/usr/bin/sleep`; macOS has `/bin/sleep` | the path is test-only; behind it the function really doesn't work. With the path corrected the first still fails and the second passes (measured, run 3) |
| `alive::should_not_see_a_zombie` | `daemon.rs:858` | the test itself reads `/proc` | real: `zombie` can't work either. Passes with a `ps` stub |
| `window_memory::should_save_the_last_bounds_on_quit`, `should_not_save_on_quit_when_nothing_moved` | `agentdeck-gui/src/window_state.rs:480`, `487` | crash (SIGSEGV) | test-only, and a bug on Linux too |

**The crash.** The backtrace (measured, run 4) ends in `TestAppContext::quit`, reading `self.app` at address `0x10`. My reading of GPUI's source: `quit` first runs its `on_quit` callbacks, and one of them, registered by `VisualTestContext::into_mut`, frees the very context `quit` was called on. The next line reads freed memory. Linux gets away with it. The tests call `cx.quit()` on the window's context instead of the app's.

## 4. The integration tier

726 tests, no retries counted as passes:

| Setup | Passed | Failed | Run |
|---|---|---|---|
| As is, nothing installed | 649 | 77 | [2](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623/job/161311958851) |
| As is, with `dbus` and `fish` from Homebrew | 651 | 75 | same job |
| `/proc` replaced by `ps` and `lsof` | 616 | 110 | [2](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52161977623/job/161312006021) |
| Same, plus script names, a `TMPDIR` without a symlink, `fish`, a `setsid` and the right path to `false` | 708 | 18 | [3](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52166764576/job/161319290435) |

The third row is worse than the first because of the stub, not macOS (reading): when the foreground process can't be read, a launched agent's rules apply anyway (`docs/spec.md` §7). The first stub told the daemon "a shell", so they stopped applying. Naming the script instead fixed it (run 3).

### The 77 failures as is, by what made them pass

| Count | What it took | Kind |
|---|---|---|
| 14 | the `/proc` stubs alone | 3 real: Suggestions don't follow a pane that moves into a repository. 11 test-only: the harness reads `/proc` itself (`agentdeck/tests/integration/support/mod.rs:326`, `376`; `agentdeckd/tests/integration/support/mod.rs:190`; `support/terminal.rs:189`; `support/agents.rs:39`, `76`) |
| 24 | the stubs, and naming a script's process after the script | mixed, see "Process names" |
| 20 | the stubs, and a `TMPDIR` without a symlink | test-only as far as I can tell, see "Symlinked temp folder" |
| 1 | `fish` installed | test-only |
| 1 | `/usr/bin/false` instead of `/bin/false` (`agentdeck/tests/integration/daemon.rs:166`) | test-only |
| 17 | nothing I tried | below |

The counts are measured; what kind each one is, is my reading. The split between the 24 and the 20 comes from the failure messages, since run 3 applied both changes at once.

### The 18 left at the end

| Count | Tests | Cause | Kind |
|---|---|---|---|
| 8 | agentdeck-notify, `support/mod.rs:41` | no `dbus-daemon` | real: macOS notifications don't use D-Bus |
| 3 | agentdeckd `keyring::secret_service`, `support/keyring.rs:51` | no `dbus-daemon`, and no `gnome-keyring-daemon` for macOS | real: the macOS keychain isn't the Secret Service |
| 4 | agentdeckd `panes`: `should_record_the_exit_though_a_child_left_running_holds_the_pty_200`, `should_be_hung_up_on_so_the_pty_closes_once_the_pane_exits_200`, `should_be_killed_when_it_ignores_sighup_200`, `should_end_a_child_in_a_session_of_its_own_holding_the_pty_204` | terminals are revoked, see below | **real** |
| 1 | agentdeckd `panes.rs:282` | the test reads `/proc/<pid>/environ` | test-only |
| 2 | agentdeckd `canvas.rs:112`, `ws.rs:234` | the event is `changed` for PR sync's `status`, sent shortly after the daemon starts; it fell into the 300 ms the tests listen for silence in 4 of 10 rounds ([run 5](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52169720185/job/161327829542)) | test-only, timing (reading) |

Installing `dbus` doesn't rescue the notification tests. They then fail with `Mac platform not created on main thread` (measured): GPUI's macOS platform must start on the main thread, and Rust's test harness runs tests on others.

### A terminal's leftovers: the real difference

When a pane's process exits, agentdeckd waits a second for the terminal to close (`pane.rs:593`). Only if something still holds it open does the daemon hang up on, and then kill, what is left (`pane.rs:604`, `614`).

[`pty_leftovers.py`](pty_leftovers.py) starts a shell that leaves a child behind, then exits. Measured in run 5 ([macOS](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52169720185/job/161321737859), [Linux](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52169720185/job/161321737811)), the same for a background job, a child in its own session, and one that ignores SIGHUP:

| | Linux | macOS |
|---|---|---|
| The daemon's side reads the end | not while the child lives | the moment the shell exits |
| The child | alive | alive |
| The child's open files | the terminal | `(revoked)` |

So on macOS the daemon sees a closed terminal and never looks for leftovers. That this is why the four tests fail is my reading; it fits all four, and the stubs didn't help them. They keep running: a background job, a dev server, an MCP server. After the exit, `lsof` no longer names the terminal they held, so they can't be found that way either. The child's session id could still be read.

### Process names

Measured in run 4 with `ps`:

| Started as | `ucomm` (the kernel's name) | `comm` | Arguments |
|---|---|---|---|
| `claude`, a symlink to `versions/2.1.3` | `2.1.3` | `claude` | `claude …` |
| `codex`, a plain binary | `codex` | `codex` | `codex …` |
| a `#!/bin/sh` script | `bash` | `/bin/sh` | `/bin/sh <path>/script …` |
| a `#!/usr/bin/env node` script | `node` | `node` | `node <path>/nodescript …` |

Linux names a script's process after the script. The tests' stand-ins for `claude` and `codex` are `#!/bin/sh` scripts, so on macOS they look like a shell. That part is test-only. Whether the real programs are recognised depends on how each is installed and which name is asked for. I used stand-in programs, not the real `claude` or `codex`.

### Symlinked temp folder

`TMPDIR` is under `/var/folders`, and `/var` is a symlink to `/private/var`. A process reports its folder with `/private`, the tests compare it with the path they passed in (`agentdeck/tests/integration/agent.rs:492`, `516`; `agentdeckd/tests/integration/folders.rs:118` to `580`; `panes_client.rs:95`; `suggestions.rs:451`). With `TMPDIR` resolved first, all of them pass (measured). My reading: a user who opens a pane through any symlinked folder sees the same thing on Linux.

## 5. rust-packages v0.3.0

Measured in run 1, [rust-packages](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52160383165/job/161304126692):

- `core-gpui`, `core-gpui-tokens`, the gallery and xtask all build, with no errors.
- Unit tier: 376 of 376 pass. Doctests: 45 of 45. Clippy with `-D warnings`: clean.
- The gallery's `manifest` works. Its `capture` fails as shipped: `Inter has no face at weight 500; it would render as 400`. With `--features gpui-platform/font-kit` it writes 593 files. I looked at one sheet of button captures, and they look right.
- `cargo xtask drift` wasn't run.

## 6. The runner

### Images

From [actions/runner-images](https://github.com/actions/runner-images) and [GitHub's runner reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners):

| Label | macOS | Xcode used | State |
|---|---|---|---|
| `macos-26`, also `macos-latest` | 26.7.3 | 26.6 | current; what I used |
| `xcode-27` | 27.0.1 | 27.1 | [generally available](https://github.com/actions/runner-images/issues/15397) since 2026-10-15; unit tier has the same 5 failures |
| `macos-15` | 15.8.3 | 16.4 | deprecation starts 2027-08-02, gone 2027-11-29 ([announcement](https://github.com/actions/runner-images/issues/15456)) |
| `macos-14` | | | [retired](https://github.com/actions/runner-images/issues/13518) 2026-11-02 |

Each is a 3-core M1 with 7 GB of memory, free for public repositories, with at most [5 macOS jobs at a time](https://docs.github.com/en/actions/reference/limits) on the Free, Pro and Team plans.

### What it needs

- **To build: nothing.** The image's Xcode compiles GPUI's Metal shaders on all three images (measured). The image installs Apple's separate Metal toolchain component itself. My reading: a MacBook with Xcode 26 or later needs `xcodebuild -downloadComponent MetalToolchain` once.
- **To test:** nextest, and `fish`. `setsid` doesn't exist on macOS; I used a four-line Perl script. `dbus` can be installed but doesn't help.
- **Also missing** next to the Linux image: `xdg-open`, `timeout`, GNU `sed` and `stat`. `bash` is 3.2.

### Times

Seconds, from the job steps. Linux is `main`'s own CI, [run 52158814331](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52158814331), with a cache.

| | macOS, no cache | macOS, cached | Linux, cached |
|---|---|---|---|
| Unit job | 464, stopped at the compile errors | 204, tests run twice; about 145 with one pass | 124 |
| Building the tests | 353 | 65 | |
| Running the unit tests | | 35 | |
| Integration job | 434, stopped at the compile errors | 282 (run 3, 18 failing) | 163 |
| Running the integration tests | | 172 (run 3); 598 as is, mostly timeouts | |
| Clippy | 57 after `cargo check`, stopped at the compile errors | 109, with the unit job's cache | 18; whole job 67 |
| `cargo build --workspace` | 218 | | |
| rust-packages, whole job | 758 | | |

On macOS 27 without a cache, the unit job took 351 s and passed the build.

Caches are 636 to 684 MiB per agentdeck job, and 885 MiB for rust-packages. The repository held 11.6 GB with mine included (I deleted mine afterwards); GitHub's default limit is [10 GB per repository](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#usage-limits-and-eviction-policy), after which it evicts the oldest.

### Getting a runner

Measured: GitHub cancelled a job before it started seven times (six jobs, one of them twice), after 15 to 32 minutes in the queue, with `The job was not acquired by Runner of type hosted even after multiple attempts` and a note about capacity for macOS arm64. Others started within seconds. This was one Sunday evening (UTC), with two other macOS research branches queued on the same account, so it says little about a normal day.

## What I stubbed

None of it is meant to be kept.

- `213b467`: `cfg` gates around the three primary-selection calls in the GUI's tests.
- `90ff278`: `/proc` reads answered by `ps`, `lsof`, `hostname` and `getsid`, in `pane.rs`, the client's `zombie` and the GUI's `path.rs`, plus the same in the test harnesses. The client's `binary_replaced` is not stubbed.
- `915416d`: run 3's stubs: a script's process named after the script; `sleep` and `false` found where macOS keeps them; the zombie test without `/proc`.
- `.config/nextest.toml` writes JUnit files, and `.github/workflows/research-macos.yml` is the workflow.

## Not found out

- How the real `claude` and `codex` show up as processes on macOS.
- Anything about a real MacBook: more cores, a real GPU, Retina, trackpad, sleep.
- Whether `font-kit` text matches the Linux rendering closely enough for the design comparison.
- Whether the queue times are typical.

## Questions this raises

1. Should macOS checks be required on every pull request when a job can wait half an hour and then be cancelled?
2. When a pane's shell exits on macOS, should the daemon always look for leftovers, and how does it find those in a session of their own once the terminal is revoked?
3. Which safe crate answers the `/proc` questions, given that the workspace forbids `unsafe`?
4. Which process name should agent detection use on macOS?
5. Where does the runtime directory go without `XDG_RUNTIME_DIR`?
6. How does a client notice that the daemon's binary was replaced?
7. Where is `font-kit` turned on: in agentdeck and the gallery each, or once in `core-gpui`?
8. How are macOS notifications tested, when GPUI needs the main thread?
9. What replaces middle-click paste, if anything?
10. Do the caches need a larger limit or fewer jobs that save one?
11. The two crashing tests use freed memory on Linux too. Should they be fixed now, apart from the port?
