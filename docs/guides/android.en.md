# Android Controller Guide

<p><a href="android.md">简体中文</a> · <strong>English</strong></p>

Control a Windows, macOS, or Linux computer from an Android phone or tablet (automatically switches to Mac keymaps and shortcuts when connected to a Mac). The phone is controller-only and cannot be controlled.

- Install `remote-control.apk` from [RC Plus Releases](https://github.com/zxbdzh/rc-plus/releases) on Android 10+ arm64. RC Plus uses a separate package. Keep the old app, export your keymaps, then pair again and import them. See [Switching and Updates](rc-plus.en.md).
- Update: gear icon (top right) → **Check for Updates**. The app only checks when you tap it and never shows prompts on its own. Some systems (e.g. ColorOS) show risk warnings and ask for the lock-screen password during install; that is system behavior.
- Appearance & Language: gear icon → **Appearance & Language** supports **System / Light / Dark** themes and **System / 中文 / English** UI.

> [!IMPORTANT]
> **Compatibility**: RC Plus distributes the Android controller and Windows desktop app. For other platforms and relay packages, see upstream. Check both endpoints and any self-hosted relay before a major upgrade; different versions may not be compatible.

---

## 1. Connecting

- **Same LAN**: PCs appear under **Available PCs** automatically. Tap one to connect; the PC asks for permission.
- **Across networks (paste or QR scan)**: on the PC, click **Copy Connection Code** or the split QR button to display a QR code / copy a share image. On the phone tap **+** to paste an `rc1…` code, or **scan the QR code offline (`zxing-cpp`, no Google Play Services required) / pick a QR image from your gallery** (long-press **+** to open the scanner directly).
- **Self-hosted relay**: tap **+** and paste or scan an `rcr1…` relay code to join the relay group; connecting to a new PC still requires a connection code or LAN discovery plus approval. With multiple relays configured, the app automatically picks the best one by RTT and loss; you can also choose an optional **Primary Relay** in Settings (automatically fails over if the primary degrades and switches back after 30 s stable; combining a primary relay with **Relay only** pins traffic to that relay for testing).
- **Cancel while waiting**: pressing Back once while waiting for approval on the PC cancels immediately and dismisses the prompt on the PC.
- **Remember**: tap **Remember** on a device card; once the PC agrees, both sides keep each other. From then on, tap to connect whenever the PC is online (also with the lobby window closed, if the background service is installed). The `···` button on a card re-checks the connection or forgets the device.
- **View only**: open the online PC’s **···** menu and choose **View only**. With a supported Windows RC Plus host, tap **View only · Take control** in the preview or full screen. The host asks again unless it lists you under **My Devices**. A denial or timeout keeps the stream view-only. Reconnecting clears keyboard and mouse access. This does not enable clipboard or system settings.
- **Device name**: gear → **Device Name**. This is the name the PC shows for this phone; leave it empty to use the phone model.

## 2. After connecting

You land on the PC's home page (**Liquid Glass PC Hub**): the top bar shows the PC name, connection route & latency (`Direct / Relay · ms`), and a multi-display switcher (with a `+` button to add a virtual display), with a live desktop preview, running window cards, and a macOS-style app Dock below.

- Tap the preview to view the current stream full screen. A regular control session lets you interact with the desktop.
- Tap a window card or Dock app icon once to bring it to the front in the preview; tap it again (or double-tap) to open it full screen.
- **Stream this window**: in a regular Windows control session, tap a non-minimized window card once, then **Stream this window** at the top left of the preview. This replaces the desktop connection with a view-only stream of that window. Simply bringing a window to the front still shows the whole desktop. If the window closes, is minimized or cannot be captured, the stream never switches to the desktop. Exit and reconnect normally to control the PC.
- The system back gesture returns from full screen to the home page. On the home page, back once more shows a hint; swipe again to disconnect and return to the PC list.
- **Background keep-alive**: while connected, a foreground notification (with a **Disconnect** action when expanded) keeps the session alive when you switch to another app while the PC pauses video. Returning within 3 minutes resumes immediately without reconnecting; staying away for more than 3 minutes disconnects cleanly. On the device list there is no notification and no background redialing.

<p align="center">
  <img src="../images/android-hub-en.png" width="760" alt="Android PC Hub" />
</p>

## 3. Floating full-screen capsule

Long-press and drag the capsule to dock it along screen edges; tap to expand quick controls:

| Button | Action |
|---|---|
| ← | Back to the PC Hub |
| Trackpad / Touch | Switch between Trackpad mode and Direct-touch mode (below) |
| `1.0×` | Current zoom; appears when zoomed, tap to reset |
| ⌨ | Toggle the floating keyboard & shortcut bar without forcing the phone IME open (draft input / `Aa` direct typing / full PC keyboard) |
| ⟳ | Rotate between landscape and portrait |
| 🎮 | Toggle the on-screen virtual gamepad (layout & haptics configurable in Control Center) |
| `…` | Control Center: connection stats, quality, Displays & **Privacy Screen** (**My Devices** only, with auto-enable on connect), audio, keyboard customizer, gamepad settings, and **User Guide** |

Check **… → Picture & Connection → Color & Data** for the actual stream format. The Hub uses 4:2:0. In full screen, 4:4:4 is available only if the phone decodes an HEVC 4:4:4 test frame and the PC encoder supports it. A decoding failure switches the stream back to 4:2:0. Unavailable controls are hidden while watching or streaming a single window.

## 4. Trackpad mode

The phone screen works like a laptop trackpad and moves a mouse cursor. Best for precise clicks and dragging windows.

| Gesture | Result |
|---|---|
| One-finger slide | Move the cursor (stops immediately on lift, no inertial glide) |
| One-finger tap | Left click |
| Double-tap and lift (two quick taps) | Left double-click (e.g. maximize a title bar, open a file) |
| Tap, then immediately press and drag | Left-button drag (move windows, drag files, select regions — without triggering a double-click) |
| One-finger hold (after the buzz) | Hold the left button: move to drag or select, lift to release (hold in place and lift = one left click) |
| Two-finger tap | Right click |
| Two-finger parallel slide (vertical / horizontal, even when zoomed) | Scroll the PC page (with smooth inertial fling) |
| Two-finger spread / pinch | Zoom the local canvas (with subtle viewport framing while zooming) |
| Three-finger tap | Show / hide the floating keyboard bar |

- **Bottom-right scroll wheel**: a hollow click-wheel ring handles one-handed vertical and horizontal scrolling—tap for one notch, hold for continuous scroll—without conflicting with two-finger zoom.
- **Bottom-left pan wheel (when zoomed in)**: pushing it pans the zoomed viewport while the cursor stays anchored on screen, making small buttons easy to hit.

## 5. Direct-touch mode

Your finger lands exactly where it touches on the PC screen, with **one consistent rule at every zoom level**: **tap to click, swipe to pan the canvas, hold until it buzzes — the left button stays held, drag away to select/drag.**

| Gesture | Result |
|---|---|
| One-finger tap | Immediate left click at finger position (0 ms delay; rapid taps = native double-click) |
| One-finger direct swipe | Pan the zoomed canvas (at 1.0× zoom it sends no mouse events so it never accidentally drags desktop items) |
| One-finger hold until buzz | Left button held at the initial touch point: move to drag / select text, auto-pans near screen edges, releases on lift (hold in place and lift = one left click) |
| Two-finger tap | Right click at the midpoint of both fingers |
| Two-finger parallel slide (vertical / horizontal, even when zoomed) | Scroll the PC page (aligned to the window at the two-finger midpoint, with smooth inertial fling) |
| Two-finger spread / pinch | Zoom the local canvas |
| Three-finger tap | Show / hide the floating keyboard bar |

When zoomed in, the **bottom-left pan wheel** also appears (pans the viewport only, without moving the PC mouse); the **bottom-right scroll wheel** handles one-handed scrolling (aligned to your last tap region). Styluses work, including the eraser end.

## 6. What the circles mean

Visual rings under your finger show what the PC received:

| Indicator | Meaning |
|---|---|
| White ripple | Left click |
| Yellow progress ring / hollow ring | Long-press armed (after the buzz the left button is held; move to drag) |
| Yellow ripple | Right click |
| Blue ring (with reticle above) | Direct-mode left-button drag / text selection active |

## 7. Floating keyboard and shortcuts

Tap ⌨ on the capsule or tap with three fingers to open the draggable floating keyboard & shortcut bar (remembers separate portrait/landscape positions). The system IME comes up with it and what you type lands on the PC right away:

- **Direct typing by default**: compose Chinese/voice text with your phone IME and every committed word goes straight to the PC, with no draft box in between; tap `Aa` to put the IME away and keep only the shortcut bar.
- **Draft box (fallback)**: tap the input box on the bar to compose a multiline draft and send it with **Send** or `↵` — handy for long text you want to edit before sending.
- **Full PC keyboard**: big keys on two pages — page 1 is digits, letters, backspace, space and Enter; page 2 holds `Esc`, `Tab`, F1–F12, symbols, arrows, `Home` / `End` / `Ins` / `Del` / `PgUp` / `PgDn`. Swipe left/right on the keyboard or tap the dots at the bottom to switch pages.
- **Customizable shortcuts & width**: in Control Center → **Customize Keyboard Shortcuts**, long-press to reorder keys and adjust landscape bar width.
- **`Ctrl` / `Alt` / `Shift` / `Win`**: always on the first row of the PC keyboard, on both pages. Tap once (light blue) to apply to the next key only, e.g. `Ctrl` then `C`. Double-tap (solid blue) to keep it held; tap again to release.

## 8. External mouse and Xbox gamepad

- **Bluetooth / USB mouse**: plug in or pair to control the remote PC directly (native pointer capture may vary on some OEM ROMs).
- **Bluetooth / wired & virtual gamepad**: supports up to 4 Xbox 360 gamepad slots with rumble feedback (installs ViGEmBus on the Windows host on demand). Without a physical controller, tap the gamepad button on the capsule to toggle the customizable on-screen virtual gamepad, with layout/size/haptics controls and local try-out mode in Control Center.

## 9. Virtual KBM and profile migration

Open **Virtual KBM** in the full-screen Control Center. In the upstream app, select a profile and tap **Copy Share Code**. In RC Plus, tap **Import Share Code**. Repeat for each profile. Share codes carry keymaps, not device pairings or relay settings.

- **Look around while holding the right button**: add **Right-Click Mode** to the layout. Choose **FPS Look** or **MMO RMB Drag** for the blank area. Hold the mode key and drag a second finger across the blank area. **Passthrough** leaves blank-area touches alone.
- **Tune aiming speed separately**: select **RMB Look Orb** or **Fire + Aim** in the editor. Set its sensitivity to 0.3–3 times the profile sensitivity without affecting other controls.
- **Bind extra buttons**: pick a numpad key or mouse side button, save the layout and check the binding in the target app.

Virtual KBM simulates input. Avoid it in games that prohibit simulated input, key combinations or rapid fire, as these can trigger anti-cheat penalties.
