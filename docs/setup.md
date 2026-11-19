# Developer setup

This walkthrough takes a clean machine to a passing `pixi run test`. Phase 0 verified it on
Windows 11 Pro x64 (build 26200). The macOS and Linux steps are written but have not run yet (see
[Phase 0 evidence](evidence/phase0/README.md#not-yet-verified)).

## 1. Prerequisites

| Tool | Windows (PowerShell) | macOS / Linux (sh) | Why |
| --- | --- | --- | --- |
| Git | `winget install Git.Git` | system package manager | source control |
| C/C++ compiler | Visual Studio 2022+ Build Tools with **Desktop development with C++** and a Windows 10/11 SDK | Xcode Command Line Tools (`xcode-select --install`) / `build-essential` | Rust native crates, routing worker |
| Rust (rustup) | `winget install Rustlang.Rustup`, or run `rustup-init.exe -y` per user | `curl https://sh.rustup.rs -sSf \| sh -s -- -y` | Rust is pinned by `rust-toolchain.toml` (1.100.0) |
| pixi | `iwr -useb https://pixi.sh/install.ps1 \| iex` | `curl -fsSL https://pixi.sh/install.sh \| sh` | pins GDAL/PROJ/GEOS, Cairo, GRASS, CMake, Ninja, Node and pnpm in `pixi.lock` |
| WebView2 runtime | preinstalled on Windows 11 (check: `Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' pv`) | macOS: WKWebView (built in). Linux: `libwebkit2gtk-4.1-dev` and the [Tauri Linux prerequisites](https://v2.tauri.app/start/prerequisites/) | desktop shell |
| Docker | Docker Desktop (WSL 2 backend) | Docker Engine | builds Valhalla graph tiles in the pinned Linux container. Only needed for `build_graphs.py` |

None of these need admin rights except Visual Studio Build Tools and Docker Desktop. On a
clean Windows machine, install those two first.

> **Paths with spaces.** The checkout may live in a path with spaces (this one is
> `C:\Users\pc\Desktop\Solvor GIS`). Native builds still work: `scripts/nativeenv.py` exposes
> the pixi environment through a space-free junction (`%USERPROFILE%\.solvor-build\links`)
> and rewrites `.pc` files, because pkg-config and Rust's `pkg-config` crate split flags on
> whitespace. Build products that need short paths live in `%USERPROFILE%\.solvor-build`
> (override with `SOLVOR_BUILD_ROOT`).

## 2. Clone and bootstrap

```powershell
git clone <repo-url> solvor-gis; cd solvor-gis
pixi install                      # pinned native toolchain (about 2 GB, once)
pixi run bootstrap                # pnpm install --frozen-lockfile, cargo fetch, fixture-sync
```

```sh
git clone <repo-url> solvor-gis && cd solvor-gis
pixi install
pixi run bootstrap
```

`bootstrap` is the last step that needs the network. It fetches about 74 MB of large
fixtures listed in the signed manifest `fixtures/large/manifest.json` and verifies every
digest and the Ed25519 signature.

## 3. One-command fixture test

```powershell
pixi run test
```

This runs ESLint, the TypeScript type checks, contract tests (Ajv), `cargo fmt --check`,
`cargo clippy -D warnings`, the Rust tests (including cross-language contract decoding),
fixture digest verification, the GDAL/PROJ/GEOS toolchain self-test (16 checks) and the
Python proof tests (routing oracle, Cairo export). It sets `CARGO_NET_OFFLINE`, pnpm offline
mode, `PROJ_NETWORK=OFF` and disables GDAL curl, so it passes with networking disabled once
bootstrap has completed.

The routing oracle test needs the routing worker and graphs built once:

```powershell
pixi run -e routing python workers/routing/build.py          # Valhalla 3.9.3, about 10 min on 16 threads
pixi run python pipelines/public-data/build_graphs.py        # Linux container (Docker)
```

## 4. Root targets

`pixi task list` prints them. `pixi run python scripts/solvor.py help` gives the same list
with details.

| Target | What it does |
| --- | --- |
| `pixi run bootstrap` | Install JS deps from the lockfile, fetch Rust crates, verify and fetch fixtures |
| `pixi run dev-web` | Hosted web app dev server (Vite, `development` config) |
| `pixi run dev-desktop` | Tauri shell in dev mode with the native GDAL environment |
| `pixi run test` | All static checks and offline tests (see above) |
| `pixi run fixture-sync` | Verify small fixtures; download and verify large ones from the signed manifest |
| `pixi run bench` | All Phase 0 proofs; writes `docs/evidence/phase0/*.json` |
| `pixi run package-desktop` | Build, test-sign, install, smoke-test and uninstall the desktop installer (Windows in Phase 0) |
| `pixi run python scripts/solvor.py cargo …` | cargo with the native GDAL/Cairo environment |

## 5. Environments and configuration

- `config/{development,staging,production}.toml` hold hosted API settings. `SOLVOR_ENV`
  selects one. Secrets are never committed; each file names the variable that supplies them.
- `apps/web/.env.{development,staging,production}` set the Vite build modes
  (`pnpm --filter @solvor/web build:staging`).
- pixi environments: `default` (GIS toolchain, Node, pnpm, CMake), `routing` (adds the
  Boost/Protobuf build dependencies for Valhalla), `hydrology` (GRASS 8.5 tool pack), `pack`
  (pixi-pack), and the `size-*` environments used for dependency-size measurements.

## 6. Troubleshooting

| Symptom | Fix |
| --- | --- |
| `windows-msvc requires gdal_i.lib` or bindgen enum `u32`/`i32` errors | Build through `scripts/solvor.py cargo …`, which sets `GDAL_LIB_DIR`/`GDAL_VERSION` and uses the prebuilt bindings (decision 0002) |
| `LNK1181: cannot open input file 'intl.lib'` | Stale build-script cache: `pixi run python scripts/solvor.py cargo clean -p cairo-sys-rs -p freetype-sys` |
| Valhalla logs break the routing protocol | The worker sends all logs to stderr. Rebuild with `workers/routing/build.py` |
| Map stays blank in the shell | MapLibre 6 needs `setWorkerUrl()`. It is set in `packages/workspace-ui/src/proof/runner.ts` |
| Running an installer from Git Bash opens the GUI | MSYS rewrites `/S` into a path. Run installers from PowerShell or Python |
