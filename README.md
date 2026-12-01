<p align="center"><img src="icons/logo64.png" width="64" height="64" alt=""></p>

<h1 align="center">Vervalivo</h1>

<p align="center">An everyday browser for Windows on the WebView2 engine: spaces, sleeping tabs, Chrome Web Store extensions — and a light footprint.</p>

<p align="center"><a href="README.ru.md">Русский</a> · <a href="https://github.com/Baamich/Vervalivo/releases/latest">Download</a> · <a href="docs/CHANGELOG.md">Changelog</a> (in Russian)</p>

![New tab with clocks and tiles](docs/img/en-newtab-dark.png)

## Why

Vervalivo uses WebView2 — the Chromium that already ships with Windows 10 and 11, kept up to date by Microsoft. The browser itself is a small Rust program around it: no bundled Chromium, no telemetry, everything stays on your computer.

It is made to stay out of the way while something heavier runs — a game or a stream:

- **Sleeping tabs.** A tab you don't look at freezes after a minute and gives its memory back; after half an hour it is unloaded. Open it and it wakes up where it was. Sites you want awake are one click away from "Never sleep".
- **60 fps pages.** Pages run at no more than 60 frames per second even on a 120 Hz screen: animated pages take up to a third less CPU, scrolling and video stay smooth. "Match the screen" is in settings.
- **Covered window rests.** When a full-screen game covers the browser completely, pages stop drawing as if it were minimized. Sound keeps playing.

![A sleeping tab](docs/img/en-sleep.png)

## Features

- Tabs, windows, private window, pinned tabs and tab groups, dragging tabs between windows.
- **Spaces** on a narrow left rail: separate sets of tabs (work, games, music…), each with its own sleep time.
- Bookmarks, history, downloads, site permissions, own context menu.
- **Passwords** encrypted by Windows (DPAPI), saved with the user name, including two-step sign-ins (Google, Twitch).
- **New tab** with your own tiles and up to three clocks in different time zones.
- **Translation** of the whole page in place, like Chrome (click again for the original), and of selected text in a side panel.
- **Chrome Web Store extensions** — straight from the store's blue "Add" button. Extensions get the same ID as in Chrome, so the ones that check their ID with a server work too. Right-click an extension for options, store page, pin, disable, remove.
- Sites and extensions see Vervalivo as Chrome of the same version (switch to "Edge" in settings).
- **Themes:** 6 light and 7 dark, a theme editor (a built-in theme is saved as your own copy), themes as files. Sites follow the dark or light theme.
- Moving in from Chrome, Opera GX, Opera, Edge, Yandex Browser, Brave, Vivaldi.
- Default browser, single instance, recovery after crashes.
- Updates itself from this repository's releases (Settings → About Vervalivo).
- Russian and English interface, switched on the fly.

<p>
  <img src="docs/img/en-newtab-light.png" width="49%" alt="Light theme">
  <img src="docs/img/en-themes.png" width="49%" alt="Theme settings">
</p>

## Install

1. Download `Vervalivo-Setup-0.1.0.exe` from [Releases](https://github.com/Baamich/Vervalivo/releases/latest).
2. Run it: choose a folder, Start menu and desktop shortcuts. No administrator rights needed — it installs for your user only.
3. To remove: Windows Settings → Apps → Vervalivo.

`Vervalivo-0.1.0.exe` is the same browser without an installer (portable). Each file has a `.sha256` next to it.

The files are not code-signed yet, so Windows SmartScreen may warn on first launch: **More info → Run anyway**.

**Requirements:** Windows 10 or 11 (64-bit) with the Microsoft Edge WebView2 Runtime — it comes with Windows 11 and current Windows 10.

## Efirra

Vervalivo works with Efirra, a streaming app: Efirra opens pages as Vervalivo tabs and can show a Vervalivo tab on stream with your sign-ins and extensions. The protocol is described in [docs/EFIRRA.md](docs/EFIRRA.md) (in Russian).

## Build from source

Rust stable (MSVC) on Windows:

```powershell
cargo build --release
```

`target\release\vervalivo.exe` is the browser, `target\release\vervalivo-setup.exe` is the installer stub. `scripts\release.ps1` runs the checks (fmt, clippy, tests) and puts both release files with checksums into `dist\`.

To try a build without touching your main profile, give it its own data folder:

```powershell
$env:VERVALIVO_HOME = "$env:TEMP\vervalivo-test"; .\target\release\vervalivo.exe
```

## Privacy

No telemetry and no accounts. History, bookmarks, passwords and settings stay in `%LOCALAPPDATA%\Vervalivo`. Address bar suggestions come from your own history. Beyond the pages you open, the network is used only for: tile icons from the sites themselves, extensions from the Chrome Web Store, page translation (Google Translate, when you ask for it) and the update check against this repository's releases.

## License

[MIT](LICENSE) © 2026 Baamich. The WebView2 engine is part of Windows and is covered by Microsoft's license.
