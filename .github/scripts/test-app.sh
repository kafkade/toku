#!/usr/bin/env bash
# Runs the app's unit tests, TokuKit's tests, and the planned UI tests, then checks in the log
# that they really ran: xcodebuild succeeds when a selected test doesn't exist.
#
# Usage: UI_TESTS=<plan> test-app.sh <result bundle> <xcodebuild arguments>...
#   UI_TESTS   a plan from ui-test-plan.sh: `full`, `none`, or `Class` and `Class/testMethod`
#
# Run it in toku-apple, after `xcodegen generate`.
set -euo pipefail

bundle=$1
shift
log="${bundle%.xcresult}.log"

# What must have passed, as it appears in the log.
expected=("Test Suite 'TokuTests.xctest' passed" "Test Suite 'TokuKitTests.xctest' passed")
# The accessibility audits run on their own (run-audits.py): their verdicts vary, so they mustn't
# decide whether this passes.
select=(
  -skip-testing:TokuUITests/AccessibilityUITests/testMainScreensPassTheAccessibilityAudit
  -skip-testing:TokuUITests/AccessibilityUITests/testMainScreensAtAccessibilityTextSize
)
case "$UI_TESTS" in
  "") echo "::error::UI_TESTS is empty: no plan for the UI tests"; exit 1 ;;
  full) expected+=("Test Suite 'TokuUITests.xctest' passed") ;;
  none) select+=(-skip-testing:TokuUITests) ;;
  *)
    select+=(-only-testing:TokuTests -only-testing:TokuKitTests)
    for test in $UI_TESTS; do
      select+=("-only-testing:TokuUITests/$test")
      case "$test" in
        */*) expected+=("${test%%/*} ${test#*/}]' passed") ;;
        # Some classes skip their tests unless asked (PerformanceUITests); the suite still passes.
        *) expected+=("Test Suite '$test' passed") ;;
      esac
    done ;;
esac

echo "UI tests: $UI_TESTS"
# The job checked this when it started, but building takes minutes, in which another project's
# tests can start (Dec 24, 2026: two overlapping runs lost testmanagerd in the same second).
if [ "${RUNNER_ENVIRONMENT:-}" = self-hosted ]; then
  "$(dirname "${BASH_SOURCE[0]}")/wait-for-xcodebuild.sh"
fi
xcodebuild -project Toku.xcodeproj -scheme Toku -configuration Debug test \
  -resultBundlePath "$bundle" "${select[@]}" "$@" | tee "$log"

missing=0
for line in "${expected[@]}"; do
  if ! grep -qF "$line" "$log"; then
    echo "::error::Not found in the test log: $line"
    missing=1
  fi
done
exit "$missing"
