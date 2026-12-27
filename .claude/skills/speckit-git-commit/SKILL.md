---
name: speckit-git-commit
description: Stage the work and propose a commit for the maintainer to run
compatibility: Requires spec-kit project structure with .specify/ directory
metadata:
  author: github-spec-kit
  source: preset:kafkade
  version: 1.4.0
user-invocable: true
disable-model-invocation: false
---

# Speckit Git Commit Skill

# Propose a commit

The kafkade preset replaces Spec Kit's auto-commit. The agent stages the work
and proposes a commit; the maintainer decides whether to make it. Whatever
`.specify/extensions/git/git-config.yml` says, never run `git commit` or any
other command that creates or rewrites a commit (`merge`, `rebase`,
`cherry-pick`, `revert`, `commit --amend`, or `pull` without `--ff-only`).

1. Run `git status --short`. If nothing changed, say so and return to the
   command that invoked this one.
2. Stage the changes that belong to the work just done with
   `git add <paths>`. Leave unrelated changes unstaged and list them; use
   `git add -A` only when every change belongs.
3. Write a commit message in the repository's style: read
   `git log --format=%s -15` and follow its convention, usually a
   Conventional Commit subject such as `docs(specs): add spec 008 for
   routine sharing`. Keep the subject under 72 characters, imperative, with
   no trailing period. Add a body, wrapped at 72 characters, only when the
   reason for the change isn't obvious from the subject.
4. Show `git diff --cached --stat`, then the command in a `bash` code block,
   ready to paste into bash or zsh: `git commit -m '<subject>'`, with
   `-m '<body paragraph>'` for each body paragraph. Use single quotes and
   write an embedded single quote as `'\''`.
5. Stop there. Don't run the command: the maintainer reviews it, edits it, and
   runs it, or asks for changes.
