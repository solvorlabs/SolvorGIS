# 0014 — Responsive layout and keyboard access

**Status:** Accepted (automated checks; the human navigation test is pending) · 2026-11-19

## Layout

| Width | Layout |
| --- | --- |
| ≥ 1280 px | Layers rail on the left, the task panel docked on the right, map in the middle |
| 768–1279 px | Narrower rail. The task panel overlays the map from the right (one panel at a time) |
| < 768 px | Map first. Layers open as a drawer; the task panel is a bottom sheet (≤ 62% height); search and primary navigation wrap to their own rows; map tools move to the bottom. The public viewer closes the layer drawer by default |

The public viewer uses the same components in read-only mode. The exit gate opens it in an
anonymous 375×812 touch browser context. It checks that the layer drawer starts closed and
the page has no horizontal scroll, that the layer toggle and identify work, and that the
private API stays closed.
Color schemes follow `prefers-color-scheme`; motion follows `prefers-reduced-motion`.

## Keyboard

| Key | Action |
| --- | --- |
| `Ctrl/⌘ K` | Command palette (search places, coordinates, commands); ↑/↓/Enter/Esc |
| `Alt 1–5` | Browse Data, Layers, Inspect, Analyze, Share |
| `Esc` | Close the command palette, then leave the current tool, then close the popup, then the panel (one step per press) |
| Map canvas focused: arrows, `+`/`-` | Pan and zoom (MapLibre keyboard handler) |
| Drawing tools, canvas focused: `Space` / `Enter` / `Backspace` | Add a vertex at the map centre / finish / remove the last vertex |

Every tool button has an accessible name, and the layer tree is a labelled list. Each layer
row has named visibility, opacity and move up/down controls, so reordering never needs a
drag. Mode changes and results are announced through a polite live region. Coordinate entry
accepts decimal degrees, DMS and `lat, lon` / `lon, lat` with hemisphere letters.

## Why

The Phase 1 requirement is a shared map that works in a narrow browser and a workspace usable
without a pointer. The e2e suite drives the measurement and elevation tools with the keyboard
path, so it cannot regress silently.

## Open

* The first **navigation test** (plan, Phase 1 exit gate) needs five human participants. The
  protocol is in [navigation-test.md](../evidence/phase1/navigation-test.md). It has not run yet.
* Screen-reader passes (NVDA, VoiceOver) are scheduled with the Phase 9 accessibility audit.
