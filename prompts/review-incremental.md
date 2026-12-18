
## What this review reads

Whooper reviewed this PR before, at head `{{since_head}}`, and the author has pushed commits since.
This run reviews what changed since `{{since_head}}`, not the whole PR again. {{since}}

- Your task is the change in `{{patch}}`. The whole PR is in the worktrees as context: read
  `git diff --no-ext-diff --no-textconv <merge base> HEAD` and the code around the change to know
  what the changed code does, who calls it, and what it relies on.
- Report findings on lines the change adds or alters, and on unchanged code whose behavior the
  change alters, such as a caller of a function whose result changed, or a test that no longer
  checks what it did. Leave out a point about code the change neither touches nor alters: the
  earlier review read it.
- A finding still goes on a line inside a hunk of the PR's whole diff, as Findings says: a point
  about unchanged code goes in the comment on the nearest such line.
- Aim your probes at what changed. The approval and `overview.json` still cover the PR as it is at
  the head, as in any review.
