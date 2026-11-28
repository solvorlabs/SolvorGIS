# Contributing to Solvor GIS

Thanks for helping. This guide explains how to report problems, propose changes and get a pull
request merged. By taking part you agree to follow the [code of conduct](CODE_OF_CONDUCT.md).

## Reporting bugs and asking for features

- Search the [existing issues](https://github.com/solvorlabs/SolvorGIS/issues) first.
- For a bug, use the bug report template. Include the version (in the app: **About → Copy
  version details**), your Windows version or Linux distribution, what you did, what you expected and what happened,
  and a screenshot if it helps. **? → Report a problem** in the app prepares a report you can
  review before attaching it.
- For a feature, describe the task you are trying to do, not only the solution.
- Security problems go privately to the address in [SECURITY.md](SECURITY.md), never in a public issue.

## Setting up

Follow [docs/setup.md](docs/setup.md). In short, on Windows 11 or Ubuntu 24.04:

```powershell
pixi install
pixi run bootstrap
pixi run test
```

pixi pins the native toolchain (GDAL, PROJ, GEOS, Cairo, Node and pnpm) and `rust-toolchain.toml`
pins Rust, so everyone builds with the same versions.

## Making a change

1. For anything larger than a small fix, open an issue first so we can agree on the approach.
2. Create a branch from `main`.
3. Keep the change focused: one fix or feature per pull request.
4. Add or update tests:
   - unit and contract tests next to the code;
   - a Playwright step in the matching end-to-end gate when a user-visible workflow changes
     (see [tests/README.md](tests/README.md)).
5. Run the checks before you push:

   ```powershell
   pixi run test                      # formatting, lint, types, unit and offline tests
   pixi run gate-<area>               # the end-to-end gate for the area you changed, when it applies
   ```

6. Update the documentation when behaviour changes: [docs/setup.md](docs/setup.md), the website
   docs in `apps/site/src/pages/docs`, and [CHANGELOG.md](CHANGELOG.md) under "Unreleased".
7. Open a pull request and fill in the template. CI runs the same checks on Windows (and, as
   experimental jobs, on Ubuntu).

## Code style

- **TypeScript and React:** ESLint (`pnpm run lint`) and type checks (`pnpm run typecheck`); both run in `pixi run test`.
- **Rust:** `cargo fmt` and `cargo clippy -- -D warnings` (through
  `pixi run python scripts/solvor.py cargo …`, which sets up the native libraries).
- **Python:** standard library first, type hints where they help, and UTF-8 file I/O.
- **Text the user sees:** plain words and sentence case. Say what happened and what to do next.
  Never claim something works offline, or at all, without a test that shows it.

## Larger decisions

Choices that shape the architecture, data formats or supported platforms are written down as
[decision records](docs/decisions/README.md). If your change alters one, add a new record or update
the existing one in the same pull request.

## Data and licences

- New data sources must have a licence that allows redistribution in packs, or be used online only.
  Record the attribution in the source metadata so it reaches exports and printed maps.
- New native dependencies must be added through `pixi.toml`, and their licences checked with
  `pixi run python scripts/licences.py`.

## Licence of contributions

Solvor GIS is released under the [MIT License](LICENSE). By submitting a contribution you agree that
it is licensed under the same terms.
