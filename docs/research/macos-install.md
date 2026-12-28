# Replacing a running app, and building without Xcode

Research for [issue 534](https://github.com/bRRRITSCOLD/agentdeck/issues/534), part of [the macOS map](https://github.com/bRRRITSCOLD/agentdeck/issues/521). It fills gaps left by [the app bundle research](https://github.com/bRRRITSCOLD/agentdeck/blob/research/macos-app-bundle/docs/research/macos-app-bundle.md) and [the GPUI research](https://github.com/bRRRITSCOLD/agentdeck/blob/research/macos-gpui/docs/research/macos-gpui.md). Facts, not decisions. Written 2026-12-27.

Measured on GitHub's `xcode-27` image, macOS 27.0.1 (26A434), a virtual machine with System Integrity Protection off. The probes and their workflow are at [`1c19251`](https://github.com/bRRRITSCOLD/agentdeck/tree/1c19251/research/macos-install) and in the commits before it.

## What a running program can still do after its bundle was replaced

A test program stood in for the daemon. It saved an item in a keychain with a partition list, kept running while its bundle was replaced by another build, and then tried again. Dialogs were off, so "refused" is where a person would see one. Ad-hoc and self-signed gave the same results ([run](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52203914505)).

| What happened to the old bundle | Its signature, checked while it runs | Reads the item it saved | Saves a new item and reads it back |
|---|---|---|---|
| nothing | valid | yes | yes |
| **moved aside and kept**, new one in its place | valid | **yes** | **yes** |
| moved aside, then deleted | can't be checked (`-67071`) | yes, it had read it before | saves, then refused |
| deleted, new one copied to its place | "the code on disk does not match what is running" (`-67034`) | **refused** (`-25293`) | saves, then refused |
| new one copied over it with `ditto` | the same | **refused** | saves, then refused |

- Moved aside under a name **without `.app`**, both the bundle's main program and a helper stayed valid, and Launch Services listed only the new app ([run](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52204699826)).
- After the move, `proc_pidpath` gives the new place, and `_NSGetExecutablePath` the path the program was started by.
- Folder permissions couldn't be measured there. Chrome guards against the same problem: it keeps a clone of itself so that its signature stays valid after an update was put in place ([source](https://chromium.googlesource.com/chromium/src/+/HEAD/chrome/browser/mac/code_sign_clone_manager.h)).

## Building with the command line tools alone

With every Xcode moved away and `xcode-select` on the command line tools ([run](https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52203680582)):

- `cargo build --workspace` with `gpui-platform/font-kit` and `gpui-platform/runtime_shaders` **builds**, in 4 min 17 s without a cache. The window opens and draws, text included.
- Without `runtime_shaders` it stops: `metal shader compilation failed: xcrun: error: unable to find utility "metal"`.
- `codesign`, `iconutil`, `sips`, `ditto` and `plutil` are part of macOS and need neither.

- How long compiling the shaders delays a window isn't measured yet. The number that counts is the MacBook's.

## Replacing an app in `/Applications`

- An admin user can write to `/Applications` without `sudo`: it is `drwxrwxr-x root admin`. `~/Applications` and `~/.local/bin` don't exist on a fresh account.
- **App Management**, new in macOS 13, stops one app from changing another. A tool in Terminal gets a refusal and a notification, not a question; allowing Terminal under Privacy & Security → App Management lifts it ([Jeff Johnson, 2022](https://lapcatsoftware.com/articles/AppManagement.html)).
- It is described for notarized apps, and a program signed by the same team is exempt ([Jeff Johnson, 2023](https://lapcatsoftware.com/articles/2023/8/2.html)). I found no source on whether it covers a bundle that is ad-hoc signed or signed with an Apple Development certificate, or on moving a whole bundle. That needs the MacBook.
