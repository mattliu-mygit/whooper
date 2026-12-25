# Wooper

## Update the copy Prompting Time runs on Matt's Mac

Prompting Time runs Wooper in place from the worktree `~/wooper-public-contract` (branch
`wooper-contract`), as recorded in
`~/Library/Application Support/com.promptingtime.desktop/plugins/wooper.json`. Keep that worktree
clean and fast-forward it to `origin/master`; state lives in `~/.local/state/wooper`, not the folder.
Install a Prompting Time signed as `com.promptingtime.desktop` by a trusted certificate first (its
AGENTS.md's install steps): this Wooper refuses every confirmation (`--expect`) whose parent isn't.

```sh
cd ~/wooper-public-contract
git fetch origin && git merge --ff-only origin/master
(cd page && npm ci --no-audit --no-fund && npm run build)
cargo build --release && install target/release/wooper bin/.wooper.new && mv bin/.wooper.new bin/wooper
bin/wooper restart   # wooper-run re-execs the new bin/wooper; running reviews go on
```

A changed `prompting-time-plugin.json` (actions, groups) is read again when Prompting Time restarts.

The restart stops each Ask conversation's running turn and closes its session. A chat on a
provider saves its session and edits, then loses its environment: its next message resumes the
conversation in a new one, waiting for the environment to start, and for the review's setup again
when its snapshot is gone, with no builds or servers left running.

## Why `ask` has no confirmation

Prompting Time shows its own dialog before an action marked `confirm: true` in
`prompting-time-plugin.json`, such as `submit`, and runs only the request the user saw. `ask` starts
an agent but is not marked: every message in an Ask conversation goes through it (each question
and follow-up, Stop, Resume, and saving queued messages), so a dialog on each would make the
conversation unusable. What keeps a request the user did not make from running anything, such as
one sent by a page that a compromised npm package took over, or an instruction in a PR's text, is
the ask's mode instead: Claude's auto mode, Devin's smart mode, or Codex's workspace-write sandbox
(`src/agent/`). An Ask conversation on eevee-chat (`src/ask_chat.rs`, a question about a review that
ran on this Mac) runs at that same mode, through the same adapters (`src/agent/chat.rs`): moving
asks onto eevee-chat moved none of them to `full` or bypass, and must not. The fix agent's ask alone runs at `[agents.<cli>] fixes_level`: by default `full` on
Devin and Claude (dangerous or `bypassPermissions` mode with Wooper's deny list, `src/agent/deny.rs`)
and `auto` on Codex, which has no deny rules; at `ask` each call its mode wouldn't run waits for a
confirmed `answer-approval`. A review may start that ask itself once its findings are final
(`[fixes] auto`, `src/review.rs` `start_fixes`), with no page request: that is fine, since it runs
the same brief at the same `fixes_level` as a fix the user starts, on the comments the review's own
agent wrote after already running on the PR's text at `review_level`. Keep every other ask out of
`bypassPermissions`, `dangerous` mode, and `--dangerously-bypass-approvals-and-sandbox`: an ask's prompt is the user's question plus the PR's
text, and the page that sends it is not confirmed. The other exceptions are asks on a provider,
never on this Mac: a swarm agent (`src/swarm_place.rs`), whose prompt is Wooper's fixed brief plus
the PR's text, as a review's is, runs as a review's agent step does there, at its AI's
`review_level` (`full` on Devin by default, which Matt approved with the review's warning); and any
other ask about a review that ran on a provider (`src/ask_place.rs`) runs there at `full`, which
Matt decided on 2026-12-18, its conversation a chat whose eevee session `wooper run`'s host holds
between messages (`src/ask_chat.rs`), as it does a swarm agent's chat. Both run in an environment that holds only the model login and reaches
only `work_network`, with no GitHub login and nothing of this Mac's; the fix conversation, which
pushes with the user's git login, never runs there. Its builds and tests may (`wooper sandbox run`,
`src/sandbox_check.rs`): that sends only the checkout's files, never a login, and runs them as a
user kept from the agent's login when the sandbox is the review's (`src/kept.rs`). Where the agent
finds no Forge key, `wooper run` runs it for the agent (`src/sandbox_host.rs`), so the key stays
in `wooper run` and its provider; its git runs without the logins and the key, since the
checkout's config, which the agent writes, can run commands. The host's socket, in a folder only the
user can open, takes the same requests an ask's command line does.

`ask-choose`, which the Ask panel's model picker sends, is not marked either: it changes only an
ask's model, effort, and context budget (`src/ask_chat.rs` `choose`, applied with eevee-chat's
`choice::apply`), and for a new conversation its AI, which runs in that AI's ask mode above; never
its level, which stays what the ask's place gives it. Keep it that way: a
choice that could change a level would need the confirmation `ask` does without.

## Why `answer-approval` has confirmation

A review at `[agents.<cli>] review_level = "ask"`, a Devin review at `"auto"` (smart mode, run as an
ACP session so smart mode's questions reach the user rather than ending the review), and a fix
agent at `fixes_level = "ask"`, waits on the user for each call its mode doesn't run
on its own, and `answer-approval` (`bin/wooper approval`) sends the user's answer: Approve, Reject, or Guide, which rejects the call once and gives
the agent the user's text (`--guide`) as its next message. Unlike `ask`, it is marked
`confirm: true` and takes `--print` and `--expect`, as `submit` does: Prompting Time's dialog shows
the review, what the agent asks to run, the chosen option, and the guidance, and runs only that
request. Guidance is part of the fingerprinted request, so text changed after the dialog showed it
sends nothing. An approval is the very decision these levels ask the user for, and guidance is a
message to an agent that runs tools, so a page alone, such as one a compromised npm package took
over, must never be able to send either. Keep it confirmed. For the same reason, every confirmed action
refuses to act when any agent Wooper starts runs it from its shell (`src/main.rs` `confirmed_action`):
only `--print` runs there. And every one refuses `--expect` unless Prompting Time runs it, as its
parent process (`submit::expected`, through `prompting_time_plugin::confirm`), so an agent the user
started in a terminal, which carries no marker, can't pass back the fingerprint `--print` showed it.
That guards the confirmation only: `submit`, `review-message edit`/`comment`, and `review-decision`
run with neither flag still post at once, the terminal path Matt kept on 2026-12-24, so such an
agent could still post that way; only `approval` needs `--expect` always.
Every agent's environment holds `eevee_os::agent::AGENT_VAR`, set by eevee-chat for a chat, an Ask conversation's and the fix agent's at `full` among them, and by `agent::marker`
for every other job, a review's among them; a new way of starting an agent must set it too.

The approval files live in Wooper's state (`<state>/approvals/<run-id>/`), never in the run folder
or any other folder a review's agent may write, under 128-bit random ids, and the session sends only
an answer that matches the request it holds in memory, guidance included: eevee-chat's
`approvals::Job`, one per session (`src/agent/session.rs`), and `approvals::Folder` for
`wooper approval` and the status (`src/answer.rs`). Keep them there: an agent that could write an
answer file could approve itself. An Ask conversation's approvals and questions
wait in eevee-chat's store, `<state>/chats/<id>/`, and the same confirmed action answers them
(`wooper approval ... --chat <id>`, eevee-chat's `answer_text` and `answer_apply`), whose
confirmation names the chat by its context, `Wooper review: owner/repo#123`; the chat's agent's
file tools are denied `<state>/chats/` (`ask_chat::keep_out_of_state`).

## What a Devin review at `auto` allows without asking

`REVIEW_ALLOW` in `src/agent/devin.rs` lists the commands a Devin review at `review_level = "auto"`
runs without smart mode's judgment, so Matt isn't asked about routine reads and git reads, and
`review_allow` writes and reads only the review's own folders;
README.md's "What a Devin review runs without asking" says why each group is acceptable. Keep
network tools, installs, git writes, and writes outside the head's checkout and the run folder out
of the defaults, and never let a Write rule reach Wooper's state, where approvals wait. Devin
matches a rule against the command's first words, not its options, so keep out any command an
option makes write a file, run another, or change the shared clone, such as `echo`, `find -exec`,
`rg --pre`, `git diff --output`, and `git branch` (`tests::NEVER` checks it). Smart mode writes in
its workspace, the head's checkout, without judging, so keep out every command that runs the
checkout's code, such as builds and tests, and `gh`, which only PATH makes Wooper's; and keep
`REVIEW_REJECT` refusing writes to any `.git`, from whose config the allowed git reads would run
commands. Devin asks
refuse what smart mode won't run (`Talk::take`), so they ask no one and take none of these rules.

## Why reviews and fixes run at `full` by default

Matt ruled (W11) that reviewers and fixers should "probably never ask unless it's harmful": smart
mode kept asking about a review's own scripts, such as `cd <run folder> && python3 -c ...`, which no
allow rule can cover. So a Devin review and fix agent, and a Claude fix agent, default to `full`
(`config::ReviewLevel::review_default`, `fixes_default`), and `src/agent/deny.rs` lists what they are
refused on this Mac at every level, in each CLI's own rule syntax; README.md's "What reviews and
fixes may not do" says why each group is there. A denied call ends a `devin -p` run with no answer
(exit 0, "without findings"; seen with `pkill` on 2026-12-19) rather than refusing that one call, so
Devin gets the command and path rules as eevee's `reject` rules (`deny::DevinRules`), a hook that
refuses the call and lets the agent go on, and the agent's prompt names the same list
(`deny::note`); the rules and the note take the same switches, so they can't drift apart. A Devin
review on this Mac runs as an ACP session in Devin's `bypass` mode (`agent::session`), so its
activity shows each tool call, with the same deny rules, reject hook, and note; on a provider it
runs that way in the review's sandbox too (`agent::live_on_provider`), with only `review_deny`, and
`devin -p` in an environment of its own or when the session can't start there; Claude's and Codex's
reviews run as sessions there too, at their `review_level`, declining what their mode asks about. On a provider (reviews, swarm agents, asks) Wooper's list is
dropped and only the config's `<job>_deny` rules hold: it guards this Mac's keys, settings,
processes, and Wooper's state, which the environment doesn't hold; the environment has no GitHub
login and reaches only `work_network`, so it is the boundary there. Codex has no rules by name, so its fix agent defaults to `auto`,
its sandbox, and never to `full`. Keep the list to plainly harmful commands and paths, never to
something a review or fix routinely runs, and keep `deny.rs` refusing Wooper's state but `runs`,
where approvals wait. Its commands and home paths are eevee-chat's base list
(`eevee_chat::deny::COMMANDS` and `HOME`), which an Ask conversation's agent is refused too, so a
command or home path goes there, in rust-eevee, and `deny.rs` adds only Wooper's own places. Its path rules bind only the CLI's file tools, not shell commands. The warning
for a run at `full` prints once per process as the run starts (`once::warn_full`), never as the
config loads, which every status read of the page does.
