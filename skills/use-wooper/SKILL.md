---
name: use-wooper
description: Use when asked to check, read, or act on Wooper's pull request reviews from a terminal or another agent session: what Wooper reviewed or found, asking about a review or a finding, a swarm or change capture, the fix agent's fixes, a review waiting on an approval, editing drafts, Wooper's settings, or posting a review.
---

# Use Wooper from the command line

Wooper reviews the pull requests that are the user's review work, as a Prompting Time plugin. Each
review is a run with an ID, such as `20310730T151200Z-12` for PR #12, whose findings
become draft comments that only the user posts. Everything its page does is a command of one
program, `bin/wooper` in Wooper's folder (`wooper` when it is on `PATH`); `wooper --help` lists
them and `wooper <command> --help` gives the flags. Most print JSON.

To review your own work before a PR, and to review it again after fixing what that review found
(`review-local-work --follow-up <run-id>`), use the
[`wooper-review-local-work`](../wooper-review-local-work/SKILL.md) skill instead.

## The rules that keep the user safe

- **Posting is the user's.** `submit`, `approval`, `review-message edit` and `comment`, and
  `review-decision approve` and `withdraw` post to GitHub, push, or let an agent run what it asked
  to. Run them only with `--print`, which writes the request and prints `fingerprint: <hex>` as
  its last line and changes nothing; then tell the user what it showed and that they confirm it on
  Wooper's page in Prompting Time. Never pass `--expect`: it is refused unless Prompting Time
  runs it, and runs nothing. Never run `submit` without `--print`:
  from a terminal it posts at once, as the user. Inside an agent Wooper started, every one of
  these refuses unless it has `--print`.
- **Agent runs cost money and start without a dialog.** `ask`, `swarm`, `capture`, `fixes`,
  `rerun`, `request --queue`, `check`, and `review-local-work` each start paid agent runs. Run them
  when the user asks for that, not to explore.
- **Never edit Wooper's state by hand.** Runs, drafts, chats, and approvals live in
  `~/.local/state/wooper` (`$XDG_STATE_HOME/wooper`). Change drafts with `wooper draft`,
  settings with `wooper settings set`, and chats with `wooper ask`. An agent that writes an
  approval or chat file could approve its own request.
- **Leave the levels alone.** `[agents.<ai>] review_level` and `fixes_level` decide what reviews and
  the fix agent run without asking. Change them only when the user asks, and say what the new level
  lets the agent do.

## See reviews

```sh
wooper status --reviews                    # every review of the last 30 days, newest first, and what's queued
wooper reviews --since 2031-07-30          # each PR's newest review since then, and older ones that wait on you; removed counts the rest
wooper reviews --since 2031-07-30 --past --query 'widgets#12'   # a page of the reviews you removed (next_cursor, total)
wooper show <run-id>                       # one run: findings, drafts, overview, fixes, captures, failure
wooper show <run-id> --versions            # every review of its PR, newest first
wooper show <run-id> --diff 0-3            # parts of a diff over 256 KiB, which show lists in diff_files
wooper show <run-id> --asks                # only its chats, each in eevee-chat's format 1, its newest 80 items
wooper show <run-id> --asks --chat <id> --before <seq>   # that chat's items before seq (first_seq, has_older)
wooper show <run-id> --activity            # a running or failed review's steps and setup.log's last lines
wooper processes --json                    # what runs, what is stuck, and what stopped reviews left
```

In `status --reviews`, each review says its verdict (`approve_once_ci_passes` or `look_first`), its number of
findings, `safe_to_approve`, what was submitted, and `needs_you`. A running review waiting on an
approval lists it in `progress.approvals`. `rerun`, `stop`, `park`, `done`, and `remove` take a run
ID or `owner/repo#123`; `--undo` reverses `park`, `done`, and `remove`.

## Ask about a review

Each question starts an Ask conversation, a chat that keeps its session between messages. The
agent reads the review's record and the PR's head; it reads GitHub only through Wooper and can't
post or push.

```sh
wooper ask <run-id> 'Why is the sleep on line 42 a problem?' --finding 2 --wait --json
#   prints {"chat": "<chat id>", "state": ...}; --quote <text> --from <where> quotes a passage
wooper ask <run-id> --chat <chat id> 'Show me a test that fails.' --wait   # follow up, or queue behind a turn
wooper ask <run-id> --chat <chat id> --stop                                # end the turn; the queue waits
wooper ask <run-id> --chat <chat id> --queue-resume                        # let the queue go again
```

A review of local work takes questions too. To change the model, effort, or context budget (the
size in tokens at which the agent compacts the conversation) of a question's conversation from its
next message, and of the review's next new one, as the page's picker does:

```sh
wooper ask-choices claude                                   # the models and efforts Claude Code offers
wooper ask-choose <run-id> --chat <chat id> '{"ai": "claude", "model": "sonnet", "effort": "high"}'
wooper ask-choose <run-id> '{"ai": "codex"}'                # only what the next new conversation runs on
```

Neither changes the level the agent runs at. `ask-choose --chat` refuses another AI (start a new
conversation) and a job's chat; a chat from before Wooper let a conversation choose its model takes a
choice for the AI it runs on.

`--wait` fails when the turn failed, was stopped, or waits on the user's answer. Wooper's own
jobs are chats too, so `--chat` continues them: a swarm agent's, a capture's, and the fix agent's,
which `wooper show <run-id> --asks` lists with their `kind` (`swarm`, `capture`, or `fixes`).

To turn an answer into a draft comment on a diff line:
`wooper draft <run-id> add <path> <LEFT|RIGHT> <line> '<text>' --from-chat <chat id>`.

## Swarm and change capture

```sh
wooper swarm <run-id> --agents 3 --angles inputs,trust,tests --json   # at most 6 agents, one angle each
wooper capture <run-id> --json                                        # base vs head screenshots or outputs
```

The angles are `inputs`, `failures`, `concurrency`, `callers`, `trust`, and `tests`. Both return once
each chat has its brief; read the answers with `wooper show <run-id> --asks`. Captures show in
`wooper show <run-id>` as `captures`, each with `status` (`capturing`, `captured`,
`not_showable`, or `failed`), `frames`, and the boxes around what changed. Both, like `ask` and
`fixes`, refuse a review that still runs.

## Fixes

`wooper fixes <run-id>` starts the review's fix agent on the included comments that have no fix:
one commit per comment, saved as patches. It pushes nothing. A review usually starts it on its own
once its findings are final (`[fixes] auto`). `wooper show <run-id>` lists `fixes.jobs` (each with
its `chat`, `status`, and `needs_you`) and `fixes.comments` (each comment's newest fix with
`status` `fixed`, `declined`, or `doesnt_hold`, its `reason`, `patch`, and `included`).

- Ask for a change to a fix in the fix agent's chat: `wooper ask <run-id> --chat <fix chat> 'Keep
  the old name in 2's fix.'`. It collects its fixes again when the turn ends.
- `wooper draft <run-id> include-fix <id>` or `leave-out-fix <id>` chooses which fixes
  `submit --with-fixes` would push. Only the user submits.
- The fix agent runs at `[agents.<ai>] fixes_level`: by default `full` on Devin and Claude Code,
  where it asks nothing and only Wooper's deny list stops it, and `auto` on Codex. At `ask` it
  waits on the user's confirmed answer for each command its mode wouldn't run.

## Approvals

A review at `review_level = "ask"` (or a Devin review at `"auto"`), the fix agent at
`fixes_level = "ask"`, and an Ask conversation can wait on the user. Show the user the request and
the option you'd suggest, then print it for them to confirm:

```sh
wooper approval <run-id> <request id> <option id> --print                    # a review's approval
wooper approval <run-id> <request id> <option id> --chat <chat id> --print   # a chat's
wooper approval <run-id> <request id> <option id> --guide '<text>' --print   # reject once, with guidance
```

A chat's question takes the option `answers` and one `--answer <text>` per question.

## Drafts

```sh
wooper draft <run-id>                                  # print the drafts
wooper draft <run-id> include 2                        # or leave-out 2
wooper draft <run-id> text 2 '**question:** Why ...?'  # replace finding 2's comment, label included
wooper draft <run-id> add src/api.go RIGHT 42 'Why sleep here?'
wooper draft <run-id> approve                          # or comment
wooper draft <run-id> message 'Thanks, this reads well.'
```

Change drafts only as the user asks; they post exactly as the drafts say. `add` refuses a line
outside the PR's diff, where GitHub takes no comment.

## Settings and the daemon

`wooper settings get` prints the settings `schemas/settings.json` describes, and
`wooper settings set '{"schedule": {"interval_minutes": 30}}'` saves part of them into
`~/.config/wooper/config.toml` (or `$WOOPER_CONFIG`), keeping its comments. Nothing needs a
restart. Prompting Time runs `wooper run`, which starts rounds on the schedule; `wooper pause` and
`resume` hold them, and `wooper check` runs a round now. After installing a new `bin/wooper`,
`wooper restart` restarts it in place while reviews go on, but stops each Ask conversation's
running turn.

## Common mistakes

- Running `submit <run-id>` to "check what it would post". Use `--print`.
- Answering an approval with `--expect` because the user said "approve it". The user confirms in
  Prompting Time.
- Reading `drafts.json` or `chats/` directly when `wooper draft` or `wooper show --asks` prints
  them, or writing them.
- Starting a new ask to follow up. Pass `--chat` so the agent keeps what it read.

More: README's "Ask about a review", "Ask conversations", "Try to break a PR (swarm mode)", "See
what a change does (change capture)", "Fix the comments (fixes)", "Submit a review", and
"Approvals"; AGENTS.md says why each confirmed command is confirmed.
