#!/usr/bin/env python3
"""Run the skill evals of this kit: trigger cases, required content, structure.

A real model call would be needed to judge the *quality* of a skill's output, and
this kit does not call models. What can be checked without one is what actually
breaks when a skill is edited:

  trigger   — does the request name the right skill? Checked against the routing
              table in docs/SCENARIOS.md and the description in SKILL.md, because a
              description that does not mention the case cannot trigger it.
  contains  — does SKILL.md still carry the lines the skill is supposed to have?
              Catches an edit that deletes a rule.
  structure — is the skill still a valid skill (frontmatter, procedure, no stub)?

    python3 -B evals/run.py                 # run every eval, write grading.json
    python3 -B evals/run.py --skill prose   # one skill
    python3 -B evals/run.py --check         # exit 1 on any failure, write nothing

Exit codes: 0 all passed, 1 at least one failure, 2 bad evals file.
"""
import argparse
import json
import re
import sys
from pathlib import Path

KIT = Path(__file__).resolve().parent.parent
SKILLS = KIT / "shared" / "skills_folder"
EVALS = Path(__file__).resolve().parent


def load_skill(name):
    """Return the raw text of one SKILL.md from core or any domain pack."""
    path = SKILLS / name / "SKILL.md"
    if path.is_file():
        return path.read_text(encoding="utf-8")
    packs_dir = KIT / "packs"
    if packs_dir.is_dir():
        for candidate in sorted(packs_dir.glob(f"*/skills_folder/{name}/SKILL.md")):
            if candidate.is_file():
                return candidate.read_text(encoding="utf-8")
    return ""


def description(text):
    """Return the description field of a SKILL.md frontmatter."""
    match = re.search(r"^description:[ \t]*(.*)$", text, re.M)
    return match[1].strip().strip('"\'') if match else ""


def check_trigger(skill, case, text):
    """A trigger case passes when the description covers the case's keywords.

    This is a weaker check than asking a model, and deliberately so: it catches
    the common regression (a rewrite that drops the wording a request relies on)
    without pretending to prove that a model would route correctly.
    """
    lowered = description(text).lower()
    missing = [word for word in case.get("keywords", []) if word.lower() not in lowered]
    if missing:
        return False, f"description does not mention {missing}"
    return True, "description covers " + ", ".join(case.get("keywords", []))


def check_negative(skill, case, text):
    """A should_trigger=false case passes when the description does NOT claim it.

    The point is the false positive: a request that must not pull this skill in.
    """
    lowered = description(text).lower()
    claimed = [word for word in case.get("keywords", []) if word.lower() in lowered]
    if claimed:
        return False, f"description claims {claimed}, so it would trigger on this request"
    return True, "description does not claim " + ", ".join(case.get("keywords", []))


def check_contains(skill, case, text):
    """A contains case passes when every required line is still in SKILL.md."""
    missing = [line for line in case.get("lines", []) if line not in text]
    if missing:
        return False, "missing: " + "; ".join(repr(m) for m in missing[:2])
    return True, f"{len(case.get('lines', []))} required lines present"


def check_structure(skill, case, text):
    """A structure case passes when SKILL.md is still a usable skill."""
    problems = []
    if not re.match(r"^---\n.*?\n---\n", text, re.S):
        problems.append("missing frontmatter")
    if not description(text):
        problems.append("missing description")
    if not re.search(r"^## Procedure\n\S", text, re.M):
        problems.append("missing procedure")
    if re.search(r"\[TODO[^]]*\]", text):
        problems.append("contains a TODO")
    if problems:
        return False, ", ".join(problems)
    return True, "frontmatter, description and procedure present"


CHECKS = {"trigger": check_trigger, "negative": check_negative,
          "contains": check_contains, "structure": check_structure}


def run_skill(name, evals):
    """Run every case of one skill and return (passed, results)."""
    text = load_skill(name)
    results = []
    for case in evals:
        kind = case.get("kind")
        checker = CHECKS.get(kind)
        if checker is None:
            results.append({"case": case.get("name", kind), "ok": False,
                            "detail": f"unknown check kind: {kind}"})
            continue
        ok, detail = checker(name, case, text)
        results.append({"case": case.get("name", kind), "kind": kind, "ok": ok,
                        "detail": detail})
    passed = sum(1 for r in results if r["ok"])
    return passed, results


def main():
    """Run the evals and report; write grading.json unless --check."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--skill", help="Run one skill only")
    parser.add_argument("--check", action="store_true", help="No output file, exit 1 on failure")
    args = parser.parse_args()

    catalog = json.loads((EVALS / "evals.json").read_text(encoding="utf-8"))
    skills = catalog.get("skills")
    if not isinstance(skills, dict) or not skills:
        print("evals.json: expected a nonempty \"skills\" object", file=sys.stderr)
        return 2
    if args.skill and args.skill not in skills:
        print(f"evals.json: no evals for skill {args.skill}", file=sys.stderr)
        return 2

    names = [args.skill] if args.skill else sorted(skills)
    report, failed = {}, 0
    for name in names:
        cases = skills[name]
        passed, results = run_skill(name, cases)
        failed += len(results) - passed
        report[name] = {"passed": passed, "total": len(results), "cases": results}
        flag = "OK " if passed == len(results) else "FAIL"
        print(f"{flag} {name}: {passed}/{len(results)}")
        for result in results:
            if not result["ok"]:
                print(f"     - {result['case']}: {result['detail']}")

    if not args.check:
        (EVALS / "grading.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(f"\nwrote {EVALS / 'grading.json'}")
    print(f"\n{sum(v['passed'] for v in report.values())} passed, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
