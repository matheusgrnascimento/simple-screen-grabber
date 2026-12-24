# Simple Screen Grabber

Simple native Windows app for screenshots and screen recordings: press a shortcut, select an area, annotate it, then save it as PNG or copy it, or record it as a video with the sound of the computer. It stays in the tray, uses almost no resources while idle and never uploads anything. The project is written in Rust and talks to Windows directly (Win32, Direct2D, DirectWrite, WIC, Media Foundation) through the `windows` crate, without a UI framework.

## Features

- **Ctrl+Alt+S** (configurable) dims the screen at once and freezes every monitor in a selection overlay;
- drag to select an area, or **Ctrl+A** for the whole monitor (again: every monitor): both corner pixels are included, and the size shows in pixels. Move the selection by dragging inside it or with the arrow keys (Shift: 10 px), resize it with Windows 11 style handles;
- pixel-exact output: the app is per-monitor DPI aware (PerMonitorV2), so nothing is ever scaled, also for selections across monitors with different scales. Without annotations the PNG holds the captured pixels unchanged;
- annotations: arrow, rectangle, line and pen, in 8 colors (blue by default), with the stroke width on the mouse wheel (the brush outline follows the mouse), Shift for 45 degree lines and squares, and undo/redo. They are vectors, drawn again at native resolution for the output with the same code as the overlay;
- **Ctrl+S** saves a lossless PNG to the Windows Screenshots folder (`Pictures\Screenshots`, or a folder of your choice) as `2026-11-25_14-32-10.png`, without ever replacing a file, and a notification opens it in File Explorer;
- **Ctrl+C**, **Enter** or a double-click copies it: the clipboard announces a bitmap and a PNG, and makes them only when an app pastes;
- **Ctrl+R** records the selection as an MP4 video with the sound that the computer plays, and the shortcut pauses it (see [Recording](#recording));
- with nothing selected, saving, copying or recording takes the monitor under the mouse;
- Windows 11 look: toolbars, color flyout, size label and tooltips in Acrylic made from the frozen screen, elevation shadows, Segoe UI Variable and Segoe Fluent Icons (Segoe MDL2 Assets on Windows 10), the accent color, and the light/dark theme, high contrast, transparency and animation settings of Windows, followed live;
- tray icon with Capture, Open screenshots folder, Settings, Start with Windows and Exit; the tray menu follows the dark theme;
- a settings window (shortcut, screenshots folder, default color and stroke width, include the mouse pointer, Start with Windows), saved to a `config.toml` file that can also be edited by hand;
- a portable mode, an MSI installer, and a `--bench` mode that measures the app on your machine.

## Shortcuts

In the overlay:

| Key | Action |
|---|---|
| drag | select an area; inside it, move it; on a handle, resize it |
| `Ctrl+A` | select the whole monitor under the mouse; again: every monitor |
| `A` / `R` / `L` / `P` | arrow, rectangle, line, pen (again: back to selecting) |
| `1` to `8` | color |
| mouse wheel, `[` / `]` | thinner / thicker stroke |
| Shift while drawing | lines and arrows at 45 degree steps, squares |
| `Ctrl+Z` / `Ctrl+Y` (or `Ctrl+Shift+Z`) | undo / redo |
| `←` `→` `↑` `↓` | move the selection by 1 px (Shift: 10 px) |
| `Ctrl+C`, `Enter`, double-click | copy and close |
| `Ctrl+S` | save and close |
| `Ctrl+R` | record a video of the selection (without annotations) |
| `Esc` | close the color flyout, or cancel |

While a recording is paused:

| Key | Action |
|---|---|
| the capture shortcut, `Space`, `Esc` | continue |
| `Enter`, `Ctrl+S` | save the video |
| `Delete`, twice | discard the video |

Every toolbar button has a tooltip with its shortcut. Launching the app again while it runs, or clicking the tray icon, does the same as the shortcut.

When another window takes the focus, the overlay closes, unless it has annotations: then it waits behind that window until you click it or press the shortcut again.

## Recording

Select an area and press **Ctrl+R**, or the record button. The overlay closes and a thin red line, which is not in the video, stays around the area. Press the capture shortcut to pause: a bar offers to continue, save or discard. The tray icon shows the recording too, and its menu can stop and save it.

- The video is an MP4 (H.264 and AAC) in the screenshots folder, named like the screenshots, with the pixels of the screen (no scaling), the mouse pointer, and what the computer plays, never the microphone.
- The encoder of the graphics card does the work, at a constant quality that keeps text sharp: a still screen takes almost nothing besides the sound (1.4 MB a minute). The frame rate is close to 60 and divides the refresh rate of the monitor, so motion is even: 60 at 60, 120 or 240 Hz, 72 at 144 Hz, 55 at 165 Hz. Without such an encoder, the processor encodes at about 30.
- It covers one monitor: of a selection across several, the part on the monitor with most of it. Sides over 4096 pixels are recorded as H.265 (HEVC).
- Annotations are not part of a video: undo them to record.
- The file can be played at any time (`….partial.mp4` until it is saved). If the app stops, or the monitor is disconnected or changes its resolution, what was recorded is kept; if it is killed, all but about the last second.
- The computer does not go to sleep or turn the screen off by itself while it records.
- The recording runs in a second process, only while it lasts, so the app stays as small as before.
- The N editions of Windows need the Media Feature Pack (an optional feature of Windows) to record; the rest of the app works without it.
- Windows 10 shows its own yellow border around the monitor; before version 2004, the red line is not shown.

## Settings

**Settings...** in the tray menu (or `"Simple Screen Grabber.exe" --settings`) opens the settings window. To change the shortcut, click it and press the new keys (Esc cancels); a shortcut owned by another app is refused, and the window warns when the shortcut takes a key that other apps need for typing. Every change applies at once and is written to `config.toml`, rewriting only that setting's line, so comments stay.

**Edit the settings file**, at the bottom of the window, opens `config.toml`, writing it from a commented template the first time. It lives in `%APPDATA%\simple-screen-grabber`, or next to the executable in portable mode. Changes made by hand apply when the file is saved; invalid values keep the defaults and a notification names the line.

| Setting | Default | |
|---|---|---|
| `hotkey` | `"Ctrl+Alt+S"` | Optional modifiers `Ctrl`, `Alt`, `Shift`, `Win` and one key: a letter, digit, `F1`-`F24`, arrows, `Enter`, `Tab`, `Space`, `PrintScreen`, `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Pause`, `ScrollLock`, numpad keys (`Num0`-`Num9`, `NumMultiply` or `*`, `NumAdd`, `NumSubtract`, `NumDivide`, `NumDecimal`), punctuation (`;` `=` `,` `-` `.` `/` `` ` `` `[` `\` `]` `'`) or `0xNN` for a virtual-key code. In double quotes, `\` is written twice: `"Ctrl+\\"`. A key without modifiers stops typing that key in every app |
| `save_folder` | `''` | Where screenshots and videos go. Empty: the Windows Screenshots folder. Use single quotes for paths (`'D:\Shots'`); `%VARIABLES%` expand and relative paths start at the settings folder |
| `color` | `"blue"` | `red`, `orange`, `yellow`, `green`, `blue`, `purple`, `black` or `white` |
| `stroke_width` | `3` | 1 to 20 pixels at 100% display scale |
| `include_cursor` | `false` | `true` draws the mouse pointer on the capture (videos always show it) |

**Portable mode**: with a file named `portable` next to `Simple Screen Grabber.exe`, the settings stay in that folder and nothing is written anywhere else (Start with Windows is then not available).

`SIMPLE_SCREEN_GRABBER_THEME` set to `light` or `dark` forces a theme, to check both without changing Windows.

## Requirements

- Windows 10 (1903 or later; 2004 or later for the instant dimming) or Windows 11, x64;
- to build: stable Rust with the MSVC toolchain (Visual Studio Build Tools);
- for the installer: [WiX Toolset 5](https://wixtoolset.org) with the UI and Util extensions.

## Build

```powershell
cargo build --release
```

`target\release\simple-screen-grabber.exe` is the whole app (about 645 KB): the C runtime is linked statically (`.cargo\config.toml`) and `build.rs` embeds the manifest (PerMonitorV2, segment heap), the icon and the version information without extra tools.

### Icon

The icon is a blue rounded square (the gradient of Simple RTSP Viewer and Simple Clip Trimmer) with a white dashed selection and red corner handles. `tools\genicon` draws every size of `assets\icon.ico` from code with 8x8 supersampling, with a solid, pixel-aligned border at 24 px and below:

```powershell
cargo run -p genicon
```

### Installer and portable package

```powershell
dotnet tool install --global wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2
wix extension add -g WixToolset.Util.wixext/5.0.2
powershell -ExecutionPolicy Bypass -File .\installer\build-installer.ps1
```

This builds in `dist\`:

- `SimpleScreenGrabber-<version>-x64.msi`: installs for all users to `Program Files\Simple Screen Grabber` by default (the Advanced button of the first page switches to the current user only, `%LocalAppData%\Programs\Simple Screen Grabber`, without an administrator prompt), with a Start menu shortcut, upgrades in place, closes the running app before replacing it, and offers to open it at the end. Start with Windows is on by default (`START_WITH_WINDOWS=0` turns it off in a silent install), stays off on upgrade if you turned it off, and is removed on uninstall;
- `SimpleScreenGrabber-<version>-portable.zip`: the executable, the license and the `portable` marker.

## How it works

- The capture overlay, its Direct2D device and swap chain are created at startup and kept hidden and cloaked. The shortcut first shows a translucent window that dims the screen at once (excluded from capture with `WDA_EXCLUDEFROMCAPTURE`), copies the virtual screen with GDI, uploads it once, draws the first frame while the overlay is still cloaked, then shows it over the dimming.
- Direct2D runs on WARP, the Direct3D software rasterizer of Windows: a hardware device took 240 ms and 52 MB that the GPU driver keeps even after release, for frames that WARP draws in about 2 ms.
- Frames are drawn only on input. Closing the overlay frees the capture, the swap chain buffers and the Direct2D caches, and trims the working set.
- The message loop sleeps in the kernel until a message arrives or the settings folder changes: nothing polls.
- A recording is another process of the same executable (`--record`, started by the app). Windows.Graphics.Capture gives the frames of the monitor as textures, the graphics card cuts and converts them, and Media Foundation encodes them, so no pixel passes through the processor. The sound comes from the output device (WASAPI loopback). The graphics driver and the encoder take about 100 to 150 MB, which are gone when the process exits.

## Benchmark

```powershell
.\target\release\simple-screen-grabber.exe --bench | Out-Host
```

It opens the real overlay several times (the screen dims briefly), draws frames, exports and encodes a PNG in memory (nothing is written to disk) and prints the timings and the memory. On a 3440x1440 desktop:

| | |
|---|---|
| Shortcut to the screen dimming | 7.6 ms |
| Shortcut to the frozen overlay | 55 ms (60 ms right after the working set was trimmed); the GDI copy of the screen is 30-40 ms of it |
| Drawing a frame | 2.0 ms |
| Copying a 2136x936 selection / drawing it with annotations | 5 ms / 4 ms |
| PNG encoding of it (on a worker thread) | 41 ms |
| Idle memory (working set / private) | 0.2 MB / 3.3 MB (27.7 MB private after the first capture: caches of the software rasterizer) |
| CPU while idle | 0 |

## Tests

```powershell
cargo test
```

The tests cover the selection geometry, the toolbar layout and hit testing, the annotation model and undo, the hotkey and settings parsers, file naming, the clipboard bitmap, saving (lossless round trip, no overwriting, no leftover temporary file), the export (pixels away from annotations unchanged) and the overlay driven by real mouse and keyboard messages. A preview test draws the overlay over a synthetic screen into PNG files, to check the look:

```powershell
$env:SIMPLE_SCREEN_GRABBER_PREVIEW = "C:\some\folder"
cargo test render_previews -- --ignored
```

## License

MIT. See [LICENSE](LICENSE).
