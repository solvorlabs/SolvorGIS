# Phase 7 final navigation test — protocol

**Status: pending.** This test needs five human participants and has **not** been run. Nothing
in this repository claims a result for it, and the exit gate records it as an open item.

The Phase 1 test ([../phase1/navigation-test.md](../phase1/navigation-test.md)) checked where
people *expect* actions before the panels existed. This final test runs the same kind of tasks
on the shipped build (desktop installer or hosted web app, with the example project). It also
covers the panels added since Phase 1, including the offline actions.

## Participants

Same recruiting as Phase 1:
- 5 people from outside the team;
- at least 2 weekly desktop GIS users;
- at least 2 people who have never used GIS;
- at least 1 keyboard-only or screen-reader user.

Sessions are 35 minutes and moderated, with consent to record.

## Tasks (in order; no help unless the participant is stuck for 2 minutes)

| # | Task as read to the participant | Success = | Where it lives |
| --- | --- | --- | --- |
| 1 | "Show the satellite picture behind the map." | Imagery basemap active | Layers → Basemap |
| 2 | "Colour the buildings by their type." | Categorized style on *class* | Layers → Buildings → Style |
| 3 | "Show the building names on the map, but only when zoomed in." | Label template with a from-zoom | Layers → Buildings → Labels |
| 4 | "Compare the June and September satellite images side by side, moving together." | Split view on, panes linked, one image per pane | ◫ Compare |
| 5 | "Show only the houses on the map, using the chart." | Bar clicked, chip shows the filter | ▥ Dashboard |
| 6 | "Remove that filter again." | Chip reset | Filter chip |
| 7 | "Print this map on A3 with a legend and a scale bar, as a PDF." | A3 layout exported to PDF | Share → Open print layout, or ⎙ |
| 8 | "Give a colleague the legend as a picture for a report." | Legend SVG downloaded | Share → Styles, legend and attribution |
| 9 | "Make this project usable without internet on your laptop." | Offline package started | Offline (Alt+7) |
| 10 | "Find out where the help for printing is." | Help panel, Print and export topic | ? Help |
| 11 | Keyboard-only participant: tasks 2, 5 and 7 without a mouse | Completed | — |

After the tasks, run the SUS questionnaire and three open questions:
- "What was hardest to find?"
- "What did you expect to be somewhere else?"
- "Did the printed map look like the screen?"

## Pass criteria

- Tasks 1–8: each completed by at least 4 of 5 participants without help.
- Tasks 9–10: the first click is in the right top-level area for at least 4 of 5.
- The keyboard-only participant completes task 11.
- Median SUS ≥ 70.

## Recording results

Record per participant:
- an anonymous ID and background group;
- per task: success, time, first click and notes;
- the SUS score.

Keep the raw notes outside the repository. Commit only an aggregated `navigation-test.json`
next to this file, and update the gate table in [README.md](README.md).

## Automated proxy (not a substitute)

The exit gate's `web-phase7` and `desktop-phase7` specs reach tasks 1–8 through the visible
controls (test IDs and accessible names). This shows that every task can be completed in the
shipped navigation. It says nothing about whether people find it.
