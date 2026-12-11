<p align="center"><img src="icons/logo64.png" width="64" height="64" alt=""></p>

<h1 align="center">Vervalivo</h1>

<p align="center">An everyday browser for Windows (WebView2), Linux and macOS (the system WebKit): spaces, sleeping tabs, Chrome Web Store extensions — and a light footprint.</p>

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
- **Passwords** encrypted by Windows (DPAPI) on disk and in memory, saved with the user name, including two-step sign-ins (Google, Twitch). A password reaches a site only after you click it in the list, and only the site it was saved for; the site's own scripts cannot see or fake this exchange. Showing or copying a password asks Windows to confirm it's you (Windows Hello or your account password). A copied password stays out of clipboard history (Win+V) and is cleared after 30 seconds.
- **New tab** with your own tiles and up to three clocks in different time zones.
- **Translation** of the whole page in place, like Chrome (click again for the original), and of selected text in a side panel.
- **Chrome Web Store extensions** — straight from the store's blue "Add" button. Extensions get the same ID as in Chrome, so the ones that check their ID with a server work too. Packages are checked by their signature before unpacking. Before installing, a card shows what the extension will be able to do, with access to all sites and risky permissions highlighted. Right-click an extension for options, store page, pin, disable, remove.
- Sites and extensions see Vervalivo as Chrome of the same version (switch to "Edge" in settings).
- **Themes:** 6 light and 7 dark, a theme editor (a built-in theme is saved as your own copy), themes as files. Sites follow the dark or light theme.
- Moving in from Chrome, Opera GX, Opera, Edge, Yandex Browser, Brave, Vivaldi.
- Default browser, single instance, recovery after crashes.
- Updates itself from this repository's releases (Settings → About Vervalivo), only with a valid signature of the release key.
- Russian and English interface, switched on the fly.

<p>
  <img src="docs/img/en-newtab-light.png" width="49%" alt="Light theme">
  <img src="docs/img/en-themes.png" width="49%" alt="Theme settings">
</p>

## Install

### Windows

1. Download `Vervalivo-Setup-<version>.exe` from [Releases](https://github.com/Baamich/Vervalivo/releases/latest).
2. Run it: choose a folder, Start menu and desktop shortcuts. It installs for your user only. Windows asks once for administrator rights (a prompt from CertUtil) to trust the Vervalivo package certificate ([keys/package.cer](keys/package.cer)): with it Task Manager shows the browser and all its WebView2 processes as one entry. Say no and Vervalivo still installs; its processes are just separate entries.
3. To remove: Windows Settings → Apps → Vervalivo (it removes the package and the certificate too).

`Vervalivo-<version>.exe` is the same browser without an installer (portable). Each file has a `.sha256` and a `.sig` next to it — see [Verifying a download](#verifying-a-download).

The files have our own release signature but no paid Windows code-signing certificate yet, so Windows SmartScreen may warn on first launch: **More info → Run anyway**.

**Requirements:** Windows 10 or 11 (64-bit) with the Microsoft Edge WebView2 Runtime — it comes with Windows 11 and current Windows 10.

### Linux and macOS (since 0.2.0, first versions)

There pages are shown by the system engine — WebKitGTK on Linux, WKWebView on macOS; the panel, tabs, address bar with suggestions, bookmarks, history, downloads, new tab and settings are the same as on Windows. Not there yet: Chrome extensions (WebKit can't run them), Efirra, passwords, private and multiple windows, spaces and tab groups, translation; some settings are Windows-only.

**Linux** (x86_64; Ubuntu 22.04+, Debian 12+, Fedora 35+ or newer): install WebKitGTK 4.1 (`sudo apt install libwebkit2gtk-4.1-0`, `sudo dnf install webkit2gtk4.1` or `sudo pacman -S webkit2gtk-4.1`), download `Vervalivo-<version>-linux-x86_64.tar.gz`, unpack it and run `sh install.sh` in its folder. It installs to `~/.local` for your user and adds Vervalivo to the app menu; `sh install.sh --default` also makes it the default browser, `--remove` removes it. Data: `~/.local/share/vervalivo`.

**macOS** 11 or newer (Apple Silicon and Intel): download `Vervalivo-<version>-macos.zip`, unpack it and move `Vervalivo.app` to Applications. The app has no Apple Developer ID signature yet, so the first launch is blocked: open **System Settings → Privacy & Security** and click **Open Anyway** (or run `xattr -dr com.apple.quarantine /Applications/Vervalivo.app` in Terminal). Default browser: System Settings → Desktop & Dock → Default web browser. Data: `~/Library/Application Support/Vervalivo`.

Linux and macOS files have a `.sha256` next to them; the release-key signature and self-update are Windows-only for now.

## Verifying a download

Every release file has a `.sha256` and a `.sig` next to it. The `.sig` is an ECDSA P-256 signature made with the release key; its public half is in [keys/release-p256.pub](keys/release-p256.pub) and is built into the browser. Vervalivo installs an update only when this signature is valid — a matching checksum alone is not enough, and an older version cannot pass for a newer one.

To check a file yourself (Windows PowerShell, in the folder with the downloads):

```powershell
$v = "0.1.8"; $f = "Vervalivo-Setup-$v.exe"; $kind = "vervalivo-setup"   # portable: "Vervalivo-$v.exe", "vervalivo-update"
$key = (Invoke-RestMethod "https://raw.githubusercontent.com/Baamich/Vervalivo/v$v/keys/release-p256.pub").Trim().Split("`n")[0]
$bytes = { param($s) [byte[]](-split ($s.Trim() -replace '..', '0x$& ')) }
$blob = [byte[]](0x45, 0x43, 0x53, 0x31, 0x20, 0, 0, 0) + (& $bytes $key)
$ecdsa = New-Object Security.Cryptography.ECDsaCng ([Security.Cryptography.CngKey]::Import($blob, [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob))
$hash = (Get-FileHash $f -Algorithm SHA256).Hash.ToLower()
$ecdsa.VerifyData([Text.Encoding]::UTF8.GetBytes("$kind $v $hash"), (& $bytes (Get-Content "$f.sig" -Raw)), [Security.Cryptography.HashAlgorithmName]::SHA256)
```

`True` means the file is exactly what the author signed.

The key above comes from this repository. To be sure it is the author's, compare its fingerprint (SHA-256 of the 64 key bytes) with the one the author publishes elsewhere:

```
2477 212D D37D 7ABA 6C12 ADF0 81B1 2D70 1A89 A8A4 02E4 7388 FADA B0B6 7326 D74C
```

```powershell
$h = [Security.Cryptography.SHA256]::Create().ComputeHash((& $bytes $key)); (-join ($h | % { $_.ToString("X2") })) -replace '(.{4})(?!$)', '$1 '
```

## Efirra

Vervalivo works with Efirra, a streaming app: Efirra opens pages as Vervalivo tabs and can show a Vervalivo tab on stream with your sign-ins and extensions. The protocol is described in [docs/EFIRRA.md](docs/EFIRRA.md) (in Russian).

## Build from source

Linux: `sh scripts/linux-install.sh` from the repository builds and installs it (the development packages it needs are listed at the top of the script). macOS: install the Xcode command line tools and Rust, then `sh scripts/macos-app.sh` (`--install` copies the app to Applications).

Rust stable (MSVC) on Windows:

```powershell
cargo build --release
```

`target\release\vervalivo.exe` is the browser, `target\release\vervalivo-setup.exe` is the installer stub. `scripts\release.ps1` runs the checks (fmt, clippy, tests) and puts both release files with checksums and signatures into `dist\` (signing needs the release key, which only the author has). Every push is also checked by GitHub Actions: fmt, clippy, tests, `cargo deny` (licenses, sources, advisories) and `cargo audit`.

To try a build without touching your main profile, give it its own data folder:

```powershell
$env:VERVALIVO_HOME = "$env:TEMP\vervalivo-test"; .\target\release\vervalivo.exe
```

## Privacy

No telemetry and no accounts. History, bookmarks, passwords and settings stay in `%LOCALAPPDATA%\Vervalivo`. Address bar suggestions come from your own history.

Everything the browser itself sends over the network is listed in **Settings → Privacy → Where Vervalivo connects**, with what is sent and how to turn it off:

- Microsoft SmartScreen (built into WebView2): addresses of pages and downloads are checked with Microsoft — on by default, can be turned off.
- GitHub: the update check once per start — can be turned off (the button in About still works).
- Chrome Web Store: installing extensions when you ask, and an update check once per start (ids and versions of installed extensions) — can be turned off.
- Google Translate: only when you translate.
- The sites themselves: icons for bookmarks and tiles.
- Microsoft: updates of the WebView2 engine, managed by Windows.

## License

[MIT](LICENSE) © 2026 Baamich. The WebView2 engine is part of Windows and is covered by Microsoft's license.
