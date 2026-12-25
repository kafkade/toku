#!/usr/bin/env bash
# Reports the accessibility audits of a run (run-audits.py). Fails when they found something or
# didn't run, which marks the run but never blocks a pull request: no required check needs it.
# On nightly runs it also opens an issue, adds to the open one, or closes it when all passed.
#
# Input (environment):
#   EVENT                         the workflow's event
#   IOS_JOB, MACOS_JOB            result of the job that runs the platform's audits; empty if none does
#   IOS_RESULT, MACOS_RESULT      passed, failed, or anything else for "didn't run"
#   IOS_FINDINGS, MACOS_FINDINGS  Markdown
#   RUN, GITHUB_SHA, GH_TOKEN, GH_REPO  for the issue
set -euo pipefail

title="Nightly accessibility audit failed on main"
body="" passed="" missing=""

platform() {
  case "$2/$3" in
    /* | skipped/*) ;;
    */passed) passed="$passed $1" ;;
    */failed) body="$body"$'\n\n'"**$1**"$'\n\n'"$4" ;;
    *) missing="$missing $1" ;;
  esac
}
platform iPhone "${IOS_JOB:-}" "${IOS_RESULT:-}" "${IOS_FINDINGS:-}"
platform Mac "${MACOS_JOB:-}" "${MACOS_RESULT:-}" "${MACOS_FINDINGS:-}"

[ -z "$passed" ] || echo "Passed:$passed"
[ -z "$missing" ] || echo "::error::The accessibility audits didn't run:$missing. See the Apple jobs."
if [ -n "$body" ]; then
  echo "::error::The accessibility audits found something. See this job's summary."
  echo "$body" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
fi

if [ "$EVENT" = schedule ]; then
  issue=$(gh issue list --state open --label ci --limit 100 --json number,title \
    --jq "[.[] | select(.title == \"$title\")][0].number // \"\"")
  if [ -n "$body" ]; then
    text="Found twice in a row on \`${GITHUB_SHA:0:7}\`: $RUN$body

Fix what the app can fix, and pin the fix with an exact check in a UI test. If a system control causes it, allow that one report, with the reason. The result bundles are in the run's artifacts. This issue closes by itself when the audits pass."
    if [ -n "$issue" ]; then
      gh issue comment "$issue" --body "$text"
    else
      gh issue create --title "$title" --label ci --body "$text"
    fi
  elif [ -n "$issue" ] && [ -n "$passed" ] && [ -z "$missing" ]; then
    gh issue close "$issue" --comment "Passed on \`${GITHUB_SHA:0:7}\`: $RUN"
  fi
fi

[ -z "$body$missing" ]
