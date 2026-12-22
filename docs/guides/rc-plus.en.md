# RC Plus: switching, recovery and updates

[简体中文](rc-plus.md) · [RC Plus releases](https://github.com/zxbdzh/rc-plus/releases) · [Upstream Remote Control](https://github.com/Peteroooooooo/remote-control)

RC Plus is an unofficial fork for Windows x64 and Android arm64. Use the [latest RC Plus release](https://github.com/zxbdzh/rc-plus/releases/latest) under `zxbdzh/rc-plus` and check that the tag is `plus-vX.Y.Z-N`. For the initial installation, use this release page, not an upstream build, a third-party mirror or a debug build. A program cannot establish its own trustworthiness by checking itself.

## Switch an existing Windows service

**Work at the host computer with a local way to sign in.** Expect a brief outage. The service, executable path and data directory stay in place. This does not start a second node with the same ID. The command does not migrate a portable copy without an installed service. For a fresh installation, run RC Plus directly.

1. Keep the original service online. **Do not choose Quit from the tray.** End remote control, pending requests, file transfers and remote terminals. The original service does not report every terminal session. If you have paired devices, keep at least one of them online but idle. Do not change settings or start another update.
2. Download `remote-control.exe` and `latest.json` from the **same RC Plus release** to a separate folder. Do not overwrite the original. The release EXE embeds the matching sign-in component. In a local administrator PowerShell, change to that folder and run only the preflight:

   ```powershell
   .\remote-control.exe takeover .\latest.json
   ```

   Look for `Preflight only` and check the original version, target path, pairing count and relay group count. This check neither closes the lobby nor restarts the service. Stop if the check fails or any value looks wrong.
3. Once you have confirmed the details, run separately in the same terminal:

   ```powershell
   .\remote-control.exe takeover .\latest.json --apply
   ```

   Note the `Protected backup` path. Only after verifying the backup does RC Plus close the old lobby, stop the service, replace the program and restart it. Once the service is ready it compares the device ID, pairings, auto-accept permissions, relays and settings. If paired devices exist, at least one that was online before the switch must come back online within 60 seconds. Temporary LAN devices do not count. With no pairings, only service and profile checks apply.
4. After `RC Plus is running`, reopen the program at its **original path**. Connect from the previously paired device, check that you see the desktop and review the settings. Online status alone does not prove desktop control works. Migration does not enable remote unlock or power actions.

### If the switch fails

- **Preflight:** Check that the original service runs an older official `X.Y.Z` build, a paired device is online if applicable, and the EXE matches the manifest. Do not uninstall the service or regenerate the device identity. Use regular updates for an existing RC Plus installation.
- **Replacement or reconnection:** The updater attempts to restore the original EXE and restart the old service. It does **not** overwrite live data with the backup. Check the running version, ID and connection. `rolled_back` in `update-result.json` in the service data directory indicates binary rollback.
- **Interruption or `rollback failed`:** Stop. Preserve `update-state.json`, the `.update-backup` file beside the executable, and the protected backup. A local administrator should verify the original service path and the path passed to `--key`, preserve the current files, then restore `original.exe.bak` from the matching backup to the original path with the service stopped if necessary. Restore data only if known to be damaged: older files can discard new pairings or reinstate revoked permissions. Restart the original service and verify its version and a real connection before resolving any pending update.

The protected backup in `%ProgramFiles%\Remote Control\before-plus-<timestamp>` holds the original program, device identity and any existing `devices.txt` and `settings.txt`. The backed-up `device.key` corresponds to the actual service key, whose original filename may differ. **Never upload, share or start a second node from this backup.**

<a id="windows-remote-actions"></a>

## Windows: view only and take control

Right-click a saved, online Windows RC Plus PC or open its **···** menu and select **View only**. **Control** still starts a regular control session. For phones, see the [Android guide](android.en.md).

On the top toolbar, select **··· More → Take control**. The host asks for fresh approval unless it lists your PC under **My Devices**. If the host declines or does not approve within 30 seconds, you can still watch. Approval enables only keyboard and mouse input for this connection, not clipboard, file transfer, privacy or power controls. Reconnecting requires a new request. Older hosts do not offer this action.

## Windows: two-pane file manager

1. **On the host**, go to **Settings → File transfer → Shared folder → Choose and share**. Select a local folder, not an entire drive. Sharing is off by default and never enabled by setting a download folder. All devices under the host’s **My Devices** have access. Enable **Auto-accept** only for your own devices: it also grants other remote access privileges.
2. **On another Windows PC**, right-click the saved, online host in the lobby and choose **File manager**. The left pane is local; the right starts at the shared folder. Click a folder to open it, **Up** to go back, or **Choose** to change the local folder.
3. Drag a file across, or select it and click **Upload** or **Download**. The copy goes into the opposite pane’s current folder. Name conflicts create a new copy instead of overwriting. You cannot go above the shared folder or drag entire folders. End any view-only session first, even if you took keyboard and mouse control.
4. To revoke access, select **Stop sharing** on the host. This does not remove files already copied to another PC.

## Windows: shut down, restart and unlock

If A controls B, **B decides what A can do**. The Auto-accept switch for B on A applies to connections from B to A, not the other way around.

- **Shut down and restart:** B must be running the RC Plus background service, allow remote shutdown and restart, and list A under **My Devices**. A needs a session with control permission. Power actions do not require Windows Hello.
- **Where to find them:** On `1.3.6-2`, right-click a saved Windows RC Plus device or open its **···** menu; `1.3.6-1` only offered them under **··· More** in the remote desktop toolbar. Wait for an offline or connecting device to be ready. Selecting an action opens or reuses a session. Verify B's name there before confirming. **No** is the default; select it to check the UI without sending a power request.
- **Remote unlock:** B needs the background service and sign-in component. Enable **Allow Remote Unlock** locally on B with administrator approval and Windows Hello. A Windows controller also needs a working Hello method. This unlocks an existing signed-in session, not the first sign-in after boot. Turning off remote unlock does not require Hello.
- **If the switch turns back off:** The updated settings page keeps the reason below the switch. If no Hello method is available or set up, check **Windows Settings → Accounts → Sign-in options → PIN (Windows Hello)** on the PC reporting the error. If policy disables Hello, contact your administrator. Cancelling administrator approval and cancelling Hello are reported separately.

## Android: keep the old app and pair again

Export the desired keymap share codes first. Install `remote-control.apk` from RC Plus releases on Android 10+ arm64. The separate `com.rc.android.plus` package neither overwrites the old app nor imports private app data. Configure relays, pair again, import the keymaps and test a connection before deciding whether to keep the old app. Future upgrades require the same RC Plus signing identity.

## Routine updates

Check Settings on either client. On Windows, `remote-control.exe update --check` checks without installing. Update the controller before using remote updates, which only target Windows devices already running RC Plus. Updating the original app does not switch channels.

The clients query `ghfast.top`, `gh-proxy.com` and GitHub directly for the manifest. They try downloads in that order using fork release paths only. Windows verifies the signature over the version and EXE digest, not a Windows publisher certificate. Android verifies the APK digest, package name, version and signer against the installed app. Do not bypass a failed check.

## Maintainers: initial release and daily sync

Publishing is off by default. A public fork is not authorization to publish local history, upload signing material, release builds, enable automation or replace an installation.

- Review the commits, history, notes and build scripts before publishing to `zxbdzh/rc-plus` only. Test migration and rollback after failed reconnection in an isolated Windows environment, and installation and updates on Android. Do not use production hosts as migration fixtures.
- With approval, enable GitHub Actions and protect `main` and `plus-v*` tags. GitHub cannot create environments in a fork, so the signing material lives in **repository-level Actions secrets**, not in a protected environment; anyone able to edit workflows or push tags can read them. Set repository variables `RC_PLUS_UPDATE_PUBLIC_KEY` and `RC_PLUS_APK_CERT_SHA256` to the Ed25519 public key and Android certificate SHA-256 respectively (64 lowercase hex characters each). Set secrets `RC_PLUS_UPDATE_SIGNING_KEY`, `RC_PLUS_ANDROID_KEYSTORE_B64`, `RC_PLUS_ANDROID_KEYSTORE_PASSWORD`, `RC_PLUS_ANDROID_KEY_ALIAS` and `RC_PLUS_ANDROID_KEY_PASSWORD`. Keep signing material backed up offline and out of source control, chat and logs.
- Supply a nonempty user-facing section such as `## 1.3.6-1` in `CHANGELOG.md`. `RC_PLUS_RELEASE_ENABLED=true` permits publishing on a new `plus-vX.Y.Z-N` tag pointing to the fork's current `main`. Verify the first release and obtain separate approval before enabling daily sync.

### Daily checks (Herdr hcron, 04:30 local time)

1. Check authorization, schedule, repository, switch, clean workspace and last release. Start only from the last successful release matching `fork/main`. Stop on unpublished changes, incomplete releases or unexpected history.
2. Read upstream `Peteroooooooo/remote-control` `main` without waiting for stable releases. Skip if `origin/main` is already an ancestor of the baseline. Otherwise review the new commits and merge on a separate branch, preserving ancestry. Stop for manual review on conflicts or signing/workflow changes.
3. Increment the revision on the latest upstream release (`1.3.6-1` → `1.3.6-2`, then `1.3.7-1` when upstream advances). Use 1–999 and never reuse tags. Preserve Windows unlock and power permissions, Android hold/drag, keyboard paging, direct typing, game mappings, fork-only updates, signing, migration and rollback.
4. Update the notes. From the repository root, follow local resource rules to run `node .github/scripts/test-plus-release.mjs`, Windows update and compatibility tests (filters in [release.yml](../../.github/workflows/release.yml)), and Android update and affected keyboard, gesture and mapping tests. Run `git diff --check`. Stop on missing or failing checks. Recheck the remote baseline.
5. Only within the approved scope, push the fork's `main`, then the new tag, without force. Actions builds both clients and signs the APK and Windows update manifest. Check the workflow, tag, `remote-control.exe`, `rc_logon.dll`, `remote-control.apk`, `latest.json`, versions, digests, mirror URLs and direct download. On failure, timeout or uncertainty, report and investigate before retrying. The scheduled job does not install clients.
