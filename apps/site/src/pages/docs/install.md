---
layout: ../../layouts/Doc.astro
title: Install
description: Install Solvor GIS on Windows, with or without a connection; updates, uninstalling and where your data lives.
---

# Install

## Windows 11 (x64)

1. Download the installer from the [download page](/download/#desktop) and check its SHA-256
   (`Get-FileHash .\Solvor-GIS_0.1.0_x64-setup.exe`).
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

## Updates

**About → Check for updates** looks for a newer version, only when you ask. Updates are signed and
verified before they install. If an update fails, the installed version stays as it was. Older
installers stay on the download page, so you can always go back.

## Where your data lives

| What | Where |
| --- | --- |
| Projects, imported layers, region packs, offline basemaps | `%APPDATA%\dev.solvor.desktop\workspace` (per user) |
| Exports and package files you save | your Downloads folder, under `Solvor GIS exports`, unless you choose another folder |

Each project keeps its history, and a backup copy is made before it is upgraded to a newer project
format.

## Uninstall

Use **Settings → Apps → Installed apps → Solvor GIS → Uninstall**. The program files are removed;
your projects and region packs in `%APPDATA%\dev.solvor.desktop` stay, in case you reinstall. Delete that
folder to remove them too.
