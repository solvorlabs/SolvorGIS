# Known gaps (0.3.0)

What this release does not yet do or prove, so nobody has to find out the hard way. Each item
names what would close it.

## Release blockers for a public release

| Gap | Effect | To close |
| --- | --- | --- |
| Test code-signing certificate | Windows SmartScreen warns on install; the publisher shows as "Solvor GIS Test Signing" | A trusted Authenticode certificate (OV/EV, or Azure Trusted Signing) and a re-signed installer |
| Desktop memory above the provisional budget | About 700 MiB with the example project in 2D (budget 650 MiB), about 1.3 GiB in 3D (budget 1.2 GiB; 1.7 GiB in 0.2.0), without a debugger attached. Roughly 300 MiB is the WebView2 GPU process | Reduce resident tiles and textures further, or record a reasoned change to the provisional budget (decision 0025) |
| No cloud staging | Staging runs on the reference machine (`scripts/staging.py`) | A cloud account and DNS name; the same `migrate` step, service account, cache rules and alerts |

## Not tested in this release

- **Linux 0.3.0 packages.** They are not built yet: Linux stays on 0.2.0 until the `.deb` and
  AppImage are built and pass the Linux desktop gate on Ubuntu 24.04.
- **0.3.0 region packs in earlier apps.** The packs were tested with 0.3.0 only; the download page
  says to update the app first. An earlier pack (Luxembourg City 2026.11.27, from 0.1.0) passes the
  offline walkthrough on the installed 0.3.0 app.

- **macOS.** No supported packages (see [platform support](platform-support.md)).
- **Linux beyond Ubuntu 24.04 x64.** Other distributions, ARM, Wayland sessions and real GPUs are
  not tested: the Linux desktop gate ran under Xvfb with Mesa software rendering. There is no RPM,
  Flatpak or apt repository, and the packages carry no distribution signature (check the SHA-256).
- **Most area gates on Linux.** Only the core workflow has a Linux desktop gate
  (`pixi run gate-linux-desktop`: example project, layers, identify, box selection against the
  engine, search, directions, drive-time area, measurement, DEM sample, 3D terrain, PDF/PNG
  export, JPEG2000, save and reopen, offline in a network namespace; an online check). The data,
  analysis, imagery, terrain, location, cartography and release gates attach to WebView2 and run
  on Windows only; porting them to WebDriver would close this.
- **Linux performance budgets.** Start-up, frame times and memory were not measured on Linux.
- **The Linux packages in CI.** The `installer-smoke` Linux job was written but has not run on
  GitHub (Actions are blocked by billing). The packages were built and tested on one Ubuntu 24.04
  machine.
- **A Linux in-app update.** The AppImage's update file is signed, but updating from 0.2.0 to a
  later AppImage cannot be tested until a later release exists. A `.deb` is never updated from
  inside the app; it says so and points to the download page.
- **The Windows offline installer on a computer without WebView2.** It was built and install-tested
  on a machine that already has WebView2, so its bundled WebView2 setup has not run yet.
- **Firefox.** Playwright's Firefox build does not start on the reference machine, because Windows
  reports that a Visual C++ runtime is missing. Installing it needs an administrator, then
  `--project matrix-firefox` can run.
- **Real Safari and iOS devices.** WebKit and iPhone emulation pass the release matrix; real devices
  were not available.
- **Screen readers.** Automated accessibility scans (axe, WCAG 2.1 A/AA) pass and keyboard use is
  tested, but no person has tested with NVDA, Narrator or VoiceOver.
- **The 5-person navigation test** (`docs/release/navigation-test.md`).
- **The offline walkthrough with an OS-level network block.** It passes with the app's offline
  switch and a dead proxy. The run with Windows Firewall rules needs an administrator prompt.
- **Upgrade across a project-format change between released versions.** This is the first release,
  so there is no earlier installer to upgrade from. Migrations (formats 1 to 5, with a backup copy)
  and newer-format read-only opening are tested in the project store and the hosted API.
  Re-installing over an existing installation is tested.

## Coverage and behaviour gaps

- **Region packs are built by a maintainer**, not inside the app. Users install them from a file;
  outside installed regions the app uses online services (decision 0024). A region must fit in one
  Geofabrik extract, or the extract is named explicitly.
- **The country pack** (the Netherlands) carries imagery and elevation only for an area around
  Utrecht, as the plan's benchmark workspace describes. The basemap, search, routing and population
  are country-wide.
- **Online services have fair-use limits** (FOSSGIS routing, Overpass, Photon, WorldPop). The app
  queues requests and says when a service is busy, but it cannot guarantee availability.
- **Population detail online** (outside installed regions) is the total only. Female, male, age
  groups and density need an installed region pack.
- **Chains and batches with online steps** run one step at a time outside installed regions.
- **WMS/XYZ service layers are not printed** (they are skipped with a note on the layout).
- **GML-only WFS** services are refused. **Scheduled service refresh** runs only while a project is
  open.
- **Copernicus Data Space asset downloads** need the user's own account (refused with a message);
  search works without one.
- **GeoParquet in the desktop packages.** GDAL's Arrow/Parquet plugin is an optional pack
  (decision 0002) that is not distributed yet, so neither the Linux packages nor the Windows
  installer can import GeoParquet (JPEG2000 works on both: its plugin is bundled).
- **The Linux AppImage is large** (about 190 MB): it carries WebKitGTK and GTK, and the AppImage
  tool copies the GIS libraries next to it a second time.
- **Linux print output uses the system Cairo** (1.18.0 on Ubuntu 24.04) rather than the pinned
  1.18.6 used by the tests and the hosted server. Exports are read back by the Linux gate, but
  pixel parity of PNG exports between Linux desktop and hosted is not tested.
- **No Linux server bundle.** The self-hosting guide builds the server from source on Ubuntu; a
  binary bundle needs a database-backed smoke test first.
