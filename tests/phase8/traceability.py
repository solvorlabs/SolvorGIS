"""Release traceability audit (Phase 8).

Reads the release traceability matrix in IMPLEMENTATION_PLAN.md and, for each of the 181 listed
capabilities, finds its proof:

- the case row in the owning phase's evidence README ("Requirement coverage" table);
- that phase's exit gate result (docs/evidence/phaseN/exit-gate.json, "passed");
- a feature-level assertion: the capability named in the case evidence, or an explicit entry in
  docs/release/feature-evidence.json (feature -> where its assertion is).

Writes docs/release/acceptance.json and docs/release/acceptance.md, and prints the gaps.
Exit code 0 only when every capability has a case row in a passing gate and a named assertion.
"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PLAN = ROOT / "IMPLEMENTATION_PLAN.md"
OUT = ROOT / "docs" / "release"
EXPLICIT = OUT / "feature-evidence.json"


def split_features(cell: str) -> list[str]:
    cell = cell.strip()
    if cell in ("", "—", "-"):
        return []
    return [f.strip() for f in cell.split(",") if f.strip()]


def matrix() -> list[dict]:
    text = PLAN.read_text(encoding="utf-8")
    body = text[text.index("## Release traceability matrix"):]
    rows = []
    for line in body.splitlines():
        m = re.match(r"^\|\s*([A-Z]+-\d{2})\s*\|\s*(\d)\s*\|(.*?)\|(.*?)\|(.*)\|\s*$", line)
        if m:
            rows.append({
                "case": m.group(1),
                "phase": int(m.group(2)),
                "p0": split_features(m.group(3)),
                "p1": split_features(m.group(4)),
                "acceptance": m.group(5).strip(),
            })
    return rows


def coverage_rows(phase: int) -> dict[str, str]:
    p = ROOT / "docs" / "evidence" / f"phase{phase}" / "README.md"
    if not p.exists():
        return {}
    text = p.read_text(encoding="utf-8")
    if "## Requirement coverage" not in text:
        return {}
    sect = text[text.index("## Requirement coverage"):]
    nxt = sect.find("\n## ", 5)
    sect = sect if nxt < 0 else sect[:nxt]
    out: dict[str, str] = {}
    for line in sect.splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) >= 3 and re.match(r"^[A-Z]+-\d{2}", cells[0]):
            for cid in expand(cells[0]):
                out[cid] = " | ".join(cells[1:])
    return out


def expand(ids: str) -> list[str]:
    """'EO-01' -> ['EO-01']; 'EO-01–03' -> ['EO-01', 'EO-02', 'EO-03']; 'MAP-01, MAP-02' -> both."""
    out = []
    for part in re.split(r"[,/]\s*", ids):
        m = re.match(r"([A-Z]+)-(\d{2})(?:\s*[–-]\s*(?:[A-Z]+-)?(\d{2}))?", part.strip())
        if not m:
            continue
        a = int(m.group(2))
        b = int(m.group(3) or a)
        out += [f"{m.group(1)}-{n:02d}" for n in range(a, b + 1)]
    return out


def gate(phase: int) -> bool | None:
    p = ROOT / "docs" / "evidence" / f"phase{phase}" / "exit-gate.json"
    if not p.exists():
        return None
    return bool(json.loads(p.read_text(encoding="utf-8")).get("passed"))


STOP = {"support", "import", "integration", "analysis", "tool", "tools", "data", "map", "the", "and", "of", "based", "rendering"}


def named(feature: str, text: str) -> bool:
    """True when the evidence text names the feature (all its distinctive words appear)."""
    t = text.lower()
    words = [w for w in re.findall(r"[a-z0-9]+", feature.lower()) if w not in STOP and len(w) > 2]
    if not words:
        return feature.lower() in t
    return all(re.search(rf"\b{re.escape(w[:max(4, len(w) - 2)])}", t) for w in words)


def check_pointer(ex: dict) -> str | None:
    """An explicit assertion names a file and a string in it (a test name, a gate check): both must exist."""
    f = ROOT / ex.get("file", "")
    if not ex.get("file") or not f.is_file():
        return f"file not found: {ex.get('file')}"
    want = ex.get("contains", "")
    if want and want not in f.read_text(encoding="utf-8", errors="replace"):
        return f"'{want}' not in {ex['file']}"
    for more in ex.get("also", []):
        bad = check_pointer(more)
        if bad:
            return bad
    return None


def main() -> int:
    rows = matrix()
    explicit: dict[str, dict] = json.loads(EXPLICIT.read_text(encoding="utf-8")) if EXPLICIT.exists() else {}
    feats = []
    for r in rows:
        cov = coverage_rows(r["phase"])
        ev = cov.get(r["case"])
        g = gate(r["phase"])
        for prio, names in (("P0", r["p0"]), ("P1", r["p1"])):
            for f in names:
                ex = explicit.get(f)
                bad = check_pointer(ex) if ex else None
                status = (
                    "missing-case" if ev is None
                    else "gate-failed" if not g
                    else "bad-pointer" if bad
                    else "named" if (ex or named(f, ev))
                    else "case-only"
                )
                feats.append({
                    "feature": f,
                    "priority": prio,
                    "case": r["case"],
                    "phase": r["phase"],
                    "gatePassed": g,
                    "caseEvidence": ev,
                    "assertion": ex,
                    "status": status,
                    **({"problem": bad} if bad else {}),
                })
    p0 = sum(1 for f in feats if f["priority"] == "P0")
    p1 = len(feats) - p0
    by = {s: [f for f in feats if f["status"] == s] for s in ("named", "case-only", "missing-case", "gate-failed", "bad-pointer")}
    OUT.mkdir(parents=True, exist_ok=True)
    summary = {"features": len(feats), "p0": p0, "p1": p1, "cases": len(rows), **{k: len(v) for k, v in by.items()}}
    (OUT / "acceptance.json").write_text(json.dumps({"summary": summary, "features": feats}, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")

    lines = [
        "# Release acceptance record",
        "",
        "Generated by `pixi run python tests/phase8/traceability.py` from the traceability matrix in",
        "[IMPLEMENTATION_PLAN.md](../../IMPLEMENTATION_PLAN.md), the phase evidence READMEs and their exit gates.",
        "",
        f"**{len(feats)} capabilities** ({p0} P0, {p1} P1) in {len(rows)} cases. "
        f"Named assertion: {len(by['named'])}. Case evidence only: {len(by['case-only'])}. "
        f"No case evidence: {len(by['missing-case'])}. Gate not passed: {len(by['gate-failed'])}. Broken pointers: {len(by['bad-pointer'])}.",
        "",
        "| Capability | Priority | Case | Phase | Gate | Assertion |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for f in feats:
        where = f"{f['assertion']['where']} (`{f['assertion']['file']}`)" if f["assertion"] else ("named in the case evidence" if f["status"] == "named" else f["status"])
        lines.append(f"| {f['feature']} | {f['priority']} | {f['case']} | {f['phase']} | {'pass' if f['gatePassed'] else 'missing' if f['gatePassed'] is None else 'FAIL'} | {where} |")
    (OUT / "acceptance.md").write_text("\n".join(lines) + "\n", encoding="utf-8")

    print(json.dumps(summary))
    for s in ("missing-case", "gate-failed", "bad-pointer", "case-only"):
        for f in by[s]:
            print(f"{s:13} {f['case']:12} {f['priority']} {f['feature']}{'  ' + f['problem'] if f.get('problem') else ''}")
    ok = len(feats) == 181 and p0 == 106 and p1 == 75 and len(by["named"]) == len(feats)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
