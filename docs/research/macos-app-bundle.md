# What macOS asks of an app you build yourself

Research for [What macOS asks of an app you build yourself](https://github.com/bRRRITSCOLD/agentdeck/issues/526), part of the map [#521](https://github.com/bRRRITSCOLD/agentdeck/issues/521). It collects facts. It doesn't decide anything.

State of the sources: 27 December 2026. The newest macOS then is 27.x, and Apple's source code is from the 26.x releases (Security-61901.120.67, xnu-12377.121.6).

Each fact carries one of these marks:

| Mark | Meaning |
| --- | --- |
| **[doc]** | Apple's documentation, technotes, manual pages or support pages, or a project's own documentation |
| **[source]** | Read in Apple's open source, or in the source of the crate or app named |
| **[staff]** | Said by Apple staff on the developer forums. Not official documentation, and it can change |
| **[measured]** | Seen on a GitHub macOS runner, see [Measurements](#measurements) |
| **[inferred]** | My conclusion from the facts next to it. Nobody states it |

## Short version

1. **Ad-hoc signing is enough to run the app, but every rebuild is a new program to macOS.** Folder permissions and the Keychain forget it. Notification permission stayed in my test. It seems to go by the bundle ID.
2. **A self-signed certificate should fix the folder permissions, but it doesn't fix the Keychain.** The login keychain has a second check, the partition list. It knows a self-signed program only by the hash of its code, as it does an ad-hoc one. A rebuilt self-signed program was refused its own item.
3. **A free "Apple Development" certificate is the only free option that should pass both checks after a rebuild.** It gives the program a team ID, and the partition list uses that.
4. **The daemon counts as part of agentdeck.app while the app that started it is running. After the app quits, that is open.** The one interface I could measure then shows no link any more, not even for new panes. Apple doesn't document what a folder prompt says in that case.
5. **An app opened from Finder or the Dock gets a bare environment:** `PATH=/usr/bin:/bin:/usr/sbin:/sbin`, working folder `/`, and 256 open files. The daemon inherits all of it.
6. **macOS 27 and 27.3 changed the privacy rules** for other apps' data and for Full Disk Access. The Mac's exact version matters.

## Bundle and signature

### The smallest bundle

```
agentdeck.app/Contents/
  Info.plist
  MacOS/agentdeck-gui        main executable (CFBundleExecutable)
  MacOS/agentdeckd           helper; Contents/Helpers/ is also allowed
  MacOS/agentdeck            helper
  Resources/agentdeck.icns   icon (CFBundleIconFile)
```

- The main executable goes in `Contents/MacOS`, helper tools in `Contents/MacOS` or `Contents/Helpers`, and everything that isn't code, scripts included, in `Contents/Resources`. Code in the wrong place can work day to day and then fail to sign. **[doc]** [Placing content in a bundle][placing]
- `CFBundleIdentifier` identifies the app to the system. It may hold letters, digits, hyphens and periods, and upper and lower case count as the same. **[doc]** [CFBundleIdentifier][bundleid]
- A bundle with `CFBundleExecutable`, `CFBundleIdentifier`, `CFBundleName`, `CFBundlePackageType` = `APPL`, `CFBundleShortVersionString`, `CFBundleVersion` and `LSMinimumSystemVersion` opened with `open` and ran. I didn't test which of these can go. **[measured]**
- The icon is a file named by `CFBundleIconFile`. **[doc]** [CFBundleIconFile][iconfile]
- The main executable should be a compiled program, not a script. The privacy system expects that. **[staff]** [On File System Permissions][f678819]
- The text in a folder prompt comes from `NSDocumentsFolderUsageDescription`, `NSDesktopFolderUsageDescription`, `NSDownloadsFolderUsageDescription`, `NSRemovableVolumesUsageDescription` and `NSNetworkVolumesUsageDescription`. They are optional, and Apple strongly recommends them. **[doc]** [NSDocumentsFolderUsageDescription][docskey]

### Is ad-hoc signing enough?

- On Apple silicon every native program must be signed, and "a simple ad-hoc signature is sufficient". The linker adds one by itself. It covers only that executable, and a tool that changes the file afterwards (`strip`, `install_name_tool`) breaks it. **[doc]** [macOS 11.0.1 universal apps release notes][bigsur]
- `cargo build` leaves exactly that: `flags=0x20002(adhoc,linker-signed)`. **[measured]**
- The linker's signature covers the executable, not the bundle. A bundle with only linker signatures runs, but `codesign --verify` fails on it ("code has no resources but signature indicates they must be present"), its `Info.plist` isn't bound, and its identifier is the file name instead of the bundle ID. **[measured]**
- `codesign --deep` is deprecated for signing since macOS 13. **[doc]** `codesign(1)`, [printed on the runner][run2]
- `codesign -s - agentdeck.app` signs the bundle and its main executable. Without `--deep` it accepts the nested helpers with the signature the linker left, and the bundle verifies. Each helper then keeps its file name as identifier. **[measured]**
- A linker signature is only a placeholder: Apple's header says it "should be ignored in any new signing operation", and `codesign` replaces it without `--force`. **[measured]** **[source]** [CSCommon.h][cscommon], [CodeSigner.cpp][codesigner]
- Sign from the inside out, helpers first and the bundle last. **[doc]** [Creating distribution-signed code for the Mac][distsigned]
- Give each helper its own identifier with `codesign -i <bundle id>.<name>`. **[doc]** [Embedding a helper tool][helper], [TN3127][tn3127]
- Don't overwrite a signed program in place. The system remembers the old signature for that file, and the new one can crash with "Code Signature Invalid". Write a new file and rename it, or use `ditto`. **[doc]** [Updating Mac software][updating]
- No provisioning profile is needed as long as the app claims no restricted entitlement. **[doc]** [TN3125][tn3125]

### Notifications

**An ad-hoc signature on the bundle is enough. The linker's signatures alone aren't.** What a permission request with the quiet `provisional` option got: **[measured]**

| Bundle | Started | Result |
| --- | --- | --- |
| Only linker signatures | Opened with `open`, or run directly | Refused, `UNErrorDomain` code 1 |
| Ad-hoc or self-signed | Program inside run directly, bundle never opened before | Refused, "Notifications are not allowed for this application" |
| Ad-hoc or self-signed | Opened with `open` | Granted, notification accepted |
| The same, opened once before | Program inside run directly | Permission still there |

So the bundle has to be signed as a whole, and Launch Services has to have opened it once. Rows 3 and 4 are from macOS 26.7.3 and row 2 is from 27.0.1. Row 1 was the same on both.

- **The permission survived a rebuild**, ad-hoc as well as self-signed, with the same bundle ID and path. **[measured]** on 26.7.3 So notifications seem to go by the bundle ID and not by the signature. **[inferred]** I could only test the quiet permission, not one given in a prompt.
- Outside a bundle, `UNUserNotificationCenter` ends the program with an exception: `bundleProxyForCurrentProcess is nil`. **[measured]**
- The GPUI version agentdeck pins (`gpui-pre-macos` 0.3.16) already has notifications on this API. It checks for a bundle identifier first and does nothing without one. It asks for permission (alert and sound) at the first notification and passes clicks back to the app. **[source]** `src/system_notifications.rs` in [gpui-pre-macos 0.3.16][gpuimacos]
- WezTerm's source says the app "must be code-signed for UNUserNotificationCenter to work". **[source]** [wezterm-toast-notification][weznotify]
- The `provisional` option delivers quietly to Notification Centre without asking first. **[doc]** [UNAuthorizationOptions.provisional][provisional]
- Known problem in macOS 27.2: on a clean install some apps might not prompt for notifications. **[doc]** [macOS 27.2 release notes][rn272]

## What survives a rebuild

### How macOS recognises a program

Signed code has a *designated requirement*: a rule that says which later code counts as the same program. macOS stores it in the privacy database next to your answer and checks new builds against it. **[doc]** [TN3127][tn3127]

| | Ad-hoc | Self-signed certificate | Free Apple Development certificate |
| --- | --- | --- | --- |
| Designated requirement | The hash of this one build **[measured]** | Identifier and the exact certificate **[source]** [drmaker.cpp][drmaker] **[measured]** | Identifier, Apple as issuer and the certificate's name **[doc]** [TN3127][tn3127] |
| Folder answers after a rebuild | Lost, prompts come back **[doc]** [TN3127][tn3127] **[staff]** [thread][f678819] | Kept while the certificate stays the same **[inferred]** | Kept, also with a renewed certificate of the same name **[inferred]** |
| Notification permission after a rebuild | Kept **[measured]** | Kept **[measured]** | Kept **[inferred]** |
| Keychain, first check (which app) | Fails **[measured]** | Passes **[source]** [codesigdb.cpp][codesigdb] **[measured]** | Passes **[inferred]** |
| Keychain, second check (partition list) | `cdhash:…`, fails **[measured]** | `cdhash:…`, **fails** **[source]** [clientid.cpp][clientid] **[measured]** | `teamid:…`, should pass **[source]** [clientid.cpp][clientid] |
| How it is made | `codesign -s -` | Keychain Access, or `openssl` and `security import` | Xcode, signed in with an Apple Account |
| How long it lasts | — | As long as you choose | Typically one year **[doc]** [TN3161][tn3161] |

### Ad-hoc

- Two builds that differ in one constant got different hashes, and build 2 failed build 1's requirement. **[measured]**
- The manual says ad-hoc signing "identifies exactly one instance of code" and that "significant restrictions apply". **[doc]** `codesign(1)`, [printed on the runner][run2]
- Apple staff: with unsigned or ad-hoc code "the system can't tell that version N+1 of your code is the same as version N, and thus you'll encounter excessive prompts." **[staff]** [On File System Permissions][f678819]

### Self-signed

- **Making it by hand:** Keychain Access → Certificate Assistant → Create a Certificate, identity type *Self Signed Root*, certificate type *Code Signing*. Tick *Let me override defaults* to set how long it is valid. **[doc]** [Code signing tasks][cstasks]
- **Making it with a script:** `openssl req -x509` with `extendedKeyUsage=codeSigning`, `openssl pkcs12 -export`, then `security import -T /usr/bin/codesign`. `security set-key-partition-list -S apple-tool:,apple:` stops the prompt when `codesign` uses the key. This worked on the runner with its own `openssl` (LibreSSL 3.3.6). **[measured]**
- **It doesn't have to be trusted.** `security find-identity` listed it as `CSSMERR_TP_NOT_TRUSTED`, with 0 valid identities, and `codesign -s "<name>"` signed with it anyway. **[measured]**
- Most of macOS cares only that code is validly signed and stable, and not who signed it. Self-signed is fine for that. The Application Firewall is an exception. **[doc]** [TN2206][tn2206]
- Build 2 satisfied build 1's requirement: `identifier "…" and certificate leaf = H"…"`. **[measured]**
- The requirement holds the certificate's hash. A new certificate, even with the same name, is a new program. Keep a backup of the key. **[source]** [drmaker.cpp][drmaker] **[inferred]**
- Code signed with a certificate that has since expired stays valid. **[doc]** [TN2206][tn2206] `find-identity` doesn't offer an expired certificate as valid. **[doc]** [TN3161][tn3161]
- TN2206 says self-signed identities work by default for the Keychain. The same page describes only the first check. The partition list came later, in OS X 10.11.4. **[doc]** [TN2206][tn2206] **[source]** [ssblob.h][ssblobh]

### Free Apple Development certificate

- You add an Apple Account in Xcode, which makes the certificate. The free "Personal Team" allows 10 App IDs and 3 devices, and its *provisioning profiles* expire after 7 days. **[doc]** [Compare memberships][memberships] A Mac app without restricted entitlements needs no profile **[doc]** [TN3125][tn3125], so the 7 days shouldn't matter here. **[inferred]**
- Apple code-signing certificates last "typically a year". **[doc]** [TN3161][tn3161] I found no Apple page that gives the number for a Personal Team.
- Apple Development certificates carry the marker 1.2.840.113635.100.6.1.12. **[doc]** [WWDR certification practice statement, 4.11.23][cps] The Keychain gives code with that marker the partition `teamid:<team>`. **[source]** [clientid.cpp][clientid]
- So a rebuild, and also a renewed certificate, should stay silent in the Keychain. **[inferred]** This needs a Mac to confirm, see [test 3](#what-only-a-mac-can-settle).

### What you click after a rebuild

| | Ad-hoc | Self-signed | Apple Development |
| --- | --- | --- | --- |
| Folder prompt, per folder | Allow again | Nothing | Nothing |
| Notifications | Nothing | Nothing | Nothing |
| Keychain dialog, per stored item | Password and *Always Allow*, again | Password and *Always Allow*, again | Nothing after the first time |

This table is **[inferred]** from the facts above. No prompt was seen on a screen.

- *Always Allow* adds the program to both lists in one step, so it is one dialog for each item and build. **[source]** [acl_keychain.cpp][aclkeychain], [acls.cpp][acls]
- To clear stale answers: `tccutil reset SystemPolicyDocumentsFolder <bundle id>`, and the same for `SystemPolicyDesktopFolder`, `SystemPolicyDownloadsFolder` and `SystemPolicyRemovableVolumes`. **[doc]** [NSDocumentsFolderUsageDescription][docskey]

## Folder prompts

### Which program the prompt names

macOS charges an access to the *responsible code*, not always to the program that reads. Apple staff say the rules are "not documented, has changed in the past, and may well change in the future". **[staff]** [thread 756510][f756510]

| How agentdeckd starts | Responsible code |
| --- | --- |
| Child of agentdeck.app | agentdeck.app **[staff]** [thread 756510][f756510] |
| From a shell in Terminal | Terminal **[staff]** [thread 756510][f756510] |
| Over SSH | The SSH server **[staff]** [thread 756510][f756510] |
| Launch agent registered with `SMAppService` | The app **[staff]** [thread 756510][f756510] |
| Launch agent from a plist in `~/Library/LaunchAgents` | The daemon itself, unless `AssociatedBundleIdentifiers` ties it to the app **[staff]** [thread 756510][f756510]. That key needs matching team IDs **[doc]** [Updating helper executables][updhelpers], and ad-hoc and self-signed code has none **[measured]** |

- The programs an agent runs (`claude`, `git`, `rg`) are further down the same chain, so they count the same way. **[inferred]**
- The link most often breaks when the child "does something 'odd'… such as trying to daemonise itself". **[staff]** [On File System Permissions][f678819]
- The kernel copies the responsible process from parent to child when the child is made. **[source]** [kern_fork.c][kernfork]

### When the app has quit

I asked the system's own private call (`responsibility_get_pid_responsible_for_pid`) on macOS 27.0.1. **[measured]**

| | App running | App has quit | A pane started after that |
| --- | --- | --- | --- |
| Daemon as agentdeck starts it now (own process group) | The app | The daemon itself | **The pane's own program** |
| Daemon started with *disclaim* | The daemon itself | The daemon itself | The daemon |
| Daemon started from a shell | The program above that shell | The same, as long as that program runs | The same |
| Launch agent (plist or `SMAppService`) | Itself | Itself | Not tested |

Two limits:

- This call only knows running *processes*. Apple staff say the privacy system also keeps a responsible *code* when no such process runs, and that only Endpoint Security shows it. **[staff]** [thread 731504][f731504] So a prompt may still name agentdeck after the app has quit.
- The runner has System Integrity Protection off, and reading `~/Documents` there never reached the privacy system. The runner says nothing about prompts.

If the prompt follows what I measured, then after quitting the app each program in a pane would ask for itself. **[inferred]** See [test 1](#what-only-a-mac-can-settle).

### Disclaim

- `responsibility_spawnattrs_setdisclaim` is a private call that makes a child responsible for itself. LLDB, Chromium and iTerm2 use it. **[source]** [LLDB][lldbdisclaim], [Chromium][chromedisclaim], [iTerm2][itermspawn]
- iTerm2 has it as the setting `disclaimChildren`, off by default. **[source]** [iTermAdvancedSettingsModel.m][itermsettings]

### When prompts appear

- Each location asks once per app and remembers the answer. Prompts appear only in a graphical login. Anywhere else, access without an answer is refused. Files & Folders answers are per user, Full Disk Access is for the whole system. **[staff]** [On File System Permissions][f678819]
- Documents, Desktop, Downloads, iCloud Drive, network volumes and removable volumes need consent. **[doc]** [Controlling app access to files][platformsec] A USB drive is a removable volume. **[doc]** [NSRemovableVolumesUsageDescription][removable] Apple doesn't publish the full list of protected places. **[staff]** [On File System Permissions][f678819]
- Opening a file in an Open panel, dropping it on the app or creating it from the app counts as consent for that file. **[doc]** [NSRemovableVolumesUsageDescription][removable]

### Full Disk Access

- Full Disk Access covers all files, including other apps' data and Time Machine backups. It has no prompt: the user adds the app in System Settings. **[doc]** [Privacy & Security settings][privacysettings], [Controlling app access to files][platformsec]
- Given to agentdeck.app, it should cover the daemon and its panes for as long as agentdeck.app is the responsible code. An ad-hoc rebuild should lose it, like any other answer. **[inferred]**
- **From macOS 27.3** the user can pick single protected folders instead of the full disk, and full access takes a *Bypass System Protections* confirmation and a password. Grants made earlier stay. **[doc]** [Support article 149699][fda273], [macOS 27.3 release notes][rn273]
- The settings link `x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles` stopped working in 27.3. **[doc]** [macOS 27.3 release notes][rn273]

### New in macOS 27

All **[doc]** from the [macOS 27 release notes][rn27] unless marked:

- Reading another team's app container no longer prompts. It is refused, and managed in Privacy & Security.
- A program without a bundle ID can't be allowed into single app containers. The workaround given is Full Disk Access.
- Data that malware often targets may be blocked. Apple staff call the block on browser folders in `~/Library/Application Support` "an intentional change". **[staff]** [thread 847030][f847030]
- launchd no longer loads plists that carry the quarantine mark.

Local network access works by the same identity. Ad-hoc code is unreliable there, a helper counts as its app, tools run from Terminal are exempt, and launch agents aren't. **[doc]** [TN3179][tn3179]

## Keychain from the daemon

### The two keychains

| | File-based (login keychain) | Data protection |
| --- | --- | --- |
| Without entitlements | Works **[measured]** | `errSecMissingEntitlement` (-34018), whether linker-signed, ad-hoc or self-signed **[measured]** |
| Needs | Nothing | An access group from an entitlement that a provisioning profile allows, so an app-like bundle **[doc]** [TN3137][tn3137] |
| Forcing the entitlement with an ad-hoc signature | — | The system kills the program at launch **[measured]** |
| Access rule | App list and partition list | Access groups |
| Future | "On the road to deprecation" **[doc]** [TN3137][tn3137] | Apple's recommendation |

- `SecItem` calls use the file-based keychain unless `kSecUseDataProtectionKeychain` is set. **[doc]** [TN3137][tn3137]
- A Personal Team profile could in theory unlock the data protection keychain. It would expire after 7 days. **[inferred]** from [Compare memberships][memberships]

### What a rebuild does to a stored token

Build 1 stored an item. Build 2 replaced it at the same path and tried the following, with dialogs switched off, so "refused" is where a person would see a dialog. macOS 26.7.3, file-based keychain with a partition list: **[measured]**

| Build 2 does this | Linker-signed or ad-hoc | Self-signed |
| --- | --- | --- |
| Finds the item and reads its name | Works | Works |
| **Reads the secret** | **Refused**, `errSecAuthFailed` (-25293) | **Refused**, the same error |
| Overwrites the secret | Works | Works |
| Reads it after overwriting it | Refused | Works |
| Reads it when the partition list names build 2 | Refused | Not shown: the overwrite before it had already given build 2 access |
| Deletes the item and adds it again | Works | Works |

- The item's partition list held `cdhash:` and build 1's hash, for all three signatures. **[measured]**
- So with a self-signed certificate an install script might bring the partition list up to date after each build: `security set-generic-password-partition-list -S cdhash:<new hash>`. **[inferred]** from Apple's source. The run doesn't prove it, because its test read an item that build 2 had just overwritten. The command needs the keychain's password. **[doc]** `security(1)`, [printed on the runner][run2]
- Only keychain files inside a `Library/Keychains` folder have the partition list. A keychain file elsewhere has only the first check. **[source]** [ssblob.cpp][ssblobcpp] There, a self-signed rebuild read its item and an ad-hoc rebuild didn't. **[measured]** on 27.0.1
- `/usr/bin/security` is Apple-signed, so its items get the partition `apple-tool:`, which no rebuild of agentdeck changes. **[source]** [clientid.cpp][clientid] **[measured]** Another program was refused such an item, even one made with `-A` ("any application"). **[measured]** GitHub's `gh` stores its token this way: it runs `/usr/bin/security` instead of calling the Keychain. **[source]** [go-keyring][gokeyring] Any program that runs `security` can then read the item as well. **[inferred]**

### Rust crates

The workspace pins `keyring-core = "=1.0.1"`.

| Crate | Fits 1.0.1? | Keychain | Licence and upkeep |
| --- | --- | --- | --- |
| [`apple-native-keyring-store`][ankstore] 1.0.0 – 1.0.2 | Yes, needs `^1` | Feature `keychain`: file-based. Feature `protected`: data protection | MIT or Apache-2.0. Same project as `keyring-core`. 1.0.0 in April 2026, 1.0.3 in November 2026 |
| `apple-native-keyring-store` 1.0.3 | **No, needs `keyring-core ^1.1`** | Same | Same |
| [`security-framework`][secfw] 3.7.0 | Doesn't use it | Both, at a lower level | MIT or Apache-2.0. February 2026. Already in `Cargo.lock` through other crates |

What differs from the Secret Service store that agentdeck uses now, all **[source]** [apple-native-keyring-store 1.0.2][ankstore]:

- Searching uses the keys `service` and `user`. The Linux store uses `service` and `username`.
- `get_attributes` returns nothing on this store. The user name comes from `get_specifiers()`.
- It can't be given the path of a keychain file. It opens the default keychain of a domain: User, System, Common or Dynamic.
- Most errors, a refused prompt included, arrive as `PlatformFailure`.

### Tests with a separate keychain

- **Through the crate:** the default keychain is looked up through `$HOME`. **[source]** [DLDBListCFPref.cpp][dldb] With `HOME` set to a temporary folder, `security create-keychain`, `default-keychain -d user -s` and `unlock-keychain` gave a test its own "User" keychain. Adding, reading and deleting worked, and the real login keychain wasn't touched. This ran on a GitHub macOS 27 runner without a prompt. **[measured]**
- **Through `security-framework`:** `CreateOptions::create(path)` makes a keychain file, `SecKeychain::open(path)` opens it, and `SecKeychain::disable_user_interaction()` turns a would-be dialog into an error. **[source]** [security-framework][secfw]
- Put the test keychain in a folder named `Library/Keychains`, otherwise it has no partition list and behaves differently from the real one. **[source]** [ssblob.cpp][ssblobcpp]

## What the daemon inherits

### At start

Measured on macOS 27.0.1 with a process started the way agentdeck starts its daemon: **[measured]**

| | App opened from a launchd job | App started with `open` in a shell | Launch agent |
| --- | --- | --- | --- |
| `PATH` | `/usr/bin:/bin:/usr/sbin:/sbin` | **The shell's `PATH`** | `/usr/bin:/bin:/usr/sbin:/sbin` |
| Other variables | `HOME USER LOGNAME SHELL TMPDIR SSH_AUTH_SOCK __CFBundleIdentifier` and a few more; no `LANG`, no `TERM` | All of the shell's | `HOME USER LOGNAME SHELL TMPDIR SSH_AUTH_SOCK` and a few more |
| Working folder | `/` | `/` | `/` |
| Open files, soft / hard | 256 / unlimited | 256 / unlimited | 256 / unlimited |
| Processes, soft / hard | 1333 / 2000 on this runner | Same | Same |

- Finder and the Dock should give the same values as the first column. **[inferred]** WezTerm's FAQ describes the same sparse `PATH` there. **[doc]** [WezTerm FAQ][wezfaq]
- The daemon gets the app's values unchanged. **[measured]**
- `open` passes the shell's variables on by design. **[doc]** `open(1)`, [printed on the runner][run2]
- Testing with `open` from a terminal hides a missing `PATH`. Start the app from Finder or the Dock to see the real one. **[inferred]**
- `LSEnvironment` in `Info.plist` sets variables for apps that Launch Services starts. **[doc]** [LSEnvironment][lsenv]
- A process may raise its own open-file limit up to the hard limit and `kern.maxfilesperproc`. **[source]** [kern_resource.c][kernresource]

### App Nap

- App Nap can slow an app that isn't in front, isn't drawing in a visible window, plays no sound and holds no activity assertion. It lowers priority and slows timers and disk access. **[doc]** [App Nap][appnap]
- An app opts out with `NSProcessInfo.beginActivity(options:reason:)`. **[doc]** [beginActivity][beginactivity] The pinned GPUI doesn't call it. **[source]** [gpui-pre-macos 0.3.16][gpuimacos]
- A child process doesn't inherit App Nap's throttling from its parent. **[source]** [task_policy.c][taskpolicy] The daemon wasn't throttled during about a minute of measuring, before or after the app quit. **[measured]** That is too short, and on a virtual machine, to rule App Nap out.

### At logout

- loginwindow "attempts to terminate all foreground and background user processes". Background ones get a Quit event and then `SIGKILL`. **[doc]** [Lifecycle of a daemon][lifecycle]
- Apple's older technote ties this to processes that use the window server, and says those don't survive. **[doc]** [TN2083][tn2083] `agentdeckd` doesn't use it.
- launchd sends `SIGTERM` to the user agents it started. **[doc]** [Creating launchd jobs][launchdjobs]
- iTerm2 has a setting "Allow sessions to survive logging out and back in". **[source]** [iTermAdvancedSettingsModel.m][itermsettings] That suggests a detached process can outlive a logout. **[inferred]** What happens to agentdeckd needs a Mac, see [test 4](#what-only-a-mac-can-settle).

### Launch agent or detached child

| | Detached child (now) | Plist in `~/Library/LaunchAgents` | `SMAppService` |
| --- | --- | --- | --- |
| Started by | The app or the CLI | launchd, at login or on demand | launchd, after the app registers it |
| Restart after a crash | No | Yes, with `KeepAlive` **[doc]** `launchd.plist(5)`, [printed on the runner][run2] | Yes, with `KeepAlive` |
| Setup | None | Write a plist and run `launchctl bootstrap` | Plist in `Contents/Library/LaunchAgents`, one call, macOS 13 or later **[doc]** [SMAppService][smapp] |
| Shown in Login Items | No **[inferred]** | Yes **[doc]** [Updating helper executables][updhelpers] | Yes, under the app **[doc]** [Updating helper executables][updhelpers] |
| Counts as part of the app | Only while the app runs **[measured]** | No, see [Folder prompts](#which-program-the-prompt-names) | Yes **[staff]** [thread 756510][f756510] |
| CPU and disk | As the app **[inferred]** | Lightly limited by default. `ProcessType` = `Interactive` lifts that **[doc]** `launchd.plist(5)`, [printed on the runner][run2] | Same |
| Signature | None beyond the linker's | Ran ad-hoc signed **[measured]** | See below |

- `SMAppService.register()` worked from an ad-hoc and from a self-signed bundle on macOS 27.0.1. Status went to *enabled* without an error. After the bundle was rebuilt in place, `launchctl kickstart -k` started the new build. **[measured]** The runner didn't restart or log in again, and it has System Integrity Protection off.
- Apple staff advise against that signing. App and helper should use the same Apple-issued identity, and with ad-hoc signing "you will see problems like this". The report was that the permission to run in the background was lost at every restart. **[staff]** [thread 799910][f799910]
- Timers of launchd jobs are batched to save power unless `LegacyTimers` is set, and that may only work with `ProcessType` = `Interactive`. **[doc]** `launchd.plist(5)`, [printed on the runner][run2]
- When a launchd job's main process ends, launchd kills what is left in its process group, unless `AbandonProcessGroup` is set. **[doc]** `launchd.plist(5)`, [printed on the runner][run2] agentdeck's panes run in their own sessions and so in other groups. **[inferred]**

## How comparable apps do it

| App | Local bundle | Local signature | Environment |
| --- | --- | --- | --- |
| **Zed** | `script/bundle-mac`, options for a debug build and for installing into `/Applications` | Ad-hoc by default, own certificate through `MACOS_SIGNING_KEY` **[source]** [bundle-mac][zedbundle] | Runs the login shell and copies its variables |
| **WezTerm** | `ci/deploy.sh` fills a template `.app` with the GUI, the mux server and the CLI | None beyond the linker's, unless `MACOS_TEAM_ID` is set **[source]** [deploy.sh][wezdeploy] | Leaves it to the login shell in the pane |
| **Alacritty** | `make app` fills a template `.app` | Removes the signature, then `codesign --force --deep --sign -` **[source]** [Makefile][alamake] | Leaves it to the login shell |
| **Ghostty** | Xcode project, needs Xcode 26 | `CODE_SIGN_IDENTITY = "-"` for debug and local release. The debug build has its own bundle ID **[source]** [project.pbxproj][ghosttyproj] | Starts shells through `/usr/bin/login` **[source]** [Exec.zig][ghosttyexec] |

Things they hit that agentdeck will meet too:

- **Zed's development builds don't use the Keychain.** They keep credentials in a plain file "to work around the annoyance of having to constantly re-allow access to the system keychain". **[source]** [zed_credentials_provider.rs][zedcreds]
- **Zed raises the open-file limit** to 10,240 at start. **[source]** [util.rs][zedutil]
- **iTerm2 has the design closest to agentdeck:** a server that owns the terminals and outlives the app. **[source]** [iTermFileDescriptorMultiClient][itermclient]
  - It copies the server out of the bundle to `~/Library/Application Support/iTerm2`, so an update can't delete it.
  - It calls `setsid()` but stays a child of the app, because tools walk from the shell up to the app.
- **WezTerm writes prompt texts for others:** "An application launched via WezTerm would like to access…". **[source]** [Info.plist][wezplist]
- **WezTerm's FAQ covers the missing `PATH`.** Its advice is to run the program through the login shell, or to give the full path. **[doc]** [WezTerm FAQ][wezfaq]

### Getting the login shell's environment

| | Zed | VS Code |
| --- | --- | --- |
| When | Not started from a terminal | Not started from its command-line tool |
| Command | `$SHELL -l -i -c 'cd ~; zed --printenv'` in a new session | `$SHELL -i -l -c '<itself> -p JSON.stringify(process.env)'` |
| Shell from | The password database | The system's default shell |
| Then | Sets every variable except `SHLVL` | Merges them, without `XDG_RUNTIME_DIR` |
| Time limit | None found | 10 s, can be changed |
| Source | [shell_env.rs][zedshellenv], [util.rs][zedutil] | [shellEnv.ts][vscodeshellenv] |

## What only a Mac can settle

1. **Whose name is on the folder prompt.** Sign ad-hoc and open agentdeck from Finder. In a pane run `ls ~/Documents` and read the prompt. Then `tccutil reset SystemPolicyDocumentsFolder <bundle id>`, quit the app but keep the daemon, open the app again and run it in a *new* pane. Reset again, stop the daemon, start it with `agentdeck` from Terminal and repeat. Note the name each time.
2. **What a rebuild costs in the privacy settings.** Allow Documents and notifications in their prompts, change one line, rebuild and sign the same way, and try both again. Do it once ad-hoc and once self-signed.
3. **What a rebuild costs in the Keychain.** Store a token, rebuild, and read it. Do it ad-hoc, self-signed and with an Apple Development certificate. Expected: a dialog, a dialog, nothing.
4. **Logout.** Start a pane with `sleep 100000`, log out and in again, and look for `agentdeckd` with `ps`. If it lives, check that it can still read the Keychain and that a new pane can run `git` over SSH.
5. **App Nap.** Leave the app behind another window for ten minutes with a pane that prints the time every second. Look at the *App Nap* column in Activity Monitor for the app and the daemon.
6. **`SMAppService` after a restart**, with an ad-hoc bundle: register, restart the Mac, and check the status and Login Items.
7. **Full Disk Access after an ad-hoc rebuild**, and what 27.3 asks for when it is turned on.

## New questions for the map

1. Which macOS version does the Mac run, and what is the oldest one to support? 27 and 27.3 changed the privacy rules.
2. Which signature do local builds use? Only the Apple Development certificate should keep both the folder answers and the Keychain without extra steps. It needs Xcode, an Apple Account and a renewal about once a year. A self-signed one might do with an extra command and the keychain password after each build, which is untested.
3. Where does the token live in a local build: own Keychain item, `/usr/bin/security` as `gh` does, or a file as Zed does?
4. Does `keyring-core` stay at 1.0.1? That holds `apple-native-keyring-store` at 1.0.2 or older.
5. How do agent CLIs get found when the app starts from the Dock? The daemon passes its own `PATH` on to panes, and that would be the bare one.
6. Who raises the open-file limit of 256, and do panes get the raised value?
7. Does the daemon run from inside the bundle or from a copy outside? Replacing the bundle removes the program under a running daemon.
8. Should the daemon stay a child of the app, disclaim, or become a launch agent? The choice decides whose name is on the prompts.
9. Do development builds get their own bundle ID, as Ghostty's do, so that they don't share permissions with the installed app?

## Measurements

A throwaway program ran on GitHub's macOS runners. The probe and its scripts are in this branch's history: [first run][commit1], [second run][commit2].

| Run | macOS | What it measured |
| --- | --- | --- |
| [First run][run1], job `xcode-27` | 27.0.1 (26A434) | Signatures, designated requirements, keychain files outside `Library/Keychains`, the `HOME` trick, data protection keychain, start through Launch Services, launchd and a shell, responsible process, `SMAppService` |
| [Second run][run2], job `macos-26` | 26.7.3 (25G342) | Keychain files with a partition list, notifications for opened bundles and after a rebuild, manual pages |

The other job of each run got no runner from GitHub, so neither set was measured on both versions. The partition list and the notification results are therefore not confirmed on macOS 27.

Limits of the runner: it is a virtual machine, System Integrity Protection is off, nobody can click a prompt, and it can't log out or restart.

[placing]: https://developer.apple.com/documentation/bundleresources/placing-content-in-a-bundle
[bundleid]: https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleidentifier
[iconfile]: https://developer.apple.com/documentation/bundleresources/information-property-list/cfbundleiconfile
[docskey]: https://developer.apple.com/documentation/bundleresources/information-property-list/nsdocumentsfolderusagedescription
[removable]: https://developer.apple.com/documentation/bundleresources/information-property-list/nsremovablevolumesusagedescription
[lsenv]: https://developer.apple.com/documentation/bundleresources/information-property-list/lsenvironment
[bigsur]: https://developer.apple.com/documentation/macos-release-notes/macos-big-sur-11_0_1-universal-apps-release-notes
[distsigned]: https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac
[helper]: https://developer.apple.com/documentation/xcode/embedding-a-helper-tool-in-a-sandboxed-app
[updating]: https://developer.apple.com/documentation/security/updating-mac-software
[tn3125]: https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles
[tn3127]: https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements
[tn3137]: https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains
[tn3161]: https://developer.apple.com/documentation/technotes/tn3161-inside-code-signing-certificates
[tn3179]: https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy
[tn2083]: https://developer.apple.com/library/archive/technotes/tn2083/_index.html
[tn2206]: https://developer.apple.com/library/archive/technotes/tn2206/_index.html
[cstasks]: https://developer.apple.com/library/archive/documentation/Security/Conceptual/CodeSigningGuide/Procedures/Procedures.html
[cps]: https://www.apple.com/certificateauthority/pdf/Apple_WWDR_CPS_v1.32.pdf
[memberships]: https://developer.apple.com/support/compare-memberships/
[provisional]: https://developer.apple.com/documentation/usernotifications/unauthorizationoptions/provisional
[rn27]: https://developer.apple.com/documentation/macos-release-notes/macos-27-release-notes
[rn272]: https://developer.apple.com/documentation/macos-release-notes/macos-27_2-release-notes
[rn273]: https://developer.apple.com/documentation/macos-release-notes/macos-27_3-release-notes
[fda273]: https://support.apple.com/en-us/149699
[privacysettings]: https://support.apple.com/guide/mac-help/change-privacy-security-settings-on-mac-mchl211c911f/mac
[platformsec]: https://support.apple.com/guide/security/controlling-app-access-to-files-secddd1d86a6/web
[appnap]: https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/AppNap.html
[beginactivity]: https://developer.apple.com/documentation/foundation/processinfo/beginactivity(options:reason:)
[lifecycle]: https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/Lifecycle.html
[launchdjobs]: https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html
[smapp]: https://developer.apple.com/documentation/servicemanagement/smappservice
[updhelpers]: https://developer.apple.com/documentation/servicemanagement/updating-helper-executables-from-earlier-versions-of-macos
[f678819]: https://developer.apple.com/forums/thread/678819
[f731504]: https://developer.apple.com/forums/thread/731504
[f756510]: https://developer.apple.com/forums/thread/756510
[f799910]: https://developer.apple.com/forums/thread/799910
[f847030]: https://developer.apple.com/forums/thread/847030
[cscommon]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_codesigning/lib/CSCommon.h#L284
[codesigner]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_codesigning/lib/CodeSigner.cpp
[drmaker]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_codesigning/lib/drmaker.cpp#L85
[codesigdb]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/securityd/src/codesigdb.cpp
[clientid]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/securityd/src/clientid.cpp#L187
[acls]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/securityd/src/acls.cpp#L159
[aclkeychain]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/securityd/src/acl_keychain.cpp#L100
[ssblobh]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurityd/lib/ssblob.h#L81
[ssblobcpp]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurityd/lib/ssblob.cpp#L58
[dldb]: https://github.com/apple-oss-distributions/Security/blob/Security-61901.120.67/OSX/libsecurity_keychain/lib/DLDBListCFPref.cpp#L625
[kernfork]: https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_fork.c#L1053
[kernresource]: https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/bsd/kern/kern_resource.c
[taskpolicy]: https://github.com/apple-oss-distributions/xnu/blob/xnu-12377.121.6/osfmk/kern/task_policy.c#L733
[ankstore]: https://docs.rs/crate/apple-native-keyring-store/1.0.2/source/src/keychain.rs
[secfw]: https://docs.rs/security-framework/3.7.0/security_framework/os/macos/keychain/index.html
[gokeyring]: https://github.com/zalando/go-keyring/blob/v0.2.9/keyring_darwin.go
[gpuimacos]: https://docs.rs/crate/gpui-pre-macos/0.3.16/source/src/system_notifications.rs
[lldbdisclaim]: https://github.com/llvm/llvm-project/blob/70c42bc221deafaf01328bbe58ffa07dd0186dc8/lldb/source/Host/macosx/objcxx/PosixSpawnResponsible.h
[chromedisclaim]: https://chromium.googlesource.com/chromium/src/+/main/base/process/launch_mac.cc
[itermspawn]: https://github.com/gnachman/iTerm2/blob/92f5f026982236c7ab5f70de9f7df81f35c4b349/sources/System/iTermPosixTTYReplacements.c
[itermsettings]: https://github.com/gnachman/iTerm2/blob/92f5f026982236c7ab5f70de9f7df81f35c4b349/sources/Settings/iTermAdvancedSettingsModel.m
[itermclient]: https://github.com/gnachman/iTerm2/blob/92f5f026982236c7ab5f70de9f7df81f35c4b349/sources/Tasks/iTermFileDescriptorMultiClient.m
[zedbundle]: https://github.com/zed-industries/zed/blob/653d9b9fb1201edc55902db5996e190e260f720c/script/bundle-mac
[zedcreds]: https://github.com/zed-industries/zed/blob/653d9b9fb1201edc55902db5996e190e260f720c/crates/zed_credentials_provider/src/zed_credentials_provider.rs
[zedutil]: https://github.com/zed-industries/zed/blob/653d9b9fb1201edc55902db5996e190e260f720c/crates/util/src/util.rs
[zedshellenv]: https://github.com/zed-industries/zed/blob/653d9b9fb1201edc55902db5996e190e260f720c/crates/util/src/shell_env.rs
[wezdeploy]: https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/ci/deploy.sh
[weznotify]: https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/wezterm-toast-notification/src/macos.rs
[wezplist]: https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/assets/macos/WezTerm.app/Contents/Info.plist
[wezfaq]: https://github.com/wezterm/wezterm/blob/5bd1a6af071cb65279e1bd0bd2aa2b455adb0050/docs/faq.md
[alamake]: https://github.com/alacritty/alacritty/blob/407c3980a89f5e938d0bc3facfa2222fe0af2a79/Makefile
[ghosttyproj]: https://github.com/ghostty-org/ghostty/blob/277bf810a6c08c4e8460c2afd7d2d00ce92bfb6d/macos/Ghostty.xcodeproj/project.pbxproj
[ghosttyexec]: https://github.com/ghostty-org/ghostty/blob/277bf810a6c08c4e8460c2afd7d2d00ce92bfb6d/src/termio/Exec.zig
[vscodeshellenv]: https://github.com/microsoft/vscode/blob/cf7f2fc413db5784bb4b103ada8fa7b27cc3fbfb/src/vs/platform/shell/node/shellEnv.ts
[run1]: https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52160997013
[run2]: https://github.com/bRRRITSCOLD/agentdeck/actions/runs/52162464335
[commit1]: https://github.com/bRRRITSCOLD/agentdeck/tree/9a85d17/research/macos-app-bundle
[commit2]: https://github.com/bRRRITSCOLD/agentdeck/tree/84c83ff/research/macos-app-bundle
