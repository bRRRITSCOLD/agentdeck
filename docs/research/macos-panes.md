# Agents and leftovers in a pane on macOS

Research for [issue 533](https://github.com/bRRRITSCOLD/agentdeck/issues/533), part of [the macOS map](https://github.com/bRRRITSCOLD/agentdeck/issues/521). It fills two gaps left by [the process research](https://github.com/bRRRITSCOLD/agentdeck/blob/research/macos-processes/docs/research/macos-processes.md): what the real Claude Code and Codex look like as processes, and what can still be seen of a leftover program after its shell exited. Facts, not decisions. Written 2026-12-27.

Measured on GitHub's `xcode-27` image, macOS 27.0.1 (26A434), in [this run](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52201604717). The probe and its workflow are at [`21b38dc`](https://github.com/bRRRITSCOLD/agentdeck/tree/21b38dc/research-probe). The Linux column comes from the same scenes on Linux 7.0.

## What the agents look like

Each was typed into an interactive zsh in `/tmp/probe-folder` and watched for 12 seconds. "Launch path" is the path in `KERN_PROCARGS2`, before the arguments.

| Installed by | Kernel's name | Launch path | Arguments |
|---|---|---|---|
| Claude Code 2.1.358, its own installer | `2.1.358` | `~/.local/bin/claude` | `claude --resume <id>` |
| Claude Code, npm | `claude.exe` | `<prefix>/bin/claude` | `claude --resume <id>` |
| Claude Code 2.1.345, Homebrew | `claude` | `/opt/homebrew/bin/claude` | `claude --resume <id>` |
| Codex 0.178.0, Homebrew | `codex` | `/opt/homebrew/bin/codex` | `codex resume <id>` |
| Codex, npm, for the first 0.2 s | `node` | `/opt/homebrew/bin/node` | `node <prefix>/bin/codex resume <id>` |
| Codex, npm, after that | `codex` | `<prefix>/lib/node_modules/@openai/codex/…/bin/codex` | `<that path> resume <id>` |
| a `#!/bin/sh` script named `claude` | `bash` | `/bin/bash` | `/bin/sh <path>/claude --resume x` |

- **The last part of the launch path is `claude` or `codex` in every install.** The kernel's name isn't, for two of the three ways to install Claude Code.
- **Neither program overwrote its arguments**, so `--resume <id>` and `resume <id>` stay readable. The programs weren't signed in, so this covers their first screen only.
- The folder reads as `/private/tmp/probe-folder` each time.

## What can be seen after the shell exited

The terminal closed at once in every case, and every child was still alive.

| The child | Its descriptors after the exit | Its session | On Linux the terminal |
|---|---|---|---|
| in the background, using the terminal | 0, 1 and 2 answer `ENOENT` | the shell's | stays open |
| `nohup`, everything redirected | all still readable | the shell's | closes |
| `nohup program &`, as typed | **0 answers `ENOENT`**, the rest point at `nohup.out` | the shell's | closes |
| in a session of its own, using the terminal | 0, 1 and 2 answer `ENOENT` | its own | stays open |
| in a session of its own, everything redirected | all still readable | its own | closes |
| disowned in zsh (`&!`), ended by `exit` or SIGHUP | 0, 1 and 2 answer `ENOENT` | the shell's | not tried |

- **A descriptor that answers `ENOENT` marks a program that had the closed terminal open.** Before the scenes ran, none of the machine's 520 processes had one.
- **macOS's `nohup` leaves the input on the terminal**, where GNU's points it elsewhere. So a plain `nohup server &` lets go of the terminal on Linux and doesn't on a Mac.
- On Linux, a program whose output goes to a file but whose input is still the terminal keeps it open.

## Not found out

- Whether a signed-in Claude Code or Codex changes its arguments later on.
- The same with System Integrity Protection on, which a MacBook normally has.
