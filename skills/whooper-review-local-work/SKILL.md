---
name: whooper-review-local-work
description: Use when you have finished a coherent change in a checkout of a repo Whooper reviews and want a full code review before opening a pull request, or the user asks for a Whooper review, a local review, or a swarm of agents to try to break the change.
---

# Whooper review of local work

`whooper review-local-work` gives work in a checkout the review Whooper gives a pull request: the
repo's setup script, untested changed lines, callers of the changed code, the user's review skills, a
walkthrough, and mutation testing, then optionally a swarm of agents that each try to break the
change, and a change capture: the change run at the base and at the head, as screenshots or outputs,
with what differs marked. It changes nothing in the checkout and posts nothing: uncommitted changes are reviewed from a
snapshot only Whooper's clone holds.

It runs where the user's eevee config sends reviews, as a pull request's review does: with
`[whooper] review` set to a provider, such as CoreWeave, the setup, tests, and agent run in a sandbox
there, and the change, uncommitted parts included, goes to that sandbox. Only a name search for
callers, in a language with no language server Whooper runs, stays on this machine. The sandbox adds
about half a minute to start, or a few minutes when the repo's dependency store has to be built or
topped up first.

A review is a paid agent run of 10 to 30 minutes. Run it at milestones, not after every edit.

## When

- After a coherent change builds and its tests pass, before you ask the user to look or open a PR.
- When the user asks for a Whooper review, a local review, or a swarm on the change.
- Not for a one-line fix, and not again until you changed something the last review would see.

## Heavy builds and tests before the review

For a build or test run too heavy for this machine, run it on the review's provider instead:
`whooper sandbox run -- <command>` from the checkout. It sends the checkout's files, uncommitted
changes included, to a sandbox made from the repo's dependency store, streams the output, and exits
with the command's code. Later runs reuse that sandbox; `whooper sandbox delete` deletes it, and it
also goes `[review] sandbox_keep_minutes` (10 by default) after the last run. A repo with no store
says so; run the command here then. Keep checks that need macOS or the user's browser on this
machine.

## Run it

From the checkout, or with its path:

```sh
bin/whooper review-local-work --wait --json            # from Whooper's folder: add the checkout's path
whooper review-local-work ~/code/widgets --wait --json
```

Useful options (each overrides the user's `[local]`, `[review]`, or `[swarm]` setting for this run):

| Option | Use |
| --- | --- |
| `--repo owner/repo` | Name the repo when no remote of the checkout names one Whooper reviews |
| `--base REF` | Compare to another branch, such as the parent of a stacked branch |
| `--committed` | Leave uncommitted changes out, and untracked files such as scratch notes, which the review otherwise takes in |
| `--skip gaps,mutation` | Finish sooner; steps: setup, gaps, connections, examples, mutation |
| `--sessions 1` | One review session instead of the user's setting |
| `--skills a,b` | Load only these review skills |
| `--timeout MIN` | The review's time limit in minutes |
| `--swarm N` | Then start N agents (up to 6) that try to break the change, and wait for them |
| `--swarm-angles trust,inputs` | Pick the swarm's angles: inputs, failures, concurrency, callers, trust, tests |
| `--swarm-timeout MIN` | Each swarm agent's time limit |
| `--capture` | Then run the change at base and head and save what it shows; useful for UI, CLI, and API changes |
| `--follow-up RUN` | Review again after fixing what review RUN found: judge each of its findings and review only what changed since (see below) |
| `--ai`, `--model`, `--swarm-ai`, `--swarm-model` | Run on another AI or model |

Run it with `--wait` and a long tool timeout (45 minutes, or 75 with `--swarm` or `--capture`, which
need `--wait`). The user can look at the review, read-only, on Whooper's page under "Your local
work"; you are the one who acts on it.

## Read the result

`--json` prints `status` (`reviewed`, `skipped`, or `failed` with `failure`), `verdict`
(`approve_once_ci_passes` or `look_first`) with `verdict_reason`, `findings` (each `path`, `line`,
`kind`, `title`, and `draft`, the comment as the user would post it), and `swarm` (each agent's
`chat`, `angle`, `title`, `status` (`answered`, `stopped`, or `failed` with `error`), and `answer`,
which lists the breaks it reproduced with the command that shows each), or `swarm_error` when the
swarm couldn't start, and with `--capture`, `capture`: its `status` (`captured`, `not_showable` with why in
`summary`, or `failed` with `problem`), `folder`, and `frames`. Each frame's `base` and `head` are
files in `folder`: PNG screenshots, with `boxes` (x, y, width, height in pixels) around what differs,
or text outputs, with `base_changed` and `head_changed` line numbers counted from 0. Open the files to
check what changed matches what the change meant to do. The command exits 1 when the review failed.
Without `--wait`, `--json` prints only `run_id`, `status` `reviewing`, and `run`, the run folder.

Each swarm agent and the capture is an Ask conversation. To ask a swarm agent about a break, or the
review about a finding, use `whooper ask` as the [`use-whooper`](../use-whooper/SKILL.md) skill
says, such as `whooper ask <run-id> --chat <chat> 'Does this break on an empty list too?' --wait`.

## Act on it

1. For each finding and each reproduced break, check it against the code yourself. Fix what holds.
   For a capture, look at each frame with boxes or changed lines: a difference the change did not
   intend is a bug to fix; no difference where one was intended is one too.
2. For one you disagree with, say why in your report to the user; do not silently drop it.
3. Re-run the review once after the fixes if they were substantial, not for each fix, as a follow-up
   of this run: `--follow-up <run-id>` (see below).
4. Tell the user the run ID, what you fixed, and what you left and why. A clean review is not the
   user's approval: they still review the PR.

## Review again as a follow-up

After fixing findings, review again with `--follow-up <run-id>`, the run ID of the review you
fixed, rather than a fresh review: it checks each earlier finding, of that review and of the reviews
it followed up on, and reviews only what changed since that review's head. Without a path it
reviews the same checkout, as the same repo, so it needs no `--repo` again.

```sh
whooper review-local-work --follow-up 20310726T120000Z-local --wait --json
```

`--json` then has `follow_up`: `words`, such as "3 of 5 addressed · 1 doesn't hold", and `items`,
each earlier finding with its `id` (`r1-c2`, round 1's second finding), `path`, `line`, `title`,
`status`, and `evidence`. `status` is `fixed`, `fixed_incorrectly` (with `problem`, what is still
wrong), `open`, `doesnt_hold` (the finding was wrong itself), or `unchecked`. Fix what is
`open` or `fixed_incorrectly`, as you would a new finding; `findings` holds the review's new ones.
`settled: true` marks one an earlier follow-up found fixed whose file hasn't changed since.

Keep the work on top of the reviewed commit: a follow-up refuses work rebased or amended since
(`git commit --amend`); commit new work on top, or leave it uncommitted.

## When it refuses

- "names a repo in Whooper's config": the checkout's remote is not a repo Whooper reviews; pass
  `--repo owner/repo` if it is one under another remote, else Whooper can't review it.
- "nothing to review": no changes since the base; check `--base`.
- "the review ended before it started": read the message; a review of this checkout's branch may
  already run.
- "not in the history of the work": the work was rebased or amended since the review `--follow-up`
  names; review it without `--follow-up`.
- "nothing changed since": nothing to follow up on yet.
- "has not finished" or "failed, so it has no findings": name a review that finished.
- "N agents need N angles": `--swarm` asks for more agents than `--swarm-angles` or `[swarm] angles`
  chooses; ask for fewer agents or more angles.
