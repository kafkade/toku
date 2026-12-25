# CI on a self-hosted Mac (temporary)

When GitHub's hosted macOS runners are short of capacity, the macOS jobs of
`.github/workflows/validate.yml` can run on the maintainer's own Mac instead. It's a switch,
not a second CI: the jobs, their names, and the `Validate` gate stay the same, so branch
protection (`kafkade/github-infra`) needs no change. Turn it off again once hosted runners
recover.

| Job | Hosted runner | On the self-hosted Mac |
|---|---|---|
| Test (macos-latest) | `macos-latest` | Rust tests of the active crates |
| Apple app (macOS) | `macos-26` | App and UI tests on the Mac itself |
| Apple app (iOS) | `macos-26` | Tests on a simulator only toku uses |

## How the switch works

- The repository variable `MACOS_RUNNER` holds the runner's labels as a JSON list. When it's
  unset, the macOS jobs run on GitHub's images as before.
- The `changes` job decides once per run and logs its choice as a notice. Only pull requests
  from this repository's own branches and runs started by hand go to the self-hosted Mac.
- **The nightly run always uses GitHub's runners**, and a merge to `main` doesn't run these jobs
  ([which UI tests run when](ci-ui-tests.md)).
- **Pull requests run no Mac UI tests here**, because those take over the pointer and keyboard.
  The iPhone's key journeys still run, in the simulator. The label `full-ui` or a run started
  by hand runs all of them, on the Mac too.
- **A fork's pull request always runs on GitHub's runners**, because the repository is public
  and a self-hosted runner runs a pull request's code on the maintainer's Mac, as the
  maintainer's user.
- On the self-hosted Mac, the iOS job uses the simulator named in `MACOS_RUNNER_SIMULATOR`
  (when set) instead of the stock iPhone 17 Pro that other projects' UI tests share.
- Before the Apple jobs build, and again right before they test,
  `.github/scripts/wait-for-xcodebuild.sh` waits up to 30 minutes for other `xcodebuild test`
  runs on the Mac to finish. Concurrent UI test runs share testmanagerd and the desktop, and
  fail each other.
- The Rust build cache (`Swatinem/rust-cache`) is skipped on the self-hosted Mac. It would
  prune the runner's cargo registry and upload builds made with the Mac's Xcode for GitHub's
  runners to restore. Builds there start from scratch each run.

## Set up the runner

1. **Require approval for every outside contributor's workflow runs** while the runner is
   registered (a second guard behind the fork check above):

   ```bash
   gh api -X PUT repos/kafkade/toku/actions/permissions/fork-pr-contributor-approval \
     -f approval_policy=all_external_contributors
   ```

2. **Download and register the runner.** On GitHub, open *Settings → Actions → Runners → New
   self-hosted runner*, choose *macOS* and *ARM64*, and follow the *Download* commands into
   `~/actions-runner`. Then configure it with a `toku-mac` label (the `self-hosted`, `macOS`,
   and `ARM64` labels are added automatically). The page shows a registration token, or get
   one with `gh api -X POST repos/kafkade/toku/actions/runners/registration-token -q .token`:

   ```bash
   cd ~/actions-runner
   ./config.sh --url https://github.com/kafkade/toku --token <token> \
     --name toku-mac --labels toku-mac --work _work --unattended
   ```

   `config.sh` records the current `PATH` in `.path`; the jobs need Homebrew
   (`/opt/homebrew/bin`), rustup, `xcodegen`, and `python3` on it. Check with
   `cat ~/actions-runner/.path`.

   **Keep CI out of your own Rust setup.** Give the runner its own cargo and rustup homes in
   its `.env` file, so jobs install toolchains and download crates there instead of in
   `~/.cargo` and `~/.rustup`:

   ```bash
   cat >> ~/actions-runner/.env <<'ENV'
   CARGO_HOME=/Users/<you>/actions-runner/_rust/cargo
   RUSTUP_HOME=/Users/<you>/actions-runner/_rust/rustup
   ENV
   ```

   Use absolute paths (`.env` doesn't expand `~` or `$HOME`). The first job downloads a
   toolchain into them. Restart the runner after editing `.env`.

3. **Let UI tests run without prompts** (once per Mac):

   ```bash
   sudo automationmodetool enable-automationmode-without-authentication
   ```

   The runner's service runs in a session of its own, where macOS can't ask for your
   password. Without this step the Mac UI tests fail with *The test runner failed to
   initialize for UI testing (Timed out while enabling automation mode)*. Check with
   `automationmodetool`: it should no longer say the device requires authentication.

4. **Start the runner in your logged-in session.** The Mac UI tests need a desktop session, so
   run it interactively in a Terminal window with `./run.sh`, or as a launch agent that runs
   while you're logged in:

   ```bash
   ./svc.sh install && ./svc.sh start
   ```

5. **Create the simulator** the iOS job should use, if it doesn't exist yet, and switch the
   jobs to the runner:

   ```bash
   xcrun simctl create "toku UI tests (iPhone 17 Pro)" "iPhone 17 Pro"
   gh variable set MACOS_RUNNER_SIMULATOR --body "toku UI tests (iPhone 17 Pro)"
   gh variable set MACOS_RUNNER --body '["self-hosted", "macOS", "ARM64", "toku-mac"]'
   ```

   The job uses the newest iOS runtime the Mac's Xcode supports. Keep one simulator with that
   name per runtime: with several, it takes a booted one (else the lowest UDID) and warns.

6. **Re-run waiting checks.** Jobs already queued for a hosted runner stay queued: cancel the
   run and choose *Re-run all jobs*, so the `changes` job chooses the runner again.

## While it runs

- Keep the Mac awake and logged in (`caffeinate -dims` in another Terminal window). During a
  full run (label `full-ui`, or started by hand) leave it alone and unlocked: the Mac UI tests
  move the pointer and type into the app.
- There is one runner, so the three macOS jobs run one after another; a full run takes longer
  than on hosted runners, which run in parallel.
- The Mac runs its own Xcode, which can be newer than the hosted `macos-26` image's. A
  failure that only happens on one of them is worth noting in the pull request.
- Builds stay in `~/actions-runner/_work` (Rust targets and the XCFramework), and toolchains
  in `~/actions-runner/_rust`; delete them to reclaim the space.

## Turn it off

```bash
gh variable delete MACOS_RUNNER
gh variable delete MACOS_RUNNER_SIMULATOR
cd ~/actions-runner && ./svc.sh stop && ./svc.sh uninstall   # if installed as a service
./config.sh remove --token "$(gh api -X POST repos/kafkade/toku/actions/runners/remove-token -q .token)"
gh api -X PUT repos/kafkade/toku/actions/permissions/fork-pr-contributor-approval \
  -f approval_policy=first_time_contributors
```

The last command restores the previous approval policy. New runs use GitHub's runners as
soon as the variable is gone.
