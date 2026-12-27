---
description: "Check for a Git repository without creating one or committing"
---

# Check Git repository

The kafkade preset replaces Spec Kit's repository initialization, which runs
`git init` and makes a commit.

Run `git rev-parse --is-inside-work-tree`. If it prints `true`, report that a
Git repository was found and return to the command that invoked this hook.
Otherwise, stop that command and ask the maintainer to create the repository
and its first commit. Don't run `git init` or `git commit`.
