# What GPUI already does on macOS

Research for [What GPUI already does on macOS](https://github.com/bRRRITSCOLD/agentdeck/issues/525), part of
the [macOS map](https://github.com/bRRRITSCOLD/agentdeck/issues/521). It records facts, not decisions.

**How it was checked.** By reading source on Linux, on 2026-12-27, plus one `cargo tree` for Apple silicon, which resolves
features without building. Nothing was built or run on a Mac. Section
[Only a real Mac can show](#only-a-real-mac-can-show) lists what that leaves open. A sentence marked
*Inference* follows from the source but is stated nowhere.

**How sources are cited.** `file:line` in the pinned version:

| Short name | Crate and version | Path in the crate |
| --- | --- | --- |
| `macos/…` | `gpui-pre-macos` 0.3.16 | `src/…` |
| `gpui/…` | `gpui-pre` 0.3.16 | `src/…` |
| `apple/…` | `gpui-pre-apple` 0.3.16 | crate root |
| `platform/…` | `gpui-pre-platform` 0.3.16 | crate root |
| `gpui-base/…` | `gpui-base` 0.13.0 | `src/…` |
| `core-gpui/…` | `brrritscold-core-gpui` v0.3.0 (rust-packages `56bc319`) | `crates/core-gpui/src/…` |
| `gui/…`, `notify/…` | agentdeck at `fc60f20` | `crates/agentdeck-gui/src/…`, `crates/agentdeck-notify/src/…` |

The `gpui-pre` crates are a snapshot of Zed at
[`344bcda`](https://github.com/zed-industries/zed/tree/344bcda06a42124147911e689684d48a8853ef6b) (2026-12-06), named in
each crate's `Cargo.toml`. `macos/…` lines are the same lines in
[`crates/gpui_macos/src`](https://github.com/zed-industries/zed/tree/344bcda06a42124147911e689684d48a8853ef6b/crates/gpui_macos/src),
and `gpui/…` lines the same in
[`crates/gpui/src`](https://github.com/zed-industries/zed/tree/344bcda06a42124147911e689684d48a8853ef6b/crates/gpui/src)
(`gpui/window.rs` is one line further down in the crate).

## In short

1. **As configured today, no text would be drawn on macOS.** `gpui-platform` needs its `font-kit` feature there,
   and nothing in agentdeck's dependency tree turns it on.
2. **Building needs full Xcode** and, from Xcode 26, its Metal Toolchain component. The `runtime_shaders` feature
   removes that need. The oldest macOS the pinned GPUI supports is 12.
3. **The window can be done with GPUI alone**: a transparent title bar with the red, yellow and green buttons
   placed over agentdeck's own bar, dragging, and the user's double-click setting.
4. **Quitting can't be held back everywhere.** GPUI has no "may I quit?" hook, so ⌘Q and the red button can ask
   first, but Quit in the Dock, logging out, restarting and shutting down can't.
5. **The menu bar is ours to fill**, and the pinned version has bugs in it. The Services menu is one: open
   upstream as a possible crash.
6. **The terminal eats Option characters and dead keys.** Option-B sends `ESC ∫`. Chinese, Japanese and Korean
   input methods do get the keys first and should work.
7. **GPUI's notifications cover agentdeck's contract** except withdrawing everything on quit, and only inside an
   app bundle.
8. **The next GPUI (0.3.0) is a different set of crates.** Many macOS fixes merged after it and are in no release.

## What agentdeck needs, what GPUI gives, what is left

| agentdeck needs | GPUI gives (pinned version) | Left to the app |
| --- | --- | --- |
| **Window** | | |
| Its own title bar under the window buttons | `TitlebarOptions::appears_transparent`: content fills the window, native title hidden | Ask for it on macOS, and draw the bar there: today it's drawn only for client decorations |
| Buttons centred in the 32px bar | `traffic_light_position`, changeable at runtime | Choose the position; leave room on the left; hide our own buttons |
| Full screen | `toggle_fullscreen`, `is_fullscreen`; buttons go back to the system's place | Drop the left room in full screen; a menu item and ⌃⌘F |
| Dragging the bar | `start_window_move`; `app_owns_titlebar_drag` | Set the option. The press-then-move code we have fits |
| Double-click on the bar | `titlebar_double_click` follows the user's setting | Call it instead of `ToggleMaximize` |
| Resize edges, shadow, corners | AppKit's | Nothing |
| Saved size and place | `window_bounds`, `display_id`, `PlatformDisplay::uuid` | Save the display: coordinates are relative to it |
| **Menu bar and Dock** | | |
| Menus | `App::set_menus` with actions, submenus, check marks | All content, including About, Hide, Minimise, Zoom, Quit |
| Edit items | `OsAction` maps Cut, Copy, Paste and Select All to the system's commands | Say which action each one is |
| Services | A `SystemMenuType::Services` item, wired up wrongly | Leave it out until fixed upstream |
| Dock menu, click on the Dock icon | `set_dock_menu`, `Application::on_reopen` | Content, and opening a window again |
| Stay open without a window | The default on macOS (`QuitMode::Default`) | agentdeck quits itself today |
| Ask before quitting | `on_window_should_close` for the red button; our own Quit action | Nothing covers Dock ▸ Quit, logout, restart, shutdown |
| **Keyboard** | | |
| ⌘ shortcuts | `secondary-` is ⌘; the focused view sees each chord before the menus | Pick Mac chords: several of ours clash or are unusual |
| ⌘ keys in text inputs | `gpui-base` binds ⌘C/V/X/A/Z, ⌘ and ⌥ arrows, and ⌃A/E/K | Nothing |
| Option as Meta, or for characters | `Keystroke` carries both `key` ("b") and `key_char` ("∫") | Choose. Today's code sends neither |
| Dead keys in the terminal | Composes only what `on_key_down` leaves unhandled | Let plain characters through to the input handler |
| Input methods in the terminal | Keys go to the input method first while one is active | Nothing found; check on a Mac |
| Key repeat in the terminal | `InputHandler::apple_press_and_hold_enabled` | Needed once characters go through the input handler |
| **Notifications** | | |
| Show, replace by tag, withdraw, click | `show_`, `dismiss_system_notification`, `on_system_notification_response` | A second `Notifier` over these |
| Withdraw all on quit | Nothing | Track the open tags and dismiss each within 200 ms |
| Permission | Asked at the first notification; the answer is only logged | Accept, or tell the user in another way |
| **Other** | | |
| Follow light and dark | Window observer; core-gpui already uses it | `set_window_appearance` when our theme differs from the system's |
| Open links and files | `open_url`, `open_with_system`, `reveal_path` | Replace the `xdg-open` default |
| Sleep and wake | `on_system_sleep`, `on_system_wake` | What to do then |
| Trackpad scroll and pinch | Pixel deltas, momentum, `PinchEvent` | Canvas works as it is; the terminal drops small scrolls |
| Clipboard | Text, images, file paths | Nothing |
| Middle-click paste | Not on macOS, by `cfg` | Nothing: already behind `cfg` |
| Accessibility | AccessKit adapter for every window | Labels, and something for the terminal grid |
| App icon, name | Read from the app bundle | The bundle |
| **Build** | | |
| Text | `font-kit` feature | Turn it on |
| Shaders | Built by Xcode's `metal`, or at start with `runtime_shaders` | Choose |

## Window frame

**Today on macOS.** `gui/window_state.rs:40-56` asks for a plain title bar titled "agentdeck", so AppKit draws its own.
`window_decorations()` always answers `Server` on macOS (`gpui/platform.rs:1484-1486`), so the shell draws neither its
title bar nor its resize edges (`gui/shell.rs:1091-1094`, `1158-1166`). *Inference:* an unchanged build has a normal Mac
window with an empty native bar above agentdeck's content.

**An app-drawn bar under the buttons**

- `TitlebarOptions` has `title`, `appears_transparent` and `traffic_light_position` (`gpui/platform.rs:3003-3013`).
  `appears_transparent` lets content run under the bar (`macos/window.rs:1064-1066`) and hides the native title
  (`1266-1270`).
- The buttons exist whenever `titlebar` is `Some` (`macos/window.rs:1053-1062`). Yellow follows `is_minimizable`, green
  `is_resizable`.
- `traffic_light_position` is the red button's distance from the window's left and top. Yellow and green keep AppKit's
  spacing. The system's bar becomes the button's height plus twice `y` (`macos/window.rs:747-776`), so
  `y = (bar height - button height) / 2` centres them. `None` leaves them where AppKit puts them.
- GPUI puts them back after a resize, a title change, an appearance change and more (`macos/window.rs:3387-3390`, `1941`,
  `3979-3981`). `Window::set_traffic_light_position` moves them later (`gpui/window.rs:3675-3679`), and
  `set_native_titlebar_visibility` hides them (`3681-3685`).
- GPUI doesn't say how wide the buttons are. Zed uses `(9, 9)` in a bar of at least 34px and keeps 71px free on the
  left, or 78px when built with the macOS 26 SDK
  ([`zed.rs:390-394`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/zed/src/zed.rs#L390-L394),
  [`constants.rs`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/ui/src/utils/constants.rs)).
- `window_controls()` reports every control as supported (`gpui/platform.rs:1491-1493`), so `gui/title_bar.rs:60-85` would
  draw its own buttons too if shown as it is.

**Full screen**

- `toggle_fullscreen` and `is_fullscreen` are the system's full screen (`macos/window.rs:2096-2107`, `2138-2147`). GPUI
  sets no collection behaviour on normal windows, so the green button does what AppKit decides.
- In full screen the buttons go back to AppKit's place (`macos/window.rs:728-731`, `3392-3400`). From macOS 15.3 the
  system's bar is made opaque until the window leaves full screen (`798-824`).
- The app has to stop keeping room for the buttons. Zed does, on `is_fullscreen()`
  ([`platform_title_bar.rs:298-301`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/platform_title_bar/src/platform_title_bar.rs#L298-L301)).
- There's also a borderless "simple" full screen (`macos/window.rs:2109-2132`), but the green button can't be pointed at it
  ([gpui 273](https://github.com/zed-industries/gpui/issues/273)).

**Dragging and double-click**

- `start_window_move` hands the current event to AppKit's `performWindowDragWithEvent:` (`macos/window.rs:2460-2472`).
  agentdeck calls it on the first motion after a press (`gui/title_bar.rs:98-121`), as Zed does.
- `app_owns_titlebar_drag: true` stops AppKit from dragging the window itself and from delaying clicks in the bar, a delay
  first seen on macOS 27 (`gpui/platform.rs:2802-2813`, `macos/window.rs:3992-4009`). The default is `false`. Zed sets it.
- On macOS 27.2 some users can't drag Zed's main window by its bar, while windows AppKit drags still move
  ([gpui 175](https://github.com/zed-industries/gpui/issues/175), open). That is this same path.
- `titlebar_double_click` does what the user chose in System Settings: nothing, minimise, zoom or fill
  (`macos/window.rs:2393-2458`). agentdeck always zooms (`gui/title_bar.rs:101-103`, `gui/shell.rs:1102`).

**No effect on macOS:** `show_window_menu` (our right-click), `start_window_resize`, `request_decorations`,
`set_client_inset` (`gpui/platform.rs:1470-1494`), and `app_id` (`macos/window.rs:1956`).

**Saved bounds**

- `window_bounds()` answers only `Windowed` or `Fullscreen` (`macos/window.rs:999-1007`), so `SavedWindow::maximized`
  (`gui/window_state.rs:105-109`) is always false on macOS. A zoomed window comes back at its zoomed size.
- Opening `Maximized` does zoom the window (`gpui/window.rs:1973-1977`).
- `MIN_SIZE` is 1030×600 and the default 1440×900, shrunk to fit the display (`gui/window_state.rs:15-37`, `89-95`).

## Menu bar and Dock

**Setting menus**

- `App::set_menus` replaces the whole bar (`gpui/app.rs:3164`, `macos/platform.rs:1180-1191`). agentdeck never calls it, so
  it has no menus today, not even Quit.
- An item is a separator, a submenu, an action (with a check mark or disabled) or the Services menu
  (`gpui/platform/app_menu.rs:70-104`).
- A menu named exactly `Window` becomes the system's window menu (`macos/platform.rs:299-302`). There is no such hook for
  Help: `setHelpMenu` isn't in the crate.
- **No ready-made standard items.** The app writes its own actions over `hide`, `hide_other_apps` and
  `unhide_other_apps` (`gpui/app.rs:1835-1847`), `minimize_window`, `zoom_window`, `toggle_fullscreen` and `quit`. The
  crate never opens the standard About panel. Zed's menus are built this way
  ([`app_menus.rs`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/zed/src/zed/app_menus.rs)).
- **Edit items.** `OsAction` gives Cut, Copy, Paste and Select All the system's selectors, so they also work in open and
  save panels. Undo and Redo stay GPUI's own (`macos/platform.rs:372-382`, `101-125`).
- Choosing an item dispatches its GPUI action to the focused view. An item is greyed out when nothing in the focus path
  handles its action (`macos/platform.rs:1582-1607`, `gpui/app.rs:3149-3161`).
- **The shortcut shown** is read from the keymap when `set_menus` runs. It takes the first single-chord binding that holds
  in a `Workspace > Pane > Editor` context, or else the first one (`macos/platform.rs:345-430`). So menus are set after the
  keys are bound, and again when they change.

**Bugs in the pinned version**

| Bug | Where | Upstream |
| --- | --- | --- |
| Services gets the menu item where AppKit wants the menu; reported as a possible crash | `macos/platform.rs:458-469` | [gpui 1063](https://github.com/zed-industries/gpui/issues/1063), open |
| `disabled(true)` is ignored when the action has a handler | `macos/platform.rs:1582-1607` | [gpui 497](https://github.com/zed-industries/gpui/pull/497), merged 2026-12-14 |
| Main thread deadlocks when AppKit validates an item GPUI has no action for | `macos/platform.rs:1586-1603` | [gpui 587](https://github.com/zed-industries/gpui/pull/587), merged 2026-12-15 |
| ⌘Enter shows, and fires, as ⌘E | `macos/events.rs:46` (no `enter` or `tab`) | [gpui 536](https://github.com/zed-industries/gpui/pull/536), merged 2026-12-14 |
| Setting menus again keeps every old action | `macos/platform.rs:1183-1186` | [gpui 761](https://github.com/zed-industries/gpui/pull/761), merged 2026-12-18 |
| The shortcut shown can differ from the focused view's | `macos/platform.rs:345-370` | [gpui 792](https://github.com/zed-industries/gpui/pull/792), merged 2026-12-18 |
| Menus may not open with a Japanese input method on | not located | [gpui 109](https://github.com/zed-industries/gpui/issues/109), open |

**Dock**

- `App::set_dock_menu` adds items to the Dock icon's menu (`gpui/app.rs:3175`, `macos/platform.rs:1621-1633`).
- Clicking the Dock icon with no visible window calls `Application::on_reopen` (`macos/platform.rs:1421-1437`). It is set
  on `Application` before `run` (`gpui/app.rs:374`); agentdeck doesn't set it.
- `request_attention` bounces the icon (`macos/window.rs:1905-1919`). There is no badge: `dockTile` isn't in the crate.

**Last window closed.** GPUI keeps a Mac app running by default (`gpui/app.rs:531-539`). agentdeck quits on every system:
`cx.on_window_closed(|cx, _| cx.quit())` (`gui/main.rs:106`).

**Quit, and asking first**

- `App::quit` ends in `[NSApp terminate:]` (`macos/platform.rs:581-599`). AppKit then asks the delegate's
  `applicationShouldTerminate(_:)`, which
  [can cancel or delay](https://developer.apple.com/documentation/appkit/nsapplicationdelegate/applicationshouldterminate(_:)).
- **GPUI doesn't implement it.** Its delegate has only `applicationWillTerminate:` (the whole method list is
  `macos/platform.rs:81-160`), which can't refuse. GPUI's current main
  ([`dae5f99`](https://github.com/zed-industries/gpui/tree/dae5f99965b8da7f845223060411f6ad9058de72/crates/gpui_platform_macos/src))
  doesn't either, and no issue asking for it was found.
- So quits that start outside the app (Dock ▸ Quit, logout, restart, shutdown) can't be asked about.
- What can ask: agentdeck's own Quit action (`gui/quit.rs:58-65`), which a menu item would dispatch, and the red button,
  through `windowShouldClose:` and `on_window_should_close` (`macos/window.rs:3608-3619`, `gui/shell.rs:192-197`).
- `on_app_quit` observers run on every quit, for at most 200 ms (`gpui/app.rs:85`, `1371-1421`, `3105-3107`). If GPUI is
  busy at that moment they are skipped (`1312-1321`).
- Adding the hook ourselves takes unsafe Objective-C, which agentdeck's workspace forbids (`unsafe_code = "forbid"`).

**Starting.** GPUI makes the process a normal app with a Dock icon even outside a bundle (`macos/platform.rs:1360-1365`).
Links can open the app through `on_open_urls` (`1534-1559`).

## Keyboard

**How keys arrive**

| Press (US layout) | `key` | `key_char` | Modifier set |
| --- | --- | --- | --- |
| ⌘S | `s` | none | `platform` |
| ⌃C | `c` | none | `control` |
| ⌥B | `b` | `∫` | `alt` |
| ⌥E (dead key) | `e` | `´` | `alt` |
| ⇧2 | `@` | `@` | none: shift is dropped for non-letters |
| ⌘⇧S | `s` | none | `platform`, `shift` |

- From `parse_keystroke` (`macos/events.rs:348-502`). `key_char` is left out with ⌃, ⌘ or Fn held (`464-474`). Shift is
  folded into the key except for `a`-`z` (`476-487`).
- A dead key's `key_char` is what it types with a space (`macos/events.rs:562-575`), so it looks like a normal character.
- `secondary-` is ⌘ on macOS and Ctrl elsewhere (`gpui/platform/keystroke.rs:158-168`). `cmd-` is always ⌘, `alt-` is ⌥.
- Left and right Option can't be told apart ([gpui 1016](https://github.com/zed-industries/gpui/issues/1016), open).
- A binding matches `key` plus modifiers, or `key_char` (`gpui/platform/keystroke.rs:82-113`).

**Who sees a key first** (`macos/window.rs:2980-3121`)

1. While something is being composed, the input method.
2. With a composing input method on (Japanese, Pinyin and so on), printable keys go to it first if the focused input accepts
   text (`3040-3061`). agentdeck's terminal does: it uses `ElementInputHandler` (`gui/terminal/view.rs:905`), which answers
   with `accepts_text_input`, true by default (`gpui/input.rs:127-129`, `297-300`).
3. Keys without a `key_char` and without ⌃, ⌘ or Fn (arrows, Escape) also go to the input method first (`3057-3060`).
4. Everything else goes to GPUI: bindings, then `on_key_down` (`3088-3091`).
5. Only what GPUI leaves unhandled goes to the input method, which composes dead keys and inserts text (`3114-3120`).

**⌘ chords**

- macOS offers a chord to the views before the menu bar
  ([Apple, The Path of Key Events](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/EventOverview/EventArchitecture/EventArchitecture.html)),
  and GPUI treats that offer as a key press (`macos/window.rs:2891-2905`). A GPUI binding therefore wins over a menu
  shortcut.
- **An unbound ⌘ chord does reach the focused view's `on_key_down`**, once (`3008-3016`). If the view doesn't take it, it
  goes on to the menus and the system (`3108-3112`).
- The terminal ignores ⌘ and Fn (`gui/terminal/input.rs:11-13`), so ⌘H, ⌘Q or ⌘C would reach a menu bar if there were one.

**Today's bindings on a Mac** (`gui/keymap.rs`)

| Binding | On macOS | Concern |
| --- | --- | --- |
| `secondary-shift-q` Quit (113) | ⌘⇧Q | [The system's Log Out](https://support.apple.com/en-us/102650); ⌘Q does nothing |
| `secondary-shift-c`, `-v` (187-192) | ⌘⇧C, ⌘⇧V | ⌘C and ⌘V do nothing in the terminal |
| `secondary-shift-t`, `-w`, `-e`, `-o`, `-p`, `-m`, arrows (126-168) | ⌘⇧… | Work, but the shift is there only because a Linux terminal needs plain Ctrl |
| `ctrl-tab`, `ctrl-pageup` and so on (114-125) | ⌃ | None found |
| `alt-1` to `alt-9` (198-201) | ⌥1 to ⌥9 | Take the characters Option types with digits. On a German layout ⌥5 to ⌥9 include `[ ] \| { }` |

Apple's list also claims ⌘Tab, ⌘Space, ⌘\`, ⌃↑, ⌃↓, ⌘⇧3 to ⌘⇧5, ⌃⌘Q, ⌃⌘F, ⌘H, ⌥⌘H, ⌘M, ⌘W and ⌘,
([Mac keyboard shortcuts](https://support.apple.com/en-us/102650)).

With a composing input method on, ⌥1 to ⌥9 would type instead of switching tabs. Fixed upstream in
[gpui 511](https://github.com/zed-industries/gpui/pull/511), merged 2026-12-15.

**The terminal's gap.** `on_key_down` sends anything with a `key_char` and stops it there (`gui/terminal/view.rs:349-361`,
`gui/terminal/input.rs:71`). On macOS that means:

- ⌥B sends `ESC ∫`: neither Meta-B nor `∫`.
- ⌥E and dead keys on other layouts (`^` in German, `~` in Brazilian) are sent at once and never compose, though the view's
  input handler is ready for it (`gui/terminal/view.rs:732-818`). On Linux the backend composes before the key event
  (`gpui-pre-linux` 0.3.16, `src/linux/wayland/client.rs:2176-2188`).
- Composing input methods aren't affected: step 2 above comes first.

**What Zed's terminal does**: it sends `ESC` plus `key` for Option only when its `option_as_meta` setting is on
([`keys.rs:213-229`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/terminal/src/mappings/keys.rs#L213-L229)),
and leaves plain characters to its input handler. It turns the accent popup off so that held keys repeat
([`terminal_element.rs:1882-1884`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/terminal_view/src/terminal_element.rs#L1882-L1884)).
That last hook, `apple_press_and_hold_enabled`, is on `InputHandler` (`gpui/platform.rs:2650-2661`) but not on
`EntityInputHandler`, which agentdeck uses. agentdeck would need its own `InputHandler`.

**Text inputs** need nothing: `gpui-base/input/base/state.rs:171-360` has a macOS set of bindings.

## Notifications

GPUI uses `UNUserNotificationCenter` (`macos/system_notifications.rs`), through three calls on `App`
(`gpui/app.rs:2229-2258`). agentdeck uses D-Bus, and without a session bus logs once and shows nothing
(`notify/lib.rs:92-95`, `176-182`).

| `Notifier`'s contract (`notify/lib.rs:58-79`) | GPUI on macOS |
| --- | --- |
| One per tag, replaced in place | Yes: the tag is the request's identifier (`macos/system_notifications.rs:216-223`), and [the same identifier replaces](https://developer.apple.com/documentation/usernotifications/unnotificationrequest/identifier) |
| Withdraw one | Yes, shown or pending (`277-283`) |
| A click reports its tag, on the foreground | Yes, and can bring back an app that had quit (`111-122`, `144-158`) |
| At most once, never after closing | *Inference:* one response per click. Not promised |
| A clicked one is withdrawn | Not done by GPUI; dismissing it is harmless |
| All withdrawn on quit | **No.** Nothing lists or clears them |
| Never fails the caller | Failures are logged (`186-196`, `224-233`) |

- **Quit.** The app must keep its open tags and dismiss each in `on_app_quit`, inside the 200 ms. Apple's removal
  [runs in the background](https://developer.apple.com/documentation/usernotifications/unusernotificationcenter/removedeliverednotifications(withidentifiers:))
  after the call returns. After a crash, old ones stay and GPUI can't list them.
- **Permission** is asked for by the first notification, not at start (`181-206`). A refusal is only logged, and GPUI has no
  way to read the setting. The system [asks once](https://developer.apple.com/documentation/usernotifications/unusernotificationcenter/requestauthorization(options:completionhandler:)).
- **In front.** They are shown even while agentdeck is the active app (`330-343`).
- **Sound** is asked for, but none is set.
- **Outside an app bundle nothing is shown**: without a bundle identifier GPUI logs one line and stops (`104-109`). So
  `cargo run` shows none.
- **An empty tag** is reported to abort the process ([gpui 1104](https://github.com/zed-industries/gpui/issues/1104), open).

## Everything else

**Light and dark.** GPUI reports changes (`macos/window.rs:3966-3983`, `gpui/window.rs:2910`) and core-gpui follows them
(`core-gpui/root.rs:29-38`). When agentdeck's setting overrides the system, native parts (window buttons, panels, alerts)
stay in the system's look unless the app calls `App::set_window_appearance` (`gpui/app.rs:2063-2075`), which neither core-gpui
nor agentdeck does.

**Links and files.** agentdeck runs `xdg-open` for both (`gui/terminal/open.rs:86-106`, `DEFAULT` in
`crates/agentdeck-core/src/opener.rs:9`, a hint in `gui/settings.rs:72`). macOS has no such program, so each click would show
an error. GPUI has `open_url` through `NSWorkspace`, `open_with_system` through `open`, and `reveal_path` in the Finder
(`macos/platform.rs:808-814`, `1009-1041`). The reason `gui/terminal/open.rs:8-10` gives for avoiding `open_url` is how the
Linux one starts `xdg-open`; the macOS one starts no child process.

**Sleep and wake.** `App::on_system_sleep` and `on_system_wake` (`gpui/app.rs:1964`, `2021`) come from `NSWorkspace`
(`macos/platform.rs:1399-1419`). They arrive shortly after the event, so sleep isn't delayed for them. Frame timing is rebuilt
when a display wakes (`macos/window.rs:3366-3385`). `prevent_idle_sleep` exists (`gpui/app.rs:1945`).

**Power.** A covered window stops drawing (`macos/window.rs:3339-3364`). Inactive windows and Low Power Mode are capped near
30 frames a second (`gpui/platform.rs:2815-2831`). A stall that froze windows until an input event was fixed after the pin
([gpui 233](https://github.com/zed-industries/gpui/issues/233), [gpui 728](https://github.com/zed-industries/gpui/pull/728),
merged 2026-12-17).

**Displays**

- Every display reports its origin as 0,0, and window positions are relative to the window's own display
  (`macos/display.rs:114-150`, `macos/window.rs:964-985`).
- A window opened with bounds and no `display_id` goes to the primary display (`gpui/window.rs:1901-1913`). *Inference:*
  agentdeck (`gui/window_state.rs:70-101`) always reopens on the primary one, at the same offset.
- `PlatformDisplay::uuid` identifies a display across restarts (`macos/display.rs:85-112`), and Zed restores by it.
- `App::observe_displays` reports changes (`gpui/app.rs:2010`). Scale changes are handled (`macos/window.rs:3464-3500`).

**Trackpad**

- Two fingers give pixel deltas, a wheel gives lines (`macos/events.rs:269-297`). Momentum continues as more `Moved` events
  after `Ended`; nothing marks it ([gpui 276](https://github.com/zed-industries/gpui/issues/276), open).
- Pinch gives `PinchEvent` with the change in scale (`macos/events.rs:250-268`).
- The canvas fits as it is (`gui/canvas/view.rs:1624-1638`): two fingers pan, pinch zooms, ⌘ with the wheel zooms. ⌃ with the
  wheel only pans.
- **The terminal drops small scrolls.** It rounds each event to whole rows (`gui/terminal/view.rs:392`) and doesn't keep the
  rest, so slow movement under half a row does nothing. Zed adds deltas up
  ([`terminal.rs:2954-2979`](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/crates/terminal/src/terminal.rs#L2954-L2979)).

**Clipboard.** Text, images and file paths (`macos/pasteboard.rs`). The primary selection exists only on Linux and FreeBSD
(`gpui/app.rs:2126-2138`), and agentdeck's uses are already behind `cfg` (`gui/terminal/view.rs:497`, `631`, `855`).

**Accessibility.** Every window gets an AccessKit adapter that starts when an assistive program asks
(`macos/window.rs:2607-2640`, `gpui/window.rs:1979-2030`). `gpui-base` gives its components roles, and adds a hit test to the
window (`gpui-base/macos_accessibility.rs`). agentdeck sets a few labels (such as `gui/shell.rs:304`) and exposes nothing for the
terminal grid or canvas cards: its source has no `.role(` call.

**Icon.** `WindowOptions::icon` is for X11 (`gpui/platform.rs:2856-2857`). The Dock icon comes from the bundle.

## Build

**`font-kit` is missing.** `crates/agentdeck-gui/Cargo.toml:27` enables only `x11` and `wayland` on `gpui-platform`, whose own
default is `multithreaded` (`platform/Cargo.toml:41-42`). `gpui-base` lists the crate only for its tests, and core-gpui not at
all. `cargo tree --target aarch64-apple-darwin -e normal -f '{p} [{f}]'` shows `gpui-pre-macos v0.3.16 []`: no features. Without
the feature GPUI logs that "no text will be rendered" and uses an empty text system (`macos/platform.rs:223-234`). GPUI's README
says the same and gives `["font-kit", "wayland", "x11"]` as the setting for every system. The feature of the same name on
`gpui-pre` is empty and changes nothing (`gpui-pre` `Cargo.toml:65`).

**`x11` and `wayland` are harmless.** They only pass features on to `gpui_linux` (`platform/Cargo.toml:61-62`), a dependency on
Linux and FreeBSD alone; the Apple silicon tree has no `gpui-pre-linux`. It does have `zbus`, through `agentdeck-notify`.

**Xcode**

- By default the build script runs `xcrun metal` and `xcrun metallib` (`apple/build.rs:176-218`). GPUI's README asks for full
  Xcode, opened once, with `xcode-select` pointing at it.
- Since Xcode 26 the compiler is a separate download, the
  [Metal Toolchain](https://developer.apple.com/documentation/xcode/downloading-and-installing-additional-xcode-components):
  `xcodebuild -downloadComponent metalToolchain`. Zed lists the same step for its "unable to find utility metal" error
  ([macos.md](https://github.com/zed-industries/zed/blob/344bcda06a42124147911e689684d48a8853ef6b/docs/src/development/macos.md)).
- With `runtime_shaders` the script only joins two text files (`apple/build.rs:111-126`), and the shaders are compiled when the
  first window opens (`apple/src/metal_renderer.rs:260-266`). *Inference:* the command line tools are then enough, for a slightly
  slower start.

**Oldest macOS**

- Shaders are built for macOS 12 (`apple/build.rs:143`). Zed ships for 12.0 and sets it in three places: `MACOSX_DEPLOYMENT_TARGET`
  in `.cargo/config.toml` and `script/bundle-mac`, and `osx_minimum_system_version` in `crates/zed/Cargo.toml`.
- agentdeck sets nothing. [Rust's own default](https://doc.rust-lang.org/nightly/rustc/platform-support/apple-darwin.html) for
  Apple silicon is 11.0. An app sets its minimum with `MACOSX_DEPLOYMENT_TARGET` when building and
  [`LSMinimumSystemVersion`](https://developer.apple.com/documentation/bundleresources/information-property-list/lsminimumsystemversion)
  in its bundle.
- Newer features are checked at run time: display timing from 14 (`macos/window.rs:651-658`), full-screen bar from 15.3.

**Newer GPUI.** On 2026-12-09 GPUI moved to its [own repository](https://github.com/zed-industries/gpui) and released 0.3.0 as
`gpui`, `gpui_platform` and `gpui_platform_macos`. `gpui-base` 1.0.0 (2026-12-14) depends on that. `gpui-pre` has had nothing after
0.3.16. The fixes above dated 2026-12-14 or later came after 0.3.0, and no later release exists yet.

## Only a real Mac can show

1. That it builds (`zbus` included) and draws, once `font-kit` is on; and whether command line tools are enough with `runtime_shaders`.
2. Where the buttons look right in a 32px bar on this Mac's macOS version, and how much room to leave.
3. That dragging the bar works there (broken for some on 27.2), and entering and leaving full screen looks right.
4. Whether ⌘⇧Q reaches agentdeck or the system's Log Out takes it.
5. Dead keys, Option characters, a Japanese or Pinyin input method, and held keys in the terminal.
6. What closing by Dock ▸ Quit and by logging out does to running agents.
7. Notifications from a locally built, unnotarised bundle: whether permission is asked, whether a click removes the
   notification, whether dismissals sent on quit take effect in time.
8. Whether the Services menu crashes or is only empty.
9. How trackpad scrolling, momentum and pinch feel in the terminal and on the canvas.
10. What VoiceOver reads.
11. How the bundled fonts look next to Linux.

## Not found

- Any width or height GPUI gives for the window buttons.
- Any upstream plan to let an app refuse to quit.
- Whether macOS lets an app take ⌘⇧Q. Apple's pages only say what the shortcut does.
- Whether macOS removes a clicked notification by itself. Apple's page on responses doesn't say.
- Which macOS version the MacBook runs.

## Questions this raises

1. Is Option Meta or the character key in the terminal, or a setting as in Zed? The two exclude each other.
2. Is it acceptable that Dock ▸ Quit and logout stop agentdeck without asking, or do we take the hook upstream?
3. Which chords replace ⌘⇧Q, ⌘⇧C, ⌘⇧V and ⌥1 to ⌥9 on macOS, and does the rest of the ⌘⇧ set lose its shift?
4. Does closing the window quit, or leave agentdeck in the Dock as Mac apps often do?
5. Do we stay on `gpui-pre` 0.3.16 with its menu bugs, or move to `gpui` 0.3 with core-gpui first?
6. Xcode with the Metal Toolchain, or `runtime_shaders`?
7. Which macOS is the oldest we name: 12, as GPUI allows, or the MacBook's own?
8. Does agentdeck tell the user when notifications are refused, given that GPUI can't say?
