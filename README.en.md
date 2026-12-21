<div align="center">
  <img src="apps/remote-control/assets/icon.svg" width="72" alt="RC Plus" />
  <h1>RC Plus</h1>
  <p><strong>Control your Windows desktop from an Android phone, a tablet, or another Windows PC.</strong></p>
  <p><a href="README.md">简体中文</a> · <strong>English</strong></p>
  <p><a href="https://github.com/zxbdzh/rc-plus/releases/latest"><strong>Download RC Plus</strong></a> · <a href="docs/guides/rc-plus.en.md">Switch from upstream</a> · <a href="docs/guides/android.en.md">Android guide</a> · <a href="CHANGELOG.md">Changelog (中文)</a></p>
</div>

RC Plus is an **unofficial fork** of [Remote Control](https://github.com/Peteroooooooo/remote-control). No account is required. It keeps remote desktop, two-way file transfer, clipboard sync, virtual displays, privacy screens and remote terminals. The main changes are easier dragging, typing and game controls on Android, plus options for locked Windows PCs.

## Download and install

Choose a file below or open **Assets** on the [latest release](https://github.com/zxbdzh/rc-plus/releases/latest). For an older version, use [all releases](https://github.com/zxbdzh/rc-plus/releases) and look for a `plus-v` tag. **Source code** archives are not installers.

| Your device | Download | Next step |
| --- | --- | --- |
| Windows 10 / 11 x64, new installation | [`remote-control.exe`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.exe) | Keep it in a permanent folder and double-click it. Windows can host or control a session. |
| Windows with the upstream service installed | [`remote-control.exe`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.exe) and [`latest.json`](https://github.com/zxbdzh/rc-plus/releases/latest/download/latest.json) from the same release | Save both in a **separate folder**. At the host PC, follow the [switching and recovery guide](docs/guides/rc-plus.en.md) to run the preflight check. |
| Android 10 or later, arm64 | [`remote-control.apk`](https://github.com/zxbdzh/rc-plus/releases/latest/download/remote-control.apk) | Controller only. Keep the upstream app installed, pair again and import keymaps using share codes. |

> [!IMPORTANT]
> **If you have the upstream service, do not overwrite its EXE or quit from the tray.** End remote sessions, transfers and remote terminals. If you have paired devices, keep at least one online. RC Plus backs up the original installation before switching, then checks the device ID, pairings, relays and settings. If reconnection fails, it attempts to restore the original program. The release EXE includes the sign-in component; you do not need to install `rc_logon.dll` separately.

## Connect for the first time

1. Open RC Plus on the host PC. On the same local network, select it under **Available PCs** on your phone.
2. Across networks, display the QR code or copy the connection code on the host. Tap **+** on Android to scan or paste it. On a second Windows PC, paste it in the lobby with `Ctrl+V`.
3. Check the requesting device on the host before accepting. Allow unattended connections only from devices you trust.

RC Plus tries a direct connection first. Public discovery servers do not relay desktop sessions. If the connection fails, check network diagnostics in Settings, then consider a [self-hosted relay](docs/guides/home-relay.en.md). GitHub download mirrors only serve updates, not desktop traffic.

## Android controls

| Task | Gesture or setting |
| --- | --- |
| Drag a file or select text | In touchpad or direct touch mode, press and hold with one finger. Move after the vibration and lift to release the left button. |
| Right-click | Tap with two fingers. A one-finger hold no longer sends a right-click. |
| Type on the PC | Tap with three fingers or use the floating keyboard button. Committing a word on the phone sends it to the PC. Tap the text field to draft longer messages first. |
| Use `F5`, arrow keys or shortcuts | Swipe across the PC keyboard or tap the dots. Letters and digits are on page one, function keys and symbols on page two. Both pages have `Ctrl`, `Shift`, `Alt` and `Win`. |
| Customize game controls | In Virtual KBM, add Right-Click Mode, set separate sensitivities for RMB Look Orb and Fire + Aim, or bind numpad keys and mouse side buttons. |

<details>
<summary>View example gamepad and virtual keyboard/mouse layouts</summary>

<p align="center">
  <img src="docs/images/android-gamepad.png" width="376" alt="Android on-screen gamepad layout" />
  <img src="docs/images/android-kbm.png" width="376" alt="Android virtual keyboard and mouse layout" />
</p>

These layouts are shown in upstream screenshots. See the [Android guide](docs/guides/android.en.md) for touch controls, typing, gamepads and keymap sharing.

</details>

## Windows lock screen and power

On the host PC, go to **Settings → Background Service → Install** and approve the administrator prompt. Both options below are off by default. Switching to RC Plus does not turn them on.

- **Allow Remote Shutdown and Restart**: enable this on the host and check that it lists the controller under **My Devices**. On Windows `1.3.6-2`, pick either action from the device's right-click or **···** menu; `1.3.6-1` only offered them under **··· More** in the remote desktop toolbar. Connect first, then verify the PC name before confirming. RC Plus cannot turn a PC back on remotely.
- **Allow Remote Unlock**: enabling this on the host requires administrator approval. The updated Windows source supports Windows Hello or the local Windows account password both when enabling and requesting unlock, subject to system policy. Only signed-in, locked sessions can be unlocked.
  - **Unlock on connect (updated source, off by default)** On Android or Windows, open **··· → Windows unlock** on a saved PC to preset its password even while offline. Confirm the account and unlock successfully once to activate it. Use only on a controller you keep secure. [Set up or forget a password](docs/guides/rc-plus.en.md#windows-auto-unlock)
  - The Remote Control sign-in option is only available while the locked account has a valid request. Its presence does not mean Windows has approved the sign-in.
- **Android controller (1.3.6-6 and newer)** In full screen, open **More → Security & Privacy** to reopen a cancelled unlock prompt while the invitation is valid. Check the PC name before confirming shutdown or restart. A receipt only indicates that the PC has started processing the request.

These permissions are independent. **Auto-accept** on the controller governs incoming connections, not outgoing ones. See [where to find these actions and check permissions](docs/guides/rc-plus.en.md#windows-remote-actions).

## Updates and compatibility

Check for updates manually in RC Plus settings. For example, `1.3.6-2` is the second revision based on upstream `1.3.6`. Downloads try `ghfast.top`, then `gh-proxy.com`, then GitHub directly. All three point to `zxbdzh/rc-plus`, never to upstream packages.

Windows verifies a signature over the version and EXE digest. This is not a Windows publisher certificate. Android checks the APK digest, package name, version and signer. Stop if verification fails.

This repository only distributes Windows x64 and Android arm64 builds. For other platforms, see the [upstream project](https://github.com/Peteroooooooo/remote-control). Different client and relay versions may be incompatible. Only one controller can connect at a time. Windows ARM64, browser access and controlling a phone are not supported.

## More guides

- [Switching, recovery and updates](docs/guides/rc-plus.en.md) · [Windows deployment and fleet management (中文)](docs/guides/remote-deploy.md)
- [Home relay setup](docs/guides/home-relay.en.md) · [rc-relay configuration and TLS](apps/rc-relay/README.en.md)
- Install the companion skill under **Settings → AI Integration**. Grant access only to trusted devices. Use `remote-control.exe set ai-admin off` to disable elevation for remote commands.

<details>
<summary>Common Windows commands (PowerShell)</summary>

Run from the program folder. Replace <code>laptop</code> with the name of your authorized device.

```powershell
.\remote-control.exe devices
.\remote-control.exe view laptop
.\remote-control.exe shell laptop
.\remote-control.exe cp .\src laptop:Desktop --exclude target
.\remote-control.exe doctor
.\remote-control.exe update --check
.\remote-control.exe --help
```

</details>

## License and credits

Thanks to [Peteroooooooo/remote-control](https://github.com/Peteroooooooo/remote-control) and its contributors. RC Plus is independently distributed under [AGPL-3.0](LICENSE). Upstream signing, approval and support policies do not apply to this fork.
