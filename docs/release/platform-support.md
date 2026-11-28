# Platform support

Solvor GIS 0.1.0.

## Desktop

| Platform | Status | Package |
| --- | --- | --- |
| Windows 11 x64 | **Supported.** Every release gate runs on it. | Signed NSIS installer, per user (no administrator rights); offline installer that carries the WebView2 runtime |
| Windows 10 x64 (22H2) | Expected to work, not tested for this release | Same installers |
| Ubuntu 24.04 LTS x64 (AppImage, DEB) | **Not supported in this release.** Linux builds compile in CI, but no clean-machine test has passed, including the webview dependencies. | — |
| macOS 14+ (Apple silicon, Intel) | **Not supported in this release.** No notarized build, and no Apple test machines. | — |

**Runtime prerequisites (Windows)**
- **Microsoft Edge WebView2 Runtime.** It is included with Windows 11. The standard installer
  downloads it when missing; the offline installer carries it.
- Nothing else. GDAL, PROJ, GEOS, Cairo and the routing engine ship inside the installer, so no
  PATH entries or separate runtimes are needed. Clean installs are tested with PATH limited to the
  Windows system folders.

**Signing.** The installer and the app executable carry an Authenticode signature. This build is
signed with a *test* certificate ("Solvor GIS Test Signing"), so Windows SmartScreen warns when it
is installed. A public release needs a code-signing certificate from a trusted authority (see
[known gaps](known-gaps.md)). Updates, tool packs and data packs carry separate signatures
(minisign and Ed25519) that the app checks before using them, whatever certificate signed the
installer.

**Upgrades and going back**
- Updates are checked only when you ask (About → Check for updates) and verified before they install.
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
