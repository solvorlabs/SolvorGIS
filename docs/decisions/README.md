# Decision records

Each record states the decision, the evidence behind it (benchmark or delivery reason) and
what would make us revisit it. Measurements are in [`docs/evidence/phase0`](../evidence/phase0/README.md).

| # | Decision | Status |
| --- | --- | --- |
| [0001](0001-repository-and-pinning.md) | Repository layout, pinned toolchains and root targets | Accepted |
| [0002](0002-native-gis-toolchain.md) | Native GIS toolchain from conda-forge via pixi; driver set and pack boundaries | Accepted (Windows measured) |
| [0003](0003-fixtures.md) | Fixture set, signed large-file manifest, live canaries | Accepted |
| [0004](0004-routing.md) | Valhalla library worker; Linux-built graphs; exact matrix; isochrone semantics | Accepted (Windows measured) |
| [0005](0005-hydrology.md) | GRASS r.watershed as an optional, separately distributed tool pack | Accepted with conditions |
| [0006](0006-print-export.md) | Cairo print scene renderer; bounded-band raster output | Accepted (Windows measured) |
| [0007](0007-scratch-and-recovery.md) | Workspace layout, scratch disposal and crash recovery | Accepted (design) |
| [0008](0008-desktop-shell.md) | Tauri 2 + system webview; native raster tile path; offline enforcement; signing | Accepted for Windows; Linux/macOS pending |
| [0009](0009-platform-matrix-and-budgets.md) | Target OS matrix, floors and budget ratification | Partially ratified |
| [0010](0010-offline-packs.md) | Download pack model and source delivery paths | Accepted (design + measured sources) |
