#!/usr/bin/env python3
"""Runs the accessibility audit tests, and once more those that fail.

Apple's audit reports different things for the same code from run to run, so a finding counts only
when both attempts report it. A test that breaks off without a finding (a crash, a timeout) counts
when it does so twice. The audits never decide whether a pull request can merge.

Usage: run-audits.py --out DIR --tests "Target/Class[/test] ..." -- xcodebuild ... test

The tests print each finding on a line of its own: `AUDIT FINDING: <screen>: <issue>`.

Writes `result` (passed, failed, or not-run) and `findings` (Markdown) to $GITHUB_OUTPUT, when set.
Exits with 0 when the audits passed, else 1. Logs and result bundles are in DIR.
"""

import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

CASE = re.compile(r"Test Case '-\[(\w+)\.(\w+) (\w+)\]' (started|passed|failed|skipped)")
MARK = "AUDIT FINDING: "
# What varies between two reports of the same problem: where the element is, and measured contrast.
VARIES = (
    (re.compile(r" ?\bat \(-?[\d.]+(?:e-?\d+)?(?:, -?[\d.]+(?:e-?\d+)?){3}\)"), ""),
    (re.compile(r"\b\d+(?:\.\d+)?:1\b"), "N:1"),
)


def normalized(finding):
    for pattern, replacement in VARIES:
        finding = pattern.sub(replacement, finding)
    return " ".join(finding.split())


def parse(log):
    """{test: (passed, [findings])} for every test the log shows starting."""
    tests, current = {}, None
    for line in log.splitlines():
        if MARK in line and current:
            finding = normalized(line.split(MARK, 1)[1])
            if finding not in tests[current][1]:
                tests[current][1].append(finding)
            continue
        match = CASE.search(line)
        if not match:
            continue
        name = "/".join(match.groups()[:3])
        if match[4] == "started":
            current = name
            tests.setdefault(name, (False, []))
        else:
            tests[name] = (match[4] != "failed", tests.get(name, (False, []))[1])
            current = None
    return tests


def missing(selectors, tests):
    """The selectors that no test in `tests` belongs to."""
    return [s for s in selectors if not any(t == s or t.startswith(s + "/") for t in tests)]


def verdict(first, second):
    """({test: findings of both attempts}, {test: findings of only one}) for the tests that failed
    first. `second` holds the retried ones. A test that broke off twice stands without findings."""
    stands, dropped = {}, {}
    for test, (passed, findings) in first.items():
        if passed:
            continue
        passed_again, findings_again = second.get(test, (False, []))
        both = [f for f in findings if f in findings_again]
        if both or (not passed_again and not findings and not findings_again):
            stands[test] = both
        once = [f for f in findings + findings_again if f not in both]
        if once or test not in stands:
            dropped[test] = list(dict.fromkeys(once))
    return stands, dropped


def markdown(tests, empty):
    lines = []
    for test, findings in sorted(tests.items()):
        lines.append(f"- `{test.split('/', 1)[1]}`" + ("" if findings else f": {empty}"))
        lines += [f"  - {finding}" for finding in findings]
    return "\n".join(lines)


def attempt(number, command, selectors, out):
    bundle, log = out / f"audits-{number}.xcresult", out / f"audits-{number}.log"
    if bundle.exists():
        shutil.rmtree(bundle)
    arguments = command + [f"-only-testing:{s}" for s in selectors] + ["-resultBundlePath", str(bundle)]
    print(f"Attempt {number}: {' '.join(selectors)}", flush=True)
    with log.open("w") as file:
        process = subprocess.Popen(
            arguments, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
        )
        for line in process.stdout:
            sys.stdout.write(line)
            file.write(line)
        process.wait()
    return parse(log.read_text())


def run(command, selectors, out, attempt=attempt):
    """(result, what both attempts found, what only one did)"""
    first = attempt(1, command, selectors, out)
    again = [t for t, (passed, _) in first.items() if not passed] + missing(selectors, first)
    if not again:
        return "passed", {}, {}
    second = attempt(2, command, again, out)
    if missing(selectors, {**first, **second}):
        return "not-run", {}, {}
    stands, dropped = verdict(first, second)
    # Tests that only the second attempt got to run: nothing confirms what they report.
    dropped.update({t: found for t, (passed, found) in second.items() if t not in first and not passed})
    return ("failed" if stands else "passed"), stands, dropped


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--tests", required=True)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command or not args.tests.split():
        parser.error("nothing to run")
    args.out.mkdir(parents=True, exist_ok=True)
    result, stands, dropped = run(command, args.tests.split(), args.out)
    findings = markdown(stands, "broke off twice without reporting a finding (see its log)")
    print(f"\nAccessibility audits: {result}\n{findings}")
    for test, reports in dropped.items():
        text = "; ".join(reports) or "broke off once"
        print(f"::warning title=Audit report not repeated::{test}: {text}")
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            output.write(f"result={result}\nfindings<<AUDIT_FINDINGS_END\n{findings}\nAUDIT_FINDINGS_END\n")
    return 0 if result == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
