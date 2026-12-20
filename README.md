<div align="center">

<img src="assets/banner.svg" alt="Steam Manifest Downloader" width="100%">

**A sleek desktop app for downloading Steam game depots, adding them to Steam, and patching them with gbe_fork — all in one pipeline.**

![Version](https://img.shields.io/badge/version-2.0.2-blue)
![License](https://img.shields.io/badge/license-GPL--2.0-blue)
![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS%20(beta)-0078D6?logo=windows)
![Built with](https://img.shields.io/badge/built_with-Rust-dea584?logo=rust)
![Downloads](https://img.shields.io/github/downloads/MCbabel/Steam-Manifest-Downloader/total?color=brightgreen)
[![Lines of Code](https://img.shields.io/endpoint?url=https%3A%2F%2Ftokei.kojix2.net%2Fbadge%2Fgithub%2FMCbabel%2FSteam-Manifest-Downloader%2Flines)](https://tokei.kojix2.net/github/MCbabel/Steam-Manifest-Downloader)
[![Ask DeepWiki](https://img.shields.io/badge/Ask-DeepWiki-0b7285?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0ibm9uZSIgc3Ryb2tlPSIjZmZmIiBzdHJva2Utd2lkdGg9IjIuMiIgc3Ryb2tlLWxpbmVjYXA9InJvdW5kIiBzdHJva2UtbGluZWpvaW49InJvdW5kIj48cGF0aCBkPSJNMiA0aDZhNCA0IDAgMCAxIDQgNHYxM2EzIDMgMCAwIDAtMy0zSDJ6Ii8%2BPHBhdGggZD0iTTIyIDRoLTZhNCA0IDAgMCAwLTQgNHYxM2EzIDMgMCAwIDEgMy0zaDd6Ii8%2BPC9zdmc%2B)](https://deepwiki.com/MCbabel/Steam-Manifest-Downloader)

**[🌐 Website](https://smd.mcbabel.de)** · **[📖 Documentation](https://smd.mcbabel.de/documentation/)** · **[⬇️ Download](https://github.com/MCbabel/Steam-Manifest-Downloader/releases/latest)** · **[📝 Changelog](https://smd.mcbabel.de/changelog/)** · **[❓ FAQ](https://smd.mcbabel.de/documentation/#troubleshooting)**

Upload `.lua` / `.st` files or depot key exports (`.json`, `.csv`), or search by App ID across configurable sources (GitHub, archive.org, plain HTTPS folders, Hubcap, Ryuu). The app downloads the depots straight from Steam's CDN with its built-in Rust engine (optional builds can include DepotDownloaderMod), keeps games up to date from the history, optionally creates Steam library entries with full grid art, and can patch games with the gbe_fork emulator + Steamless DRM removal. Desktop app, terminal version and Docker image.

</div>

> [!WARNING]
> ## ⚠️ Legal Disclaimer
>
> This project does **NOT** support or encourage piracy in any way.
>
> - **DepotDownloaderMod** must **ONLY** be used with your own legally obtained Steam keys.
> - This tool is intended for **legitimate use cases only** (e.g., downloading your own purchased content, archiving, backup, etc.).
> - The developer takes **no responsibility** for any misuse of this tool.
> - By using this software, you agree to comply with all applicable laws and Steam's Terms of Service.

---

## 📸 Screenshots

<p align="center">
  <img src="assets/screenshots/home.png" alt="Main page of Steam Manifest Downloader with the five steps and the upload area" width="100%">
</p>

<p align="center">
  <img src="assets/screenshots/terminal-home.png" alt="Main page of the terminal version with the steps and the upload field" width="100%">
</p>

---

## ✨ Features

| | Feature |
|---|---|
| 📂 | **Drag & drop** `.lua` / `.st` or depot key file (`.json`, `.csv`) upload, or search by App ID |
| 🔍 | **Configurable depot sources** — GitHub, archive.org, plain HTTPS, plus Hubcap and Ryuu with your own key; asked in the order you set |
| 🏷️ | **Live depot metadata** — Windows / Linux / macOS, 32/64-bit and language tags via Steam PICS |
| 🔑 | **Automatic depot keys** generation |
| ⚡ | **Built-in Rust download engine** — anonymous login, manifests and chunks straight from Steam's CDN, no .NET needed |
| 📊 | **Real-time progress** with per-depot speed + ETA, also on the taskbar and in the window title |
| 📣 | **Notes and links online** — a signed file from smd.mcbabel.de brings current notes and links, plus a notice when you are offline; can be switched off |
| 🧭 | **Like Steam mode** (on by default for new profiles) — picks the base game depots for your system and language, puts them into one game folder like Steam, and adds DLC on request, marked as owned for gbe_fork |
| 💾 | **Interrupted downloads** — after an unexpected shutdown, open History to resume a native download. Existing files are reused. |
| 📋 | **Download queue** — line up several games, kept across restarts, run one after another |
| 🔄 | **Update downloaded games** — from the history, only changed files are downloaded and files removed from the game are deleted; an *Update available* badge shows when Steam has a newer version |
| 🩺 | **Check & repair** — compares every file of a downloaded game and fetches only what is damaged or missing |
| ▶️ | **Play from the history** — starts the game directly, on Linux Windows games run through Steam + Proton or Wine |
| 🗂️ | **History** with portrait covers, search, status filter and sorting |
| ⏯️ | **Resume where it stopped** — a cancelled download continues from a checkpoint instead of re-checking the whole game; a full check is optional |
| 🐢 | **Speed limit** — cap downloads at e.g. 10 MB/s or 75 Mbit/s, also while a download is running |
| ⏻ | **Shut down when finished** — optional, with a 60 second countdown that can be cancelled; the next start offers to continue with the skipped steps |
| 💾 | **Disk space check** — warns before a download that does not fit |
| 🌐 | **Proxy with a test button** — HTTP, HTTPS or SOCKS5 for every connection, retries on connection errors, readable error messages that never show API keys |
| 🛰️ | **Download server like Steam** — picks Steam's content servers the way the Steam client does (your region, least busy first, spread over several servers), or a region of your choice or your own LanCache |
| 🎮 | **Steam Store API** integration — game names + cover art |
| 🖼️ | **Add to Steam Library** — non-Steam shortcut with banner / hero / logo / icon (Linux step + Windows toggle). Steam is found automatically (registry, usual folders, Flatpak, Snap) or set under Settings → Steam folder |
| 🔧 | **gbe_fork emulator** patching — Regular + Experimental variants, 39 settings in groups with search, per file selection; edit, update to a newer gbe_fork or revert later, restore DRM originals one by one, ColdClientLoader for games that check their steam_api, or patch a folder that is already on disk |
| ⚠️ | **Denuvo warning** — games for which Steam lists Denuvo Anti-Tamper are marked before downloading and patching, since they don't start with gbe_fork |
| 💾 | **Emulator extras** — find, back up and restore saves (also in Wine and Proton), lock achievements again, profile picture, overlay font and sounds, VPN addresses and lobby_connect for multiplayer, workshop mods |
| 🎮 | **Controller support** — writes the game's Steam Input layout with button icons for gbe_fork when patching, your own layout file, controller type, and Steam Input through Steam for PlayStation and Switch controllers |
| 🛡️ | **DRM detection & removal** via Steamless (works through `mono` on Linux) |
| 🪝 | **Steam-API-Check Bypass** — bundled `version.dll` hijack for stubborn integrity checks |
| 🌙 | **Dark / Light theme** + English & German localisation, including download log, error messages and `smd --help`; keyboard shortcuts `Ctrl+O` / `Ctrl+F` / `Ctrl+H` / `Ctrl+,` |
| 🔒 | **Optional second engine** — build with `--features embedded-ddm` on Windows or Linux to include DepotDownloaderMod |
| 🖥️ | **Terminal version** — full mouse-driven TUI plus headless CLI for servers & Docker ([details](#%EF%B8%8F-terminal-version-tui--cli)) |

### 📌 Scope

**Without an account: the public branch only.** By default SMD reads the
`public` branch from Steam PICS over an anonymous connection. Depot **content**
is a separate matter: decryption keys come from your configured depot sources,
and the depots you select are decrypted with them.

**With your own Steam account: what your account is entitled to.** You can sign
in with your Steam account (Settings → Steam, or `smd login`). Then SMD also
downloads, through your account:

- beta and dev branches of games you own, and password branches when you
  enter the branch password (Steam checks it, like DepotDownloader's
  `-branch` / `-branchpassword`),
- playtests your account was invited to,
- games you own that are in no depot source, with the depot keys Steam hands
  out to your account.

Your account only unlocks what Steam grants it. SMD does not guess passwords,
use shared tokens or anything else to reach branches your account has no
access to.

#### 🔐 Steam sign-in

- **QR code only.** You scan the code with the Steam app on your phone and
  confirm there. SMD never sees your Steam password.
- **Where the sign-in is kept:** the system keychain (Windows Credential
  Manager, macOS Keychain, the Secret Service on Linux). Without a keychain the
  sign-in lasts until you close the app. On servers and in Docker,
  `smd login --store-file` keeps it in `steam-login.json` in the data
  directory: readable only by you (mode 600), but **not encrypted**.
- The sign-in token never goes into the settings file, the history, the logs,
  bug reports or the usage statistics, and never reaches the app's web view.
- **Signing out** revokes the sign-in at Steam and deletes it locally.
- Downloads with the account always run on the built-in downloader.
  DepotDownloaderMod would keep its own, unencrypted login.
- Signing in to a tool like this is at your own risk. SMD uses the same Steam
  interfaces as DepotDownloader, but it also works with third-party depot keys
  and the gbe_fork emulator, and Steam may treat accounts as it sees fit.

---

## 🚀 Quick Start

1. 📥 **Install** — grab the latest build from [Releases](../../releases) (installer or standalone ZIP for Windows, AppImage for Linux, AUR for Arch, DMG for macOS (beta), `smd` for the terminal, or the Docker image)
2. 🌍 **First launch** — pick your language (you can switch it later in the settings, it applies right away without a restart), then allow everything, statistics only, or no telemetry, done

Then walk through the 5-step pipeline:

| Step | What it does |
|---|---|
| 1 · Upload | Drop a `.lua` / `.st` file or a depot key file, or search by App ID |
| 2 · Select | Pick depots — each row shows OS / arch / language tags from Steam PICS — or let Like Steam mode pick them; *Add to Queue* for later |
| 3 · Download | The selected engine downloads every selected depot, after checking the free disk space |
| 4 · Shortcuts / Steam Library | Optional — Windows shortcut or non-Steam Steam library entry with grid art |
| 5 · Emulator | Optional — patch with gbe_fork, remove DRM via Steamless, install API-check bypass |

---

## 💻 System Requirements

| | Requirement | Details |
|---|---|---|
| 💻 | **Operating System** | Windows 10 / 11 (64-bit), a modern Linux distro (glibc ≥ 2.35) or macOS 11 Big Sur and newer (beta, Apple Silicon and Intel) |
| ⚙️ | **Runtime (Windows)** | Nothing extra for the default built-in downloader. The optional DepotDownloaderMod engine needs the [.NET 9.0 Desktop Runtime](https://dotnet.microsoft.com/en-us/download/dotnet/thank-you/runtime-desktop-9.0.16-windows-x64-installer) |
| 📦 | **Runtime (Linux)** | Nothing extra. The app is a single native program and uses the graphics driver, X11 or Wayland that your desktop already has |
| 🍎 | **Runtime (macOS)** | Nothing extra |
| 🌐 | **Network** | Internet connection |

---

## 📥 Installation

### 🪟 Windows

Two options on the [**Releases**](../../releases) page, neither needs admin rights:

| | Download | What it is |
|---|---|---|
| 🧰 | `Steam-Manifest-Downloader_<version>_windows-standalone.zip` | **Standalone, no install.** Extract the ZIP into a folder of your own (e.g. Documents) and start `Steam Manifest Downloader.exe`. Already contains everything the emulator step needs (gbe_fork, Steamless, Steam API bypass), so it works without extra downloads. Instructions in German and English are inside the ZIP. |
| 📦 | `Steam.Manifest.Downloader_<version>_x64-setup.exe` | **Installer.** Installs per user and adds a Start Menu entry. Downloads the emulator tools the first time you use that step. |

> [!NOTE]
> The default built-in downloader needs no .NET runtime. If you built with `--features embedded-ddm` and selected DepotDownloaderMod in Settings, install the [.NET 9.0 Desktop Runtime](https://dotnet.microsoft.com/en-us/download/dotnet/thank-you/runtime-desktop-9.0.16-windows-x64-installer).

### 🐧 Linux

#### Arch / CachyOS / Manjaro — AUR

The cleanest path on Arch-based distros: an official AUR package handled by `pacman`. Two variants:

```bash
# Precompiled — installs in seconds, pulls the AppImage binary from the GitHub release
paru -S steam-manifest-downloader-bin

# From source — recompiles the Rust binary locally (~5 min on a modern CPU)
paru -S steam-manifest-downloader
```

Both packages `provide`/`conflict` each other, so you only ever have one installed. The `-bin` flavor is recommended unless you want a reproducible local build.

The terminal version has its own package. It installs `smd`, the static binary from the release, and works next to either desktop package:

```bash
paru -S steam-manifest-downloader-terminal-bin
```

Sources: [steam-manifest-downloader-bin](https://aur.archlinux.org/packages/steam-manifest-downloader-bin) · [steam-manifest-downloader](https://aur.archlinux.org/packages/steam-manifest-downloader) · [steam-manifest-downloader-terminal-bin](https://aur.archlinux.org/packages/steam-manifest-downloader-terminal-bin). Updates flow through your package manager (`paru -Syu`), and the in-app updater detects this and points you back at it instead of fetching an AppImage.

#### Other distros — AppImage

Download the latest `.AppImage` from [**Releases**](../../releases).

The AppImage is a single native program, so nothing has to be installed. It runs on distributions from Ubuntu 22.04 / Debian 12 on.

Make it executable and launch it:

```bash
chmod +x Steam.Manifest.Downloader_*_amd64.AppImage
./Steam.Manifest.Downloader_*_amd64.AppImage
```

> [!NOTE]
> On **NixOS**, start it with `appimage-run ./Steam.Manifest.Downloader_*_amd64.AppImage`. Without FUSE, set `APPIMAGE_EXTRACT_AND_RUN=1` before launching it.

### 🍎 macOS (beta)

Download `Steam-Manifest-Downloader_<version>_macos-universal.dmg` from [**Releases**](../../releases). It runs natively on Apple Silicon and Intel Macs with macOS 11 Big Sur or newer. Open the DMG and drag the app into **Applications**.

The app is not signed with a paid Apple developer certificate yet, so macOS blocks the first start. Allow it once:

- **Right-click** the app in Applications → **Open** → **Open**, or
- on macOS 15 Sequoia and newer: try to open it once, then go to **System Settings → Privacy & Security** and click **Open Anyway**, or
- in the Terminal:

```bash
xattr -dr com.apple.quarantine "/Applications/Steam Manifest Downloader.app"
```

What is different on macOS:

- Downloads always use the built-in downloader. DepotDownloaderMod is not available for macOS.
- **Play** starts native Mac games directly. Windows games need [CrossOver](https://www.codeweavers.com/crossover), [Whisky](https://getwhisky.app) or Wine (`brew install --cask wine-stable`).
- The emulator step patches Windows games with gbe_fork for use in CrossOver or Whisky. DRM removal via Steamless needs `brew install mono`.

> [!IMPORTANT]
> The macOS version is new and is tested automatically on real Apple Silicon and Intel Macs in CI, but not yet by many people. If something does not work, please [open a bug report](../../issues/new?template=bug_report.yml) and pick **macOS app (beta)**. Thank you!

---

## 🖥️ Terminal Version (TUI & CLI)

`smd` is a single binary that brings the whole app into the terminal: no window,
no installer. Run it without arguments for the interactive UI,
or use the subcommands on a server, in Docker or in scripts.

**Download:** `Steam-Manifest-Downloader-Terminal_<version>_linux-x64`, `Steam-Manifest-Downloader-Terminal_<version>_windows-x64.exe`
or `Steam-Manifest-Downloader-Terminal_<version>_macos-universal.tar.gz` (beta)
from [**Releases**](../../releases). On Arch, CachyOS and Manjaro, `paru -S steam-manifest-downloader-terminal-bin`
installs it as `smd`. Run `smd` in a terminal or look for **Steam Manifest Downloader – Terminal**
in your application menu. Older packages only provide the command.

On Windows, select **Terminal (smd)** in Setup.
Use the Start menu shortcut or run `smd` in a new Command Prompt.
For a portable copy, save the terminal download as `smd.exe` and run `.\smd.exe` from its folder.
Silent installs accept `/S /TERMINAL=1` to include the client and `/S /TERMINAL=0` to remove it.
The default keeps your previous selection. On a fresh install the client is optional and off by default.

The standard `smd` release uses the Rust downloader. The static Linux build
also runs on Alpine. If you build with `--features embedded-ddm`, the optional
DepotDownloaderMod engine requires glibc on Linux or the
[.NET 9.0 Runtime](https://dotnet.microsoft.com/en-us/download/dotnet/9.0) on Windows.

```bash
chmod +x Steam-Manifest-Downloader-Terminal_*_linux-x64
./Steam-Manifest-Downloader-Terminal_*_linux-x64
```

On macOS, extract the archive and double-click `SMD Terminal.command`. Keep it next to `smd`. You can also start it from Terminal.

```bash
tar -xzf Steam-Manifest-Downloader-Terminal_*_macos-universal.tar.gz
./smd
```

### Interactive UI

All five steps of the desktop app (upload/search, depot selection, download,
shortcuts / Steam library, emulator patching) plus history and settings.
Everything is clickable — buttons, tabs, list rows (double-click opens),
checkboxes — and the mouse wheel scrolls. Keyboard works just as well:

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | Move between fields, buttons and lists |
| `↑ ↓ ← →` | Move inside lists, between buttons elsewhere |
| `Enter` / `Space` | Press the focused button, toggle a checkbox, pick a list entry |
| `Esc` | Close a dialog or go back one step |
| `F2` `F3` `F4` | Download, History, Settings |
| `F1` | Help |
| `PgUp` / `PgDn` | Scroll long pages and the output log |
| `a` / `n`, `/`, `d` | Depot selection: all / none, filter, start download |
| `p` / `c` | While downloading: pause/resume, cancel |
| `p` `r` `d` `u` `v` `o` `e` `x` | History: play, resume, download again, update, check, open folder, edit emulator, remove |
| `Ctrl+Q` / `F10` | Quit (asks first while a download runs) |

Dragging a `.lua` / `.st` or key file onto the terminal window loads it right away
(most terminals paste the path). The UI uses true color where the terminal
supports it, falls back to the 16 terminal colors otherwise, and respects
`NO_COLOR`. In the classic Windows console window symbols like ✓ are replaced by plain ones;
`SMD_GLYPHS=ascii` or `SMD_GLYPHS=unicode` forces one or the other.

### Headless commands

```bash
smd search "Half-Life 2"            # find the App ID
smd search 220 --manifests 0        # sources + depots for an App ID
smd download 220 --list             # show what would be downloaded
smd download 220 --depots 221,222 -o /data/games
smd download game.lua --json        # progress as JSON lines
smd download depot_keys.json --app 220   # a game from a key file with several games
smd download 220 --keys depot_keys.vdf   # take missing depot keys from a key file
smd history
smd telemetry on                    # opt in to anonymous usage statistics (off, status)

smd login                           # sign in with your Steam account (QR code in the terminal)
smd branches 220                    # branches your account can see
smd download 220 --branch beta      # a branch of a game you own
smd download 220 --account          # an own game or playtest straight from your account
smd account --check                 # who is signed in, and does Steam still accept it
smd logout                          # sign out and revoke the sign-in
```

| Option / variable | Meaning |
|---|---|
| `-o` / `SMD_OUTPUT_DIR` | Download folder (defaults to the one from the settings) |
| `--data-dir` / `SMD_DATA_DIR` | Settings, history and caches. Defaults to the desktop app's directory, so both share their state |
| `--mh-key` / `SMD_MANIFESTHUB_KEY` | ManifestHub API key (fallback source and custom manifests) |
| `--depots` | Pick these depot IDs explicitly (comma separated). Use this to override automatic selection |
| `--like-steam` | Work like Steam: pick the depots Steam would install for the base game (platform, 64-bit, language) and put them into one game folder. Also on when "Like Steam" is enabled in the settings |
| `--all-depots` | Every depot into separate subfolders, even when "Like Steam" is enabled in the settings |
| `--dlc` | With `--like-steam`: also download the DLC in the file. The emulator step later marks them as owned for gbe_fork |
| `--folder-style` | Name of the game folder: `default` (`220 - Half-Life 2`), `underscore` (`220_Half-Life_2`) or `dash` (`220-Half-Life-2`). Defaults to the setting |
| `--server` | Download server for this run: `auto`, the number of a Steam region (for example `5` for Frankfurt) or your own server such as `lancache.lan`. Defaults to the setting |
| `--platform` / `--language` | With `--like-steam`: pick depots for other platforms (`windows`, `linux`, `macos`, several comma separated like `windows,linux`) or game language (`german`, `english`, …). In Docker the default platform is Linux, so use `--platform windows` for the Windows version |
| `--keys FILE` | Depot keys from a key file (`.json`, `.csv`, `.vdf`, `.txt`) for depots that have none. Repeatable |
| `--app APP_ID` | Which game to take from a key file that lists several |
| `--manifest DEPOT=ID` | Pin a depot to a specific manifest (repeatable) |
| `--update <GAME_DIR>` | Update an existing download in place: only changed files are downloaded, files removed from the game are deleted |
| `--repair` | With `--update`: check every file and repair what is damaged or missing, without updating |
| `--branch NAME` | Download this Steam branch instead of `public`. Needs `smd login` with an account that has access |
| `--branch-password` / `SMD_BRANCH_PASSWORD` | Password of a password branch. Only sent to Steam, never stored |
| `--account` | Use your signed-in account for this download (own games, playtests). With an App ID the depots come from your account instead of the depot sources |
| `--latest` | Use the newest manifest from Steam for every depot instead of the one the source lists. Also on with the setting, and always with `--update` |
| `--list` | Show the depots that would be downloaded and stop |
| `--ignore-space` | Start even when the download does not fit on the disk |
| `--shutdown` | Shut down the computer when the download has finished (60 s countdown, Ctrl+C aborts) |
| `--speed-limit` / `SMD_SPEED_LIMIT` | Cap the download speed, e.g. `10MB/s` or `75Mbit/s` (`0` = unlimited, defaults to the setting) |
| `--json` | Machine-readable output |
| `-v` | Show backend diagnostics on stderr (otherwise written to a log file) |

Exit codes of `smd download`: `0` complete, `1` failed, `2` partially
downloaded (resumable), `130` interrupted.

### 🐳 Docker

Images are published to the GitHub Container Registry for every release and
every dev build. They are built for Intel/AMD processors (`linux/amd64`) and run
on Linux as well as on Windows and macOS with Docker Desktop; ARM devices such
as a Raspberry Pi are not supported yet.

| Tag | Content |
|---|---|
| `latest`, `<major>`, `<major>.<minor>`, `<version>` | Stable release tags |
| `dev`, `<version>-dev`, `dev-<commit>` | Latest dev build from the `dev` branch |

```bash
docker run --rm \
  -v smd-data:/data \
  -v "$PWD/games:/games" \
  ghcr.io/mcbabel/steam-manifest-downloader download 220
```

- Downloads go to `/games`, settings, history and caches to `/data`. Mount both
  so they survive the container.
- The container runs as user `smd` (UID 1000). A host folder mounted as
  `/games` must be writable for that UID (`sudo chown 1000:1000 games`), or run
  with `--user "$(id -u):$(id -g)"` and mount host folders for both `/data` and
  `/games`.
- `docker stop` preserves partial files for resuming. Ctrl+C follows the cancellation setting. Both exit with code `130`.
- Pass a ManifestHub key with `-e SMD_MANIFESTHUB_KEY=...`.
- Anonymous usage statistics are off in the container. Help out with
  `-e SMD_TELEMETRY=on`, or switch them on once with `smd telemetry on`, which
  is stored in `/data`. See [PRIVACY.md](PRIVACY.md).
- The interactive UI also works in a container: `docker run --rm -it -v smd-data:/data -v "$PWD/games:/games" ghcr.io/mcbabel/steam-manifest-downloader`. Without `-it` the image prints the help.
- The image uses the default native engine. The DepotDownloaderMod engine
  needs glibc and does not run in it.

Build the image yourself from source with `docker build -t smd .`.

<details>
<summary><b>🔧 Building from Source</b></summary>

### Prerequisites

- **Rust** (latest stable) + **Cargo** — [Install via rustup](https://rustup.rs/)
- **cargo-packager** *(only for installers, AppImage and DMG)* — `cargo install cargo-packager --locked`
- **.NET 9.0 Desktop Runtime** *(optional)* — Only needed to run the optional DepotDownloaderMod engine on Windows ([Download](https://dotnet.microsoft.com/en-us/download/dotnet/thank-you/runtime-desktop-9.0.16-windows-x64-installer))
- **Mono** *(Linux/macOS, optional)* — Only needed for step 5's DRM removal via Steamless: `pacman -S mono` / `apt install mono-runtime` / `brew install mono`

---

### Step 1: Building DepotDownloaderMod (optional)

The desktop and terminal releases use the Rust downloader alone. To enable the
engine switch in Settings on Windows or Linux, build either app with the
`embedded-ddm` feature. The Rust downloader stays selected by default.

```bash
cargo build --release --locked -p smd-gui --features embedded-ddm
cargo build --release --locked -p smd-tui --features embedded-ddm
```

These commands embed the prebuilt files for the target system from the repository.

- `src-core/vendor/ddm-windows/` — Windows build (framework-dependent, requires .NET runtime)
- `src-core/vendor/ddm-linux/` — Linux build (self-contained, no runtime needed)

If you want to build DepotDownloaderMod yourself:

**Source:** [github.com/SteamAutoCracks/DepotDownloaderMod](https://github.com/SteamAutoCracks/DepotDownloaderMod)

#### Windows (framework-dependent)

```bash
git clone https://github.com/SteamAutoCracks/DepotDownloaderMod.git
cd DepotDownloaderMod
dotnet publish -c Release -o ./publish-windows
```

Copy **all** files from `publish-windows/` to `src-core/vendor/ddm-windows/` in this project:

- `DepotDownloaderMod.exe`
- `DepotDownloaderMod.dll`
- `DepotDownloaderMod.deps.json`
- `DepotDownloaderMod.runtimeconfig.json`
- `SteamKit2.dll`
- `protobuf-net.Core.dll`
- `protobuf-net.dll`
- `QRCoder.dll`
- `System.IO.Hashing.dll`
- `ZstdSharp.dll`

#### Linux (self-contained, NO trimming)

```bash
git clone https://github.com/SteamAutoCracks/DepotDownloaderMod.git
cd DepotDownloaderMod
dotnet publish -c Release -r linux-x64 --self-contained true \
    -p:PublishSingleFile=true -o ./publish-linux
```

> [!CAUTION]
> **Do NOT use `-p:PublishTrimmed=true`** — .NET trimming removes reflection metadata needed by SteamKit2/protobuf-net, causing "A task was canceled" errors at runtime.

Copy `publish-linux/DepotDownloaderMod` to `src-core/vendor/ddm-linux/DepotDownloaderMod` in this project.

---

### Step 2: Building the desktop app

The desktop app is the crate `src-gui`. It is written in Rust from the window down to the last button, there is no web view.

```bash
cargo build --release -p smd-gui
```

Output: `target/release/steam-manifest-downloader` (`.exe` on Windows). This file is the whole app and runs on its own.

To try it while developing, `cargo run -p smd-gui` is enough.

#### Windows installer

```bash
cargo build --release --locked -p smd-gui -p smd-tui
cargo packager --release -p smd-gui --formats nsis
```

Output: `target/packages/steam-manifest-downloader_<version>_x64-setup.exe`

#### Linux AppImage

```bash
NO_STRIP=true APPIMAGE_EXTRACT_AND_RUN=1 cargo packager --release -p smd-gui --formats appimage
```

Output: `target/packages/steam-manifest-downloader_<version>_x86_64.AppImage`

> [!NOTE]
> `NO_STRIP=true` keeps the AppImage tool from stripping the binary a second time, which fails on newer distros. `APPIMAGE_EXTRACT_AND_RUN=1` is needed where FUSE is not available.

#### macOS

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release -p smd-gui --target aarch64-apple-darwin
cargo build --release -p smd-gui --target x86_64-apple-darwin
mkdir -p target/universal-apple-darwin/release
lipo -create -output target/universal-apple-darwin/release/steam-manifest-downloader \
  target/aarch64-apple-darwin/release/steam-manifest-downloader \
  target/x86_64-apple-darwin/release/steam-manifest-downloader
cargo packager --release -p smd-gui --formats app,dmg \
  --target universal-apple-darwin --out-dir "$PWD/target/packages"
```

Output: `target/packages/`. Step 1 is not needed on macOS, the app uses only the built-in downloader.

---

### Step 3: Building the terminal version (optional)

```bash
cargo build --release -p smd-tui
```

Output: `target/release/smd` (`smd.exe` on Windows). For a fully static Linux
binary, add `--target x86_64-unknown-linux-musl` (needs `musl-tools`).

---

### Project Structure (for reference)

With `--features embedded-ddm`, `src-core/src/services/embedded_tools.rs` reads the files for your platform at compile time.

- **Windows build** reads from `src-core/vendor/ddm-windows/`
- **Linux build** reads from `src-core/vendor/ddm-linux/`

> [!IMPORTANT]
> Only the optional build needs the vendor files. Standard builds work without either directory.

</details>

---

## 🛠️ Tech Stack

<div align="center">

![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)
![egui](https://img.shields.io/badge/egui-native_UI-dea584)

</div>

| Layer | Technology |
|---|---|
| **Backend** | Rust, reqwest, tokio, serde |
| **Desktop UI** | Native Rust: egui / eframe for the window and drawing, taffy for the layout. The look comes from one stylesheet that the app reads itself, no web view |
| **Terminal UI** | ratatui, crossterm, clap |
| **Downloader** | Built-in Rust engine (steam-vent), DepotDownloaderMod via `--features embedded-ddm` |
| **Emulator** | gbe_fork (downloaded on demand from GitHub releases, bundled in the Windows standalone ZIP, the cached release is used when GitHub is unreachable) |
| **DRM tooling** | Steamless v3.1.0.5 (CC-BY-NC-ND), Steam-API-Check-Bypass |

---

<details>
<summary><b>📁 Project Structure</b></summary>

```
Steam-Manifest-Downloader/
├── locales/                    # Translations (en, de), shared by the desktop app and the terminal version
├── src-core/                   # Shared Rust core (no UI dependencies)
│   ├── src/
│   │   ├── ops/                # High-level operations used by GUI and TUI
│   │   │   ├── download.rs     # Download orchestration
│   │   │   ├── emulator.rs     # gbe_fork patching, DLC merge
│   │   │   ├── search.rs       # Game / depot source search
│   │   │   └── ...
│   │   ├── services/           # Business logic
│   │   │   ├── github_api.rs   # GitHub API client
│   │   │   ├── manifest_hub_api.rs
│   │   │   ├── steam_store_api.rs
│   │   │   ├── depot_runner.rs # DepotDownloaderMod runner
│   │   │   ├── events.rs       # UI-independent progress events
│   │   │   └── ...
│   │   └── paths.rs            # Shared data directory
│   └── vendor/                 # Embedded DepotDownloaderMod builds
├── src-gui/                    # Desktop app, native Rust
│   ├── src/
│   │   ├── main.rs             # Window and start-up
│   │   ├── style/              # Reads the stylesheet: selectors, cascade, computed values
│   │   ├── dom/                # Builds, lays out and paints elements like a browser would
│   │   ├── app/
│   │   │   ├── view/           # Screens and dialogs, generated from tools/index.html
│   │   │   ├── logic/          # What every button, field and dialog does
│   │   │   └── window.rs       # Move, resize, minimize, close
│   │   ├── backend/            # Commands on top of smd-core
│   │   └── platform.rs         # File dialogs, notifications, sound, taskbar progress
│   ├── tools/                  # index.html describes every screen, gen_views.py turns it into src/app/view
│   └── assets/                 # Stylesheet, fonts and icons
├── src-tui/                    # Terminal UI + headless CLI (`smd`)
│   ├── src/
│   │   ├── app/                # Screens, modals, state
│   │   ├── ui/                 # Widgets, mouse/focus handling, file browser
│   │   └── cli.rs              # download / search / history commands
│   └── locales/                # TUI-only strings (rest shared with locales/)
├── Cargo.toml                  # Workspace for src-core, src-gui and src-tui
├── assets/                     # App icons
└── README.md
```

</details>

---

## 🤝 Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for how to build and test, then pick something from the [open issues](https://github.com/MCbabel/Steam-Manifest-Downloader/issues).

- 🐞 **Found a bug?** Open an [issue](https://github.com/MCbabel/Steam-Manifest-Downloader/issues/new/choose) with the app version, your system and the download log.
- 🌍 **Speak another language?** The app is in English and German. The texts are plain JSON files in [`locales/`](locales) and [`src-tui/locales/`](src-tui/locales). Copy `en.json` in both folders, translate the values and open a pull request.
- 🔒 **Security issue?** Report it privately as described in [SECURITY.md](SECURITY.md).
- 📊 **Privacy:** what the optional anonymous statistics contain is listed in [PRIVACY.md](PRIVACY.md).

---

## 📄 License

<div align="center">

![License](https://img.shields.io/badge/license-GPL--2.0-blue)

This project is licensed under the [GPL-2.0 License](LICENSE).

</div>

---

## 🙏 Credits & Acknowledgments

- **[DepotDownloaderMod](https://github.com/SteamAutoCracks/DepotDownloaderMod)** — Steam depot downloading engine
- **[Steam Store API](https://store.steampowered.com/api/)** — Game metadata & artwork
- **[egui](https://github.com/emilk/egui)** and **[taffy](https://github.com/DioxusLabs/taffy)** — window, drawing and layout of the desktop app
- **[cargo-packager](https://github.com/crabnebula-dev/cargo-packager)** — installer, AppImage and DMG
- **[gbe_fork](https://github.com/Detanup01/gbe_fork)** — Steamworks API emulator (downloaded on demand, bundled in the Windows standalone ZIP)
- **[Steamless](https://github.com/atom0s/Steamless)** by atom0s — SteamStub DRM unpacker (downloaded on demand, bundled in the Windows standalone ZIP)
- **[Steam API Check Bypass](https://github.com/SteamAutoCracks/Steam-API-Check-Bypass)** by SteamAutoCracks — bypasses Steam API DLL integrity checks (downloaded on demand, bundled in the Windows standalone ZIP)
- **[api.steamcmd.net](https://api.steamcmd.net/)** — public Steam PICS mirror for depot metadata tags and the latest manifest IDs
- **[steam-vent](https://codeberg.org/steam-vent/steam-vent)** — Steam network client used by the built-in downloader. The [local compatibility copy](src-core/vendor/steam-vent/) uses the [Aurelia protocol bindings](https://crates.io/crates/aurelia-steam-vent-proto) and [crypto adapter](https://crates.io/crates/aurelia-steam-vent-crypto).
- **[SteamKit2](https://github.com/SteamRE/SteamKit)** — Steam network library used by DepotDownloaderMod
- **[manifest.steam.run](https://manifest.steam.run/)** — manifest request codes when Steam does not return one
- **[ManifestHub archive](https://archive.org/details/manifest-hub-repo)** on archive.org — default fallback source for manifests and depot keys
- **[ManifestHub API](https://manifesthub2.filegear-sg.me/)** — manifest fallback with your own API key
- **[Hubcap](https://hubcapmanifest.com/)** — optional manifest source with your own API key
- **[Ryuu](https://generator.ryuu.lol/)** — optional manifest source with your own API key
- **[Achievement Watcher Next](https://github.com/Shirowwww/Achievement-Watcher-Next)**, the continuation of [Achievement Watcher](https://github.com/xan105/Achievement-Watcher) by xan105 — recommended in the emulator step for achievement notifications

---

<div align="center">

Made with ❤️ and 🦀

</div>
