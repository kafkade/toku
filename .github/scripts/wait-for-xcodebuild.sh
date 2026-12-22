#!/usr/bin/env bash
# On the self-hosted Mac (docs/ci-self-hosted-mac.md): wait while another project's
# `xcodebuild test` runs. Concurrent UI test runs share testmanagerd and the desktop, and fail
# each other ("testmanagerd crashed", automation-mode timeouts). After WAIT_MINUTES, carry on
# with a warning rather than hold the job until its timeout.
set -euo pipefail

wait_minutes="${WAIT_MINUTES:-30}"
deadline=$(( $(date +%s) + wait_minutes * 60 ))

others() {
  # Every running `xcodebuild … test` / `test-without-building`, with its pid.
  ps -axo pid=,command= | awk '$2 ~ /(^|\/)xcodebuild$/ && / test(-without-building)?( |$)/'
}

while running=$(others) && [ -n "$running" ]; do
  if [ "$(date +%s)" -ge "$deadline" ]; then
    echo "::warning::Other xcodebuild test runs are still going after ${wait_minutes} min; starting anyway."
    echo "$running"
    exit 0
  fi
  echo "Waiting for other xcodebuild test runs to finish:"
  echo "$running"
  sleep 30
done
echo "No other xcodebuild test runs."
