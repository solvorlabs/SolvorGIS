# 0009 — Target OS matrix, compatibility floors and budget ratification

**Status:** Partially ratified (Windows measured; Linux and macOS pending) · 2026-11-19

## Proposed matrix

| Platform | Floor | Webview | Phase 0 state |
| --- | --- | --- | --- |
| Windows 11 x64 | 22H2+ (tested: Pro 10.0.26200) | WebView2 Evergreen (tested 157.0.4341.60) | **all proofs pass** |
| Ubuntu 24.04 LTS x64 | glibc 2.39 | WebKitGTK 4.1 | packages and core gate pass (0026, 0.2.0); budgets not measured |
| macOS 14+ Apple silicon | 14.0 | WKWebView | CI jobs written, not run |
| macOS 14+ Intel | 14.0 | WKWebView | CI jobs written, not run |

Windows 10 is excluded (end of support). AppImage and DEB ship only where clean-machine tests
confirm the dependencies, including WebKitGTK.

## Reference machine (Phase 0 measurement)

AMD Ryzen 7 9700X (8 cores / 16 threads), 31 GiB RAM, NVMe SSD, NVIDIA RTX 5060 plus AMD
integrated GPU, Windows 11, 120 Hz display at 100% scaling. This exceeds the plan's reference
class (8 logical cores, 16 GiB, integrated GPU). The budgets below are **ratified for Windows
only with that caveat**. They must be re-measured on an integrated-GPU 16 GiB machine before
release.

## Budget ratification

| Budget | Provisional | Measured (Windows) | Decision |
| --- | --- | --- | --- |
| Desktop cold start | ≤ 5 s p95 | 0.49–1.0 s to first rendered map | keep |
| 2D frame p95 | ≤ 25 ms | 8.4 ms (vsync-capped) | keep |
| 3D / split frame p95 | ≤ 40 ms | 8.4 ms (vsync-capped) | keep |
| Main-thread stall | none > 150 ms | 0 | keep |
| 2D memory | ≤ 650 MiB | 297 MiB | keep |
| 3D/split memory | ≤ 1.2 GiB | 1,093 MiB peak | keep; **memory recovery failing** (0008) |
| Base installer | ≤ 150 MiB compressed | 30.7 MiB (Phase 0); 55.3 MiB in Phase 1 with the bundled Delft data set (`.build/evidence/proofs/installer.json` now records the Phase 1 build) | keep |
| Base installed files | ≤ 350 MiB | 125 MiB | keep |
| Warm local route | ≤ 2 s per 100 km route | 1.4–1.7 ms (Delft, about 1 km) | re-measure on the Netherlands country graph (Phase 6) |
| Export memory | 2 GiB job budget | ≤ 45 MiB for 180 MP | keep |
| Hydrology tool pack | — | 425 MiB installer / 1.36 GiB installed | **set a target of ≤ 150 MiB installed** after trimming (0005) |
| Arrow/Parquet pack | — | +64.3 MiB (16.6 MiB zipped) | optional pack |

**Not yet ratified:** country workload budgets (Netherlands and France benchmark manifests),
hosted budgets, and the 50-million-cell raster and million-feature vector jobs. Those need the
Phase 1 pipeline and the hosted worker.
