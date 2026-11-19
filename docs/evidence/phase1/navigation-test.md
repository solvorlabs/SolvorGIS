# Phase 1 navigation test — protocol

**Status: pending.** This test needs five human participants and has **not** been run. Nothing
in this repository claims a result for it. The exit gate records it as an open item.

The plan asks for *"the first navigation test with a paper or interactive prototype of the
remaining modules"*. The goal is to find out whether people can find their way around the
workspace before Phases 2–8 fill in the remaining panels. Usability of the finished features
is not the goal.

## Participants

* 5 people, recruited outside the team: at least 2 who use desktop GIS weekly (QGIS/ArcGIS),
  at least 2 who have never used GIS software, and at least 1 who mainly uses the keyboard or a
  screen reader.
* 30 minutes each, moderated, remote or in person. Consent to record the screen and the voice.

## Material

* The **interactive prototype** is the Phase 1 build itself (desktop installer or hosted web
  app) with the example project. The Analyze panel already shows disabled prototype entries
  for the later analysis and routing tools (buffer, clip, raster calculator, route, service
  area and so on). Import and print have no entry yet, so tasks 7 and 9 test where people
  *expect* them. A clickable mock-up with the same entries works as well.
* One printed task card per task. The moderator does not show the user interface vocabulary
  before the session.

## Tasks (in order; no help unless the participant is stuck for 2 minutes)

| # | Task as read to the participant | Success = | Measures |
| --- | --- | --- | --- |
| 1 | "Show the satellite picture behind the map." | Imagery basemap is active | time, first click |
| 2 | "Add the roads to the map and put them above the buildings." | Roads layer is on top | time, wrong paths |
| 3 | "Make the buildings see-through." | Buildings opacity is below 100% | time |
| 4 | "Find out what this building is." (moderator points) | Popup shows its attributes | time |
| 5 | "Select every shop inside this area." (moderator draws on paper) | Polygon or box selection of POIs | time, tool chosen |
| 6 | "How far is it from the station to the market square?" | Distance measured, within 10% | time |
| 7 | "Where would you go to load your own spreadsheet of addresses?" (Phase 2) | Points to Browse Data | first click |
| 8 | "Where would you go to work out a 10-minute walking area?" (Phase 6) | Points to Analyze | first click |
| 9 | "Where would you go to print this map on A3?" (Phase 7) | Points to Share | first click |
| 10 | "Send this map to someone who has no account." (hosted only) | Publishes with consent, copies link | time, consent understood (asked afterwards) |
| 11 | Keyboard-only participant: tasks 2, 3 and 6 without a mouse | Completed | time, blockers |

After the tasks: a SUS questionnaire and three open questions ("What was hardest to find?",
"What did you expect to be somewhere else?", "Would you trust the 'publish' step?").

## Pass criteria for the gate

* Tasks 1–6: each one is completed by at least 4 of 5 participants without help.
* Tasks 7–9: the first click is in the right top-level area for at least 3 of 5. If not, the
  navigation model (0014) is revised before Phase 2.
* No participant publishes a map without understanding that it becomes public (task 10 question).
* Median SUS ≥ 70.

## Recording results

For each participant: an anonymous ID, the background group, and per task the success,
the time, the first click and any notes. Also record the SUS score and the issues found.
Store the raw notes outside the repository. Commit only an aggregated `navigation-test.json`
next to this file and update the exit-gate table in [README.md](README.md).
