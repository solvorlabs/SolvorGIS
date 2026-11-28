# Platform support

Solvor GIS 0.2.0. Platforms are released separately: the Linux packages are 0.2.0, and the
Windows installer stays at 0.1.0 until its 0.2.0 build.

## Desktop

| Platform | Status | Package |
| --- | --- | --- |
| Windows 11 x64 | **Supported** (0.1.0). Every release gate runs on it. | Signed NSIS installer, per user (no administrator rights); offline installer that carries the WebView2 runtime |
| Windows 10 x64 (22H2) | Expected to work, not tested for this release | Same installers |
| Ubuntu 24.04 LTS x64 | **Supported** (0.2.0). `pixi run test`, the toolchain proofs that apply and the Linux desktop gate (installed `.deb` and AppImage, core workflow offline in a network namespace, online check) pass on it. The other area gates (`gate-<area>`) are Windows-only. | `.deb` (system WebKitGTK 4.1, installed with apt, needs sudo); AppImage (carries its own WebKitGTK, no installation) |
| Other Linux x64 with glibc 2.39+ and WebKitGTK 4.1 (Debian 13, Fedora 40+, newer Ubuntu) | Expected to work, not tested. No RPM or Flatpak | AppImage; `.deb` on Debian-based systems |
| Linux arm64 | Not available | — |
| macOS 14+ (Apple silicon, Intel) | **Not supported in this release.** No notarized build, and no Apple test machines. | — |

**Runtime prerequisites (Windows)**
- **Microsoft Edge WebView2 Runtime.** It is included with Windows 11. The standard installer
  downloads it when missing; the offline installer carries it.
- Nothing else. GDAL, PROJ, GEOS, Cairo and the routing engine ship inside the installer, so no
  PATH entries or separate runtimes are needed. Clean installs are tested with PATH limited to the
  Windows system folders.

**Runtime prerequisites (Linux)**
- **`.deb`:** WebKitGTK 4.1 and GTK 3 from the distribution (`libwebkit2gtk-4.1-0`,
  `libgtk-3-0`); apt installs them. GDAL, PROJ, GEOS, their data and the routing engine ship in
  `/usr/lib/Solvor GIS/`; Cairo, FreeType and the rest of the desktop stack come from the system
  (decision [0026](../decisions/0026-linux-desktop.md)). The package installs system-wide and
  needs sudo.
- **AppImage:** carries its own WebKitGTK and GTK; needs glibc 2.39 or later and FUSE 2 to start
  (`sudo apt install libfuse2t64` on Ubuntu 24.04), or `--appimage-extract-and-run`.
- The installed app is tested with the build machine's pixi environment hidden and a minimal
  environment, so it uses only what the package installed.

**Signing.** The Windows installer and the app executable carry an Authenticode signature. This build is
signed with a *test* certificate ("Solvor GIS Test Signing"), so Windows SmartScreen warns when it
is installed. A public release needs a code-signing certificate from a trusted authority (see
[known gaps](known-gaps.md)). Updates, tool packs and data packs carry separate signatures
(minisign and Ed25519) that the app checks before using them, whatever certificate signed the
installer. The Linux packages are not signed with a distribution key (there is no apt
repository); check them against the SHA-256 on the download page. The AppImage's update file is
signed with the updater key.

**Upgrades and going back**
- Updates are checked only when you ask (About → Check for updates) and verified before they install.
- On Linux, only the AppImage updates itself. A `.deb` install says so and points to the
  download page; install the next `.deb` with apt.
- A failed update leaves the installed version as it was.
- Each release folder keeps the previous signed installer.
- A project saved by a newer version opens read-only in an older one, and is never overwritten.
- Before a project is migrated to a newer format, a backup copy is kept next to it
  (`project.sqlite.bak-v<N>`).

## Hosted web app

| Browser | Status |
| --- | --- |
| Microsoft Edge (latest stable, Chromium) | Supported; release matrix passes |
| Google Chrome (latest stable) | Supported; release matrix passes |
| Safari (WebKit) | Supported; the release matrix passes on WebKit, Safari's engine. Real Safari on macOS was not tested. |
| Firefox (latest stable) | Expected to work; **not tested for this release** (the test browser could not start on the reference machine) |
| Android Chrome (phones) | Supported; release matrix passes on emulated phones with touch |
| iOS Safari (iPhone) | Supported on WebKit emulation; real devices not tested |

The release matrix covers, in each supported browser:
- sign up and the example project;
- the map draws with WebGL and answers a click or tap;
- search and the main panels;
- keyboard-only use with visible focus;
- save and reload, publish, and open the public viewer;
- an automated accessibility scan (WCAG 2.1 A/AA) with no serious or critical issue;
- no horizontal scrolling on phones;
- a sharp map on high-DPI screens.

## Reference machine

All budgets and gates were measured on one Windows 11 Pro machine with 16 logical CPUs, 32 GB of
RAM, an NVMe SSD and integrated graphics (details in `.build/evidence/release/budgets.json`).
The Linux packages were built and tested on Ubuntu 24.04.5 LTS (kernel 7.0, 16 logical CPUs,
31 GB of RAM, WebKitGTK 2.52.6) under Xvfb with Mesa software rendering; the Windows budgets were
not re-measured on Linux.
