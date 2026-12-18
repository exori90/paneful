# Paneful

Save where your apps are on every screen as a preset, and put them all back in one click.
Arrange your windows across your monitors the way you like them for coding, streaming or
a meeting, save that, and later Paneful moves each window back to its screen and its place.
Apps in a preset that aren't open are started first. For Windows 10 and 11.

![The Presets page: a card for each preset with a drawing of where its apps go](docs/images/presets.png)

- **Save current setup:** every open window, its screen and its place, and the tabs of each
  browser window, under a name you choose. Apply it later.
- **Browsers:** each Chrome, Edge, Brave, Vivaldi, Opera or Firefox window keeps its own tabs.
  A window that isn't open any more is opened again with its tabs, and open browser windows
  go back to their own place, found by the tab they show.
- **Editor:** pick the screen for each app, snap it to a half, third or quarter, or type an
  exact position. Choose whether it shows maximized, and what to start when it isn't open.
- **Hotkeys:** give a preset keys like `Ctrl+Alt+1` and apply it from any program.
- **When Windows starts:** apply a preset of your choice once you've signed in, after a
  short wait for your other startup apps.
- **Tray icon:** with *Run in the background* on, Paneful sits next to the clock with your
  presets in its menu. It starts with Windows; turning the setting off stops it.
- **Screens:** your monitors as Windows arranges them, with the windows open on them now.
- **From the command line:** `paneful apply "Coding"` puts a preset in place without the
  window, for a desktop shortcut or a hotkey tool.

![Editing a preset: the screen, place and start command of each app](docs/images/editor.png)

## How it finds screens and windows

- Positions are saved as parts of a screen (left half, the top 60 %), not as pixels, so a
  preset still fits after you change a resolution or scaling.
- Each app remembers its screen by Windows' name for it (`\\.\DISPLAY2`) and by its place
  from left to right. When that screen isn't connected, the app goes to the main screen.
- An app is found by its program (`chrome.exe`). When a preset has two windows of the same
  program, they take the open windows in turn. *Window title has* picks a window by its
  title instead.

## Browser tabs

Paneful reads the tabs from the browser's own session file, the one it uses to restore
your tabs after a restart: `Sessions\Session_*` in a Chromium profile and
`sessionstore-backups\recovery.jsonlz4` in a Firefox profile. It only reads them. A
browser writes that file a few seconds after a change, so a tab opened just before saving
may be missing. You can add or remove tabs in the editor.

When a preset is applied, browser windows that are open keep their tabs and are only
moved. Only a window that has to be opened gets the saved tabs.

## Use

```
paneful                      open the window
paneful capture "Coding"     save your current setup as a preset
paneful apply "Coding"       put them back (--no-launch, --dry-run)
paneful list                 the saved presets
paneful monitors             the connected screens
paneful windows              the windows Paneful can move
paneful --demo               try the window with made-up screens and apps
paneful --background         the tray icon, for hotkeys (what Windows starts)
```

Presets are kept in `%APPDATA%\paneful\presets.toml`, a plain text file you can edit by hand.

## Install

Run `paneful-setup-<version>.exe`. It installs in `Program Files\Paneful` and adds
Paneful to the Start menu. It asks for administrator rights once, because Windows lets a
program move the windows of apps that run as administrator (Task Manager, some games)
only when it is signed and installed there. Paneful itself still runs as you. Leave the box ticked to run it in the background and start it
with Windows, for hotkeys and a preset at startup; you can change that in its settings
later. Uninstall it in Windows' Settings; your presets stay.

### Browser tabs

Chrome, Edge and Brave lock their list of open tabs while they run. To let Paneful save
the tabs of each window, load the Paneful extension once: open `chrome://extensions`
(`edge://extensions` in Edge), turn on *Developer mode*, choose *Load unpacked* and pick
`C:\Program Files\Paneful\chrome-extension`. It hands the open windows and tabs to a small
helper, `paneful-tabs.exe`, which keeps them in `%LOCALAPPDATA%\paneful\tabs`. Nothing
leaves your PC. Firefox needs no extension.

## Build

```
cargo build --release
tools\Publish.ps1             the signed installer, in target\dist (needs the Windows SDK,
                              Inno Setup 6 and SimplySign Desktop connected)
```

`target\release\paneful.exe` is the whole app. Keep it where it is once you turn on
*Run in the background*: Windows starts it from that place. It also builds and runs on Linux, where
only `--demo` does anything so far.

## Not yet

- Apps from the Microsoft Store show their windows through `ApplicationFrameHost.exe`, so
  they can't be told apart or started yet and are left out.
- Windows of programs that run as administrator can only be moved when Paneful runs as
  administrator too.
