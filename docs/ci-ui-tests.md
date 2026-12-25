# Which UI tests CI runs, and when

The UI tests drive the app through its screens on a simulator and on the Mac. On hosted runners
they took 106 of the Apple jobs' 127 minutes, while all the other app tests take about one. So a
pull request runs only some of them, and the whole suite runs at night.

| When | Apple builds and other tests | UI tests |
| --- | --- | --- |
| Pull request that touches the app or its crates | Yes | Key journeys, and every test class it adds or edits |
| Pull request that changes what all UI tests share (`TokuUITestCase.swift`) | Yes | All |
| Pull request labelled `full-ui` | Yes | All |
| Merge to `main` | No | No |
| Every night, if `main` changed | Yes | All |
| By hand | Yes | All |

The key journeys are listed in
[`.github/scripts/ui-test-plan.sh`](../.github/scripts/ui-test-plan.sh), which makes this choice:
open a new library and reach the import, browse and search a library, log a book from start to
finish, and find a book and add it. Every run says which UI tests it chose, in a notice on
*Detect changes*.

## Run all of them on a branch

Do this for a change that can break screens it doesn't touch, such as navigation, shared views, or
the test hooks in `TokuApp.swift`. Either add the label, then push or choose *Re-run all jobs*
(rerunning only the failed jobs keeps the earlier choice):

```sh
gh pr edit <number> --add-label full-ui
```

or start a run by hand, which doesn't need a pull request:

```sh
gh workflow run validate.yml --ref <branch>
```

## Before a release

The whole suite must have passed on the exact commit being released (N-05). Start it by hand on
that commit's branch or tag, or find the run that already covered it:

```sh
gh run list --workflow validate.yml --commit <sha> --status success
```

It has to be a `schedule` or `workflow_dispatch` run. A `push` run leaves out the jobs that need a Mac.

## When the nightly run fails

It opens an issue named *Nightly CI failed on main*, adds a comment for each night that still
fails, and closes the issue when a run passes. The cause is one of the changes merged since the last
nightly run that passed. When a failure shows that a journey is worth checking on every pull
request, add it to the key journeys, but keep that list short.

When GitHub has no Mac free, a job is cancelled after about 15 minutes. `ci-retry.yml` reruns such
jobs, up to twice, on pull requests as well; it never reruns a real failure.

The nightly run always uses GitHub's runners, even while the
[self-hosted Mac](ci-self-hosted-mac.md) is on.

## Why merging doesn't run the Mac jobs again

The branch rules require a pull request to be up to date with `main` before it merges, so a merge
leaves `main` with exactly the files that were tested. If that rule is ever dropped (*Require
branches to be up to date*, in `kafkade/github-infra`), turn them back on for pushes:
`on_a_mac` in *Decide which jobs run*, in `validate.yml`. The Rust tests on Linux and Windows and the
other checks still run on every merge.
