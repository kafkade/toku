## Kafkade: feature branch

The kafkade preset adds these rules to the steps below and wins where they
differ. The `before_specify` hook (Spec Kit's Git extension) creates the
feature branch from the current commit and switches to it.

Before running the hook:

1. Run `git branch --show-current` and `git status --short`, and find the
   default branch with `git symbolic-ref --short refs/remotes/origin/HEAD`
   (strip the remote prefix), falling back to `main`.
2. If the current branch isn't the default branch, stop and ask the
   maintainer whether to base the new feature on the current branch or on
   the default branch.
3. If `git status --short` shows any changes, set them aside with
   `git stash push --include-untracked -m "<label>"`, where the label is
   `speckit-kafkade-switch: <current branch>`, so the new branch starts clean; `/speckit-kafkade-switch`
   restores them when the maintainer returns to that branch. If the
   maintainer asked to carry the changes into the new feature, don't stash.
4. To base on the default branch, `git switch <default>` if needed, then
   `git pull --ff-only` if it has an upstream. If it can't fast-forward,
   report it and ask before continuing.

When running the hook and creating the spec:

- Let the hook create and switch to the branch. Don't create branches any
  other way here, and never commit.
- Name the spec directory after the branch: set `SPECIFY_FEATURE_DIRECTORY`
  to `specs/` plus the last path segment of the hook's `BRANCH_NAME` (for
  `008-routine-sharing`, `specs/008-routine-sharing`). The branch and the
  spec directory then share one number, which `/speckit-kafkade-switch` uses
  to pair them. If the hook skipped branch creation, number the directory as
  usual.
- In the completion report, name the branch the feature now lives on, then
  stage the spec and propose its commit as `/speckit-git-commit` describes:
  once, even if an `after_specify` hook offers it too.
