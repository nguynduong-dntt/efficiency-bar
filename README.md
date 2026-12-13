# Efficiency Bar

A small, animated status pill for Windows 11, written in Rust. It floats at the
top of your screen (or sits in the taskbar), stretches open to show what's
happening, and shrinks back when it's done.

Inspired by the iPhone's Dynamic Island and Samsung's Now Bar. Efficiency Bar is an independent project and
is not affiliated with or endorsed by Apple or Samsung.

## What it shows

- **Now playing**: title, artist and cover art from any app that reports media
  to Windows (Spotify, browsers, YouTube…), with play/pause, next and previous.
  Browser media without cover art (a Facebook video) shows the site's icon.
- **Notifications** from your apps and browsers. Browser notifications show
  the icon of the site that sent them (Facebook, Gmail…), other apps show
  their own icon. Click one to open the app, or dismiss it.
- **Volume and battery** changes, as a quick heads-up.
- **Alarm, Timer and Stopwatch**, built in. Alarms are saved and can repeat.
- **Date and time** while nothing else is going on.

## Make it yours

Open **Settings** from the tray icon (or run `island --settings`):

- **Theme**: Opaque, Blur, Clear or Accent, in Light, Dark or Auto mode. Blur
  opacity from 0 to 100%. Accent uses a color you pick (presets, a color
  picker or a HEX code).
- **Corners** and an optional border.
- **Position**: top or bottom of the screen (left, center or right), or **docked in the
  taskbar** (auto, left, center or right). It slides smoothly between spots.
- **Monitor**: the primary one, or follow the active window.
- **Behavior**: hide in full-screen apps (with exceptions you choose), show the
  clock, start with Windows.

Every setting lives in `%APPDATA%\island\config.toml`. You can edit that file
by hand too (tray → *Open settings file*); Efficiency Bar applies changes as soon as you
save.

### Shortcuts

| Keys | Does |
| --- | --- |
| Ctrl+Alt+P | Next position |
| Ctrl+Alt+T | Next theme |
| Ctrl+Alt+B | Dock in / undock from the taskbar |

## Install

Requires Windows 11 or Windows 10 (version 2004 or later), 64-bit. No admin
rights needed.

**No more "Windows protected your PC".** Since 0.1.1, both install routes
below avoid Windows' blue SmartScreen box. Efficiency Bar isn't code-signed
yet, so SmartScreen only shows up if you run `island.exe` straight from a zip
you downloaded in a browser without unblocking it first.

**Quickest (recommended):** open PowerShell and run

```powershell
irm https://raw.githubusercontent.com/nguynduong-dntt/efficiency-bar/main/packaging/get.ps1 | iex
```

It downloads the latest release, checks it against the checksum GitHub lists
for it, copies Efficiency Bar to `%LOCALAPPDATA%\Programs\Efficiency Bar`, adds
it to the Start menu and starts it. No SmartScreen prompt, nothing to unblock.
Run the same line again later to update; it closes the running copy for you.

**Or from the zip:**

1. Download `EfficiencyBar-<version>-x64.zip` from the
   [Releases](../../releases) page.
2. Right-click the zip → *Properties* → tick **Unblock** → *OK*, then extract
   it. This step is what keeps SmartScreen away.
3. In the extracted folder, open PowerShell and run:
   ```powershell
   powershell -ExecutionPolicy Bypass -File .\install.ps1
   ```

If the blue box shows up anyway (say, you skipped step 2), choose
*More info → Run anyway*. That's safe for a copy you got from this repo's
Releases page.

### Notifications

Notifications work right away: no Developer Mode, no permission prompt.
Efficiency Bar reads them, read-only, from the notification database Windows
keeps in your profile ([details](packaging/README.md)).

**Tip:** to avoid two pop-ups per notification, turn off *Show notification
banners* for that app in *Settings → System → Notifications*. Its
notifications still reach Efficiency Bar.

### Uninstall

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Efficiency Bar\uninstall.ps1"
```

Your settings in `%APPDATA%\island` are kept; add `-RemoveSettings` to delete
them too.

## Privacy

Efficiency Bar runs entirely on your PC. It makes no network connections and collects
nothing. Notifications and media info are read only to be displayed, and never
changed or deleted.

To show a website's icon on media and notifications from Chromium browsers
(Brave, Chrome, Edge, Opera, Cốc Cốc, Vivaldi…), it looks up that one site in
the browsers' own favicon stores, and finds which site a page title belongs to
in their history. Both are
read on your PC, read-only, and nothing from them is saved or sent anywhere.

## Build from source

You need [Rust](https://rustup.rs) (stable, MSVC toolchain) on Windows.

```powershell
cargo build --release
cargo run --release
```

Building needs the Windows SDK (it comes with the MSVC build tools), for the
app icon and for Windows' built-in SQLite.

To make a release zip: `.\packaging\make-release.ps1` (output in `dist\`).

## License

[MIT](LICENSE)
