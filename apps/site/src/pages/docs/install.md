---
layout: ../../layouts/Doc.astro
title: Install
description: Install Solvor GIS on Windows or Linux, with or without a connection; updates, uninstalling and where your data lives.
---

# Install

## Windows 11 (x64)

1. Download the installer from the [download page](/download/#desktop) and check its SHA-256
   (`Get-FileHash .\Solvor-GIS_0.2.0_x64-setup.exe`).
2. Run it. It installs for your user only, so no administrator rights are needed. It takes about a
   minute and uses about 280 MB of disk.
3. If Windows SmartScreen says the publisher is unknown, choose **More info → Run anyway**. This
   build is signed with a test certificate; a trusted one comes later.
4. Start **Solvor GIS** from the Start menu.

The first launch opens the start screen. **Open the example project** works immediately, with no
connection and no account: it uses a small region (Delft, the Netherlands) that ships with the app.

### Computers without internet

Windows 11 includes the Microsoft Edge WebView2 runtime that Solvor GIS uses to draw its window. If a
computer lacks it and has no connection, use the **offline installer**, which carries WebView2.
Copy the installer and any [region packs](/download/#regions) onto a USB stick, then install on
the offline computer.

## Linux (x64)

Two packages are on the [download page](/download/#desktop): a **.deb** for Ubuntu 24.04 and
later, and an **AppImage** that runs without installing. Both work offline from the first
launch, with the example region built in. Other distributions with glibc 2.39 or later are
expected to work but are not tested.

### .deb (Ubuntu 24.04 and later)

1. Download the `.deb` and check its SHA-256: `sha256sum Solvor-GIS_0.2.0_amd64.deb`.
2. Install it with apt, which also installs the WebKitGTK and GTK packages it needs:
   `sudo apt install ./Solvor-GIS_0.2.0_amd64.deb`. It uses about 330 MB of disk.
3. Start **Solvor GIS** from the applications menu, or run `solvor-desktop` in a terminal.

### AppImage

1. Download the `.AppImage` and check its SHA-256.
2. Make it executable and run it:
   `chmod +x Solvor-GIS_0.2.0_amd64.AppImage` then `./Solvor-GIS_0.2.0_amd64.AppImage`.
3. AppImages need FUSE 2. On Ubuntu 24.04 install it once with `sudo apt install libfuse2t64`, or
   start the file with `--appimage-extract-and-run`.

The AppImage carries its own WebKitGTK, so it does not need the system's. Keep it anywhere, for
example in `~/Applications`.

### Computers without internet (Linux)

Copy the `.deb` or the AppImage and any [region packs](/download/#regions) onto a USB stick. The
AppImage needs nothing else. The `.deb` needs WebKitGTK and GTK from the distribution; on a
computer that has never had them, use the AppImage, or install those packages from local media.

## Updates

**About → Check for updates** looks for a newer version, only when you ask. Updates are signed and
verified before they install. If an update fails, the installed version stays as it was. Older
installers stay on the download page, so you can always go back.

On Linux, the AppImage updates itself the same way. A .deb is not updated from inside the app:
download the next .deb and install it with `sudo apt install ./<file>.deb`. Your projects are kept.

## Where your data lives

| What | Where |
| --- | --- |
| Projects, imported layers, region packs, offline basemaps (Windows) | `%APPDATA%\dev.solvor.desktop\workspace` (per user) |
| The same on Linux | `~/.local/share/dev.solvor.desktop/workspace` (per user; `$XDG_DATA_HOME` if set) |
| Exports and package files you save | your Downloads folder, under `Solvor GIS exports`, unless you choose another folder |

Each project keeps its history, and a backup copy is made before it is upgraded to a newer project
format.

## Uninstall

**Windows:** use **Settings → Apps → Installed apps → Solvor GIS → Uninstall**. The program files
are removed; your projects and region packs in `%APPDATA%\dev.solvor.desktop` stay, in case you
reinstall. Delete that folder to remove them too.

**Linux:** remove the .deb with `sudo apt remove solvor-gis`, or delete the AppImage file. Your
projects and region packs in `~/.local/share/dev.solvor.desktop` stay; delete that folder to
remove them too.
