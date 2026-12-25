#!/usr/bin/env bash
# Decides which UI tests a CI run needs (docs/ci-ui-tests.md). UI tests take nearly all of the
# Apple jobs' test time, so a pull request runs the key journeys plus the test classes it edits;
# the whole suite runs every night, on demand, and on a pull request labelled `full-ui`.
#
# Input (environment), run from the repository's root:
#   EVENT      the workflow's event: pull_request, push, schedule, or workflow_dispatch
#   LABELS     the pull request's labels, one per line
#   UI_FILES   JSON list of the files under TokuUITests that the pull request adds or changes
#   LOCAL_MAC  not empty when the Apple jobs run on the maintainer's Mac
#
# Output: `ui-ios=<plan>` and `ui-macos=<plan>`. A plan is `full`, `none`, or a list of
# `Class` and `Class/testMethod` in the TokuUITests target, for test-app.sh.
# `audits=true` or `false`: whether to run the accessibility audits too (run-audits.py), which are
# in no plan. Their verdicts vary from run to run, so not even editing them runs them.
set -euo pipefail

# One pass through what the app is for: open a new library, browse and search one, find a book
# and add it, and log a book from start to finish. Keep this list short.
KEY_JOURNEYS=(
  TokuLaunchTests/testLaunchesWithEmptyLibraryAndOpensImport
  LibraryUITests/testBrowseSearchFilterDetailAndRelaunch
  LibraryUITests/testStartLogFinishAndDeleteProgress
  AddBookUITests/testSearchAndAddAnEdition
)

plan() {
  if [ "$1" = full ]; then
    echo "::notice::UI tests: the whole suite ($2)." >&2
    echo "ui-ios=full"
    echo "ui-macos=full"
    return
  fi
  echo "::notice::UI tests on iOS: $1$ios_only." >&2
  echo "ui-ios=$1$ios_only"
  if [ -n "${LOCAL_MAC:-}" ]; then
    # They take over the pointer and keyboard of the Mac somebody is working on.
    echo "::notice::No UI tests on macOS: the job runs on the maintainer's Mac. The nightly run covers them." >&2
    echo "ui-macos=none"
  else
    echo "ui-macos=$1"
  fi
}

if [ "$EVENT" != pull_request ]; then
  echo "audits=true"
  plan full "$EVENT"
  exit 0
fi
if grep -qx "full-ui" <<<"${LABELS:-}"; then
  echo "audits=true"
  plan full "label full-ui"
  exit 0
fi
echo "audits=false"

edited=() ios_only=""
files=$(jq -r '.[]' <<<"${UI_FILES:-[]}")
while IFS= read -r file; do
  [ -n "$file" ] || continue
  # The test classes in the file. A file without any is a helper that every test may use.
  classes=$(sed -nE 's/^(final )?class ([A-Za-z0-9_]+Tests):.*/\2/p' "$file")
  if [ -z "$classes" ]; then
    plan full "$(basename "$file") changed"
    exit 0
  fi
  for class in $classes; do
    # Besides the audits it has one test, and only on the iPhone.
    if [ "$class" = AccessibilityUITests ]; then
      ios_only=" $class/testStatisticsAndPrivacyTextScaleToAccessibilitySize"
    else
      edited+=("$class")
    fi
  done
done <<<"$files"

tests=(${edited[@]+"${edited[@]}"})
for journey in "${KEY_JOURNEYS[@]}"; do
  case " ${edited[*]-} " in
    *" ${journey%%/*} "*) ;; # its whole class runs already
    *) tests+=("$journey") ;;
  esac
done
plan "${tests[*]}"
