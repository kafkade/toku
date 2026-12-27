---
name: speckit-kafkade-switch
description: Switch to another feature's branch and make it the active Spec Kit feature
compatibility: Requires spec-kit project structure with .specify/ directory
metadata:
  author: github-spec-kit
  source: preset:kafkade
  version: 1.4.0
user-invocable: true
disable-model-invocation: false
---

# Speckit Kafkade Switch Skill

# Switch feature

## User Input

```text
$ARGUMENTS
```

The input names the target: a feature number (`003`), a spec directory
(`003-plate-calculator` or `specs/003-plate-calculator`), or any branch name
(`main`). With no input, report the current state and stop.

## Rules

- Change branches with `git switch`, set work aside with `git stash push`
  and bring it back with `git stash pop`, and update with
  `git pull --ff-only`. Never commit, reset, restore, clean, merge, rebase,
  delete branches, or drop or clear stashes, and never pass `--force`,
  `--discard-changes`, or `--merge`.
- Run Git commands from the repository root.
- Spec Kit finds the active feature through `.specify/feature.json`, which is
  ignored by Git and doesn't change with the branch. This command keeps the
  two in step.

## Steps

1. **Read the state.** Run `git branch --show-current` and
   `git status --short`, and read `feature_directory` from
   `.specify/feature.json` if it exists. List the local branches
   (`git branch --format='%(refname:short)'`) and remote-tracking branches
   (`git branch -r --format='%(refname:short)'`, skipping the remote's
   `HEAD` alias, which prints as the bare remote name). A feature branch is one
   whose last path segment starts with a feature number: `NNN-` (three or
   more digits) or `YYYYMMDD-HHMMSS-`.

2. **No input: report and stop.** Show the current branch, the active
   feature directory, and a table of feature branches (number, branch, local
   or remote only, whether `specs/<number>-*` exists on the current branch).
   Flag a mismatch when the current branch is a feature branch and the active
   feature directory has a different number. Don't switch.

3. **Resolve the target branch.**
   - A feature number or spec directory: take its number and find the
     feature branches with that number, local first, then remote-tracking.
     If several match, list them and ask which one.
   - A branch name: use it as given if it exists locally or on a remote.
   - Nothing found: stop and report. If a spec directory exists without a
     branch, offer `git switch -c <directory name> <default branch>` and run
     it only when the maintainer agrees. Never guess a base branch.

4. **Switch** (skip to the pull if already on the target).
   - If `git status --short` shows any changes, set them aside with
     `git stash push --include-untracked -m "<label>"`, where the label is
     `speckit-kafkade-switch: <current branch>`, and list what was stashed.
     The label lets this command bring the work back on return to that
     branch. If the maintainer asked to carry the changes over, don't stash.
   - A local branch: `git switch <branch>`. A remote-only branch:
     `git switch --track <remote>/<branch>`, which creates the local
     tracking branch.
   - If Git refuses, stop and report its message. Don't retry with force.
   - If the branch has an upstream (`git rev-parse --abbrev-ref @{u}`), run
     `git pull --ff-only`. If it can't fast-forward because the branches
     diverged, report it and continue without merging or rebasing.
   - In `git stash list`, find the newest stash labelled
     `speckit-kafkade-switch: <target branch>` and restore it with
     `git stash pop --index stash@{N}`. If that conflicts, stop and report:
     Git keeps the stash, and the maintainer resolves it.

5. **Activate the feature.**
   - On a feature branch, find `specs/<number>-*`. If exactly one exists,
     write `.specify/feature.json` as
     `{"feature_directory": "specs/<directory>"}` (the format
     `/speckit-specify` writes). If none exists, say the branch has no spec
     yet and leave `.specify/feature.json` unchanged. If several exist, list
     them and ask.
   - On any other branch, leave `.specify/feature.json` unchanged and say
     which feature it still points to.

6. **Report.** Show the previous and current branch, what was stashed,
   pulled, or restored, the active feature directory, and which of
   `spec.md`, `plan.md`, and `tasks.md` it holds.
   Name the next Spec Kit command for that state, but don't run it: each
   phase needs the maintainer's request and approval.
