<h1 align="center">Whooper</h1>

<p align="center">
  <b>A PR review agent that drafts, and never posts on its own.</b><br>
  It finds the pull requests waiting on you, reviews each in a coding-agent run of its own,<br>
  and keeps the findings and a draft review until you pick what to submit.
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-111?logo=rust&logoColor=DEA584">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-111?logo=apple&logoColor=white">
  <img alt="Solid 2" src="https://img.shields.io/badge/Solid%202-111?logo=solid&logoColor=7FA4D8">
  <img alt="Claude Code, Devin, or Codex" src="https://img.shields.io/badge/AI-Claude%20Code%20%C2%B7%20Devin%20%C2%B7%20Codex-444">
  <a href="https://github.com/mattliu-mygit/prompting-time"><img alt="Prompting Time plugin" src="https://img.shields.io/badge/Prompting%20Time-plugin-444"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/whooper-review-ask-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/images/whooper-review-ask-light.png">
    <img src="docs/images/whooper-review-ask-light.png" alt="A review in Whooper's page: the PR's split diff with Whooper's draft comment on a changed line, its suggestion to approve once CI passes, and the Ask panel answering a question about the PR.">
  </picture>
</p>

Whooper reads your review requests on GitHub and the review asks in one Slack channel, reviews each
PR with Claude Code, Devin, or Codex CLI (one setting picks), and puts the result in front of you:
a verdict, a plain-words walkthrough of the PR, and draft comments on the lines that matter. You
choose the comments, edit the message, and submit one review. Its agents hold no GitHub login;
Whooper reads GitHub for them, read-only.

## What it does

- 📬 **Finds the work.** Each round syncs your GitHub review requests and polls a Slack channel for
  review asks, then queues what needs a first review, a re-review after new commits, or a follow-up
  on your earlier comments. `bin/whooper run` repeats this on your schedule.
- 🤖 **Reviews each PR in a run of its own.** Two worktrees (head and merge base), your repo's
  setup script, the skills your config names, and the PR's conversation. When the diff touches Go,
  JavaScript, or TypeScript, the run also measures which changed lines no test ran and links
  changed code to its callers; with gremlins installed, it checks whether the tests notice a small
  change to the changed Go lines.
- 🧭 **Explains the PR in plain words.** A walkthrough opens with what the PR is for, why, what
  changes for a caller, how it works, the design choices it made, and the terms it uses, then the
  places to look in the order to read them.
- 💬 **Answers questions about a review.** The Ask panel starts an agent that reads the review's
  record and the code; follow-ups queue while it answers, and an answer can become a draft comment
  or part of the review's message.
- ✅ **Posts nothing without you.** `bin/whooper submit` (Submit review on the page) posts one
  review built from the findings you picked. In Prompting Time, every action that posts to GitHub
  waits for you to confirm the exact request.
- 🔐 **Agents never hold your GitHub login.** Every agent and every script that runs the PR's code
  gets no GitHub credential; Whooper reads GitHub for them through an allowlist of reads.
- 🥞 **Understands stacks.** Stacked PRs group together, a queued stacked PR diffs from its
  parent's current head, and a rebase that changed no code carries the review forward.
- 🧪 **Reviews your local work too.** `bin/whooper review-local-work` gives a branch and its uncommitted
  changes the same review before any PR exists, for coding agents to call while they develop, and
  Swarm starts agents that each try to break a change from one angle.
- 🎬 **Shows what a change does.** Capture runs the change at its base and its head, as screenshots
  or outputs, and the page plays them before and after with red boxes on what differs.
- 🗂️ **Keeps a queue you can steer.** Request a review by link, rerun one, park or remove one, and
  see why a review failed, with one cause such as "Docker isn't running" for every review it stops.

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/whooper-reviews-queue-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images/whooper-reviews-queue-light.png">
        <img src="docs/images/whooper-reviews-queue-light.png" alt="The Reviews list: sections for Ready to approve, Needs a look, Review failed, and Reviewing with four reviews queued, each row with its PR, author, and findings.">
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/whooper-review-walkthrough-dark.png">
        <source media="(prefers-color-scheme: light)" srcset="docs/images/whooper-review-walkthrough-light.png">
        <img src="docs/images/whooper-review-walkthrough-light.png" alt="A review's walkthrough: the verdict, About this PR with why, what it does, how it works, design decisions, where it fits, and terms, beside the layers and places to look.">
      </picture>
    </td>
  </tr>
  <tr>
    <td><b>Reviews.</b> Today's reviews by status, and the queue in the order it runs.</td>
    <td><b>Walkthrough.</b> The verdict, the PR in plain words, and the places to look.</td>
  </tr>
</table>

<sub>The screenshots are the page drawn by its fake host with invented reviews.</sub>

## Quick start

Whooper needs `gh` signed in, [slackdump](https://github.com/rusq/slackdump) signed in when it reads
Slack, `git`, `docker`, the CLI of the AI you pick signed in, and Rust 1.88 or later to build it.
[Set it up](#set-it-up) has the details.

```sh
git clone https://github.com/mattliu-mygit/whooper.git && cd whooper
mkdir -p bin && cargo build --release && install target/release/whooper bin/.whooper.new && mv bin/.whooper.new bin/whooper
mkdir -p ~/.config/whooper && cp examples/config.example.toml ~/.config/whooper/config.toml   # fill it in
git clone --filter=blob:none --no-checkout https://github.com/<owner>/<repo>.git ~/.cache/whooper/repos/<owner>-<repo>
bin/whooper run        # runs rounds on the schedule until you stop it
bin/whooper check      # from another terminal: a round now
bin/whooper status
```

Or install it in [Prompting Time](https://github.com/mattliu-mygit/prompting-time) from a release
archive, or from this folder after `npm ci && npm run build` in `page/`, and use its page
([Whooper in Prompting Time](#whooper-in-prompting-time)).

## Overview

Whooper finds the pull requests one GitHub user is expected to review or re-check, and reviews
them with coding-agent runs; one setting picks the AI, Claude Code, Devin, or Codex CLI. It reads the user's review requests on GitHub and review asks in one
Slack channel, reviews each PR in a run of its own, and keeps the findings and a draft review for the user. It posts nothing to
GitHub on its own: `bin/whooper submit` posts one review built from the findings the user picked. Its
agents hold no GitHub login: Whooper reads GitHub for them, read-only
([GitHub access of agents](#github-access-of-agents)).
`bin/whooper run` repeats all of this on the schedule the config sets.

## Set it up

Whooper needs `gh` logged in, the CLI of each AI the config uses signed in ([Choosing the AI](#choosing-the-ai)), `git`, and `docker`;
and, when the config has `[slack]`, [slackdump](https://github.com/rusq/slackdump) logged in to the
Slack workspace (`slackdump workspace new <name>`, through a browser) and `sqlite3` (macOS has it),
which reads slackdump's search results. Without `[slack]`, the poll reads no Slack
([The Slack poll](#the-slack-poll)). Whooper is one
program, `bin/whooper`, with a subcommand for each command, such as `bin/whooper status`; a release
archive ships it built for both Mac processors, and another for Linux on x86_64
([On Prompting Time's cloud instance](#on-prompting-times-cloud-instance)). In a checkout, build it with
`mkdir -p bin && cargo build --release && install target/release/whooper bin/.whooper.new && mv bin/.whooper.new bin/whooper`
(Rust 1.88 or later); the `mv` swaps it in whole, safe while Prompting Time runs the folder.
[gopls](https://go.dev/gopls/) is optional: with it, a review links changed Go code to its callers with
Go's own tools rather than by name search ([How a review run works](#how-a-review-run-works)). So is
[gremlins](https://github.com/go-gremlins/gremlins) (`go install
github.com/go-gremlins/gremlins/cmd/gremlins@v0.6.0`): with it, a review checks whether the tests notice a
small change to the changed Go lines they run. So is
the `go` command, with which a review measures which changed Go lines no test ran and runs the example
inputs its run chose, at the head and at the merge base, and `node`, with which it measures the changed
JavaScript and TypeScript lines of a package whose tests run with Vitest or Jest, and links changed
JavaScript and TypeScript code to its callers with the TypeScript 5 or 6 the package installed rather than by
name search. A package's TypeScript 7, which has no JavaScript API, gets name search, and the review says so.

1. Copy `examples/config.example.toml` to `~/.config/whooper/config.toml` and fill it in. Everything
   that identifies you, your company, or your repos lives there: your GitHub login and name, the
   GitHub orgs, the Slack workspace and channels, the bots on both sides, the AI the jobs run
   on and each AI's models, the skills a review loads, and one table per repo
   ([Choosing the AI](#choosing-the-ai)).
2. For each repo, optionally copy `examples/setup.example.sh`, `teardown.example.sh`, and
   `repo-notes.example.md` next to the config and name them in the repo's table. Setup prepares
   what a review needs beyond the two checkouts, such as dependencies or a database; teardown
   removes it; the notes go into the review prompt.
3. Make a partial clone of each repo, which fetches file contents only when a checkout needs them:

   ```sh
   git clone --filter=blob:none --no-checkout https://github.com/<owner>/<repo>.git ~/.cache/whooper/repos/<owner>-<repo>
   ```

4. Sign gh in to GitHub (`gh auth login`). Whooper reads and posts with that login, and reads
   GitHub for its agents with it, which hold no login of their own
   ([GitHub access of agents](#github-access-of-agents)).

Whooper follows the XDG Base Directory spec: the config is under `$XDG_CONFIG_HOME/whooper`
(default `~/.config/whooper`, or set `WHOOPER_CONFIG` to the file), runs and records under
`$XDG_STATE_HOME/whooper` (default `~/.local/state/whooper`), and clones under
`$XDG_CACHE_HOME/whooper` (default `~/.cache/whooper`), beside the caches in `derived/` that only
save time ([Caches](#caches)). The checkout holds no private data.

### Skills

A review loads skills, folders with a `SKILL.md`, by name: `[review] skills` for every file, and
`[[review.skill_sets]]` rules for the files a PR changes, such as `frontend-review` for
`frontends/**`. A PR wholly under one rule loads only its skills, and a mixed PR loads every list
its files take, with the prompt saying which list goes with which files
(`examples/config.example.toml`).

`[skills]` says where they come from. By default Whooper fetches
[mattliu-mygit/skills](https://github.com/mattliu-mygit/skills) at the tag `v1` into
`$XDG_CACHE_HOME/whooper/skills` (default `~/.cache/whooper/skills`). `local_dir` names a folder of
your own skills, such as `~/.claude/skills`: a skill there replaces the repository's skill of the
same name, and its other skills load too. `repo` takes a GitHub `owner/name` or any address git
fetches, and `repo = ""` turns the repository off, which needs a `local_dir`.

```toml
[skills]
repo = "mattliu-mygit/skills"   # the default
ref = "v1"                      # a tag, branch, or commit; the default is v1
local_dir = "~/.claude/skills"  # optional
```

A tag or commit is fetched once and never again, since a released tag does not move; a branch is
looked up with `git ls-remote` at each review and fetched when it moved. When the repository cannot
be reached, a review uses the copy fetched last for that ref and says so on its error output; with
no copy fetched before, the review fails and says why. A review also fails, before its agent
starts, when it names a skill neither source has.

Each review links every skill it can load into `skills/` in its run folder, and its prompt has the
agent read each skill's `SKILL.md` there instead of loading a skill by its own lookup, so Claude
Code, Devin, and Codex read the same copies whatever skills each would find on its own. The asks
about a review read the same folder. `run.json` records a content hash of each skill (`skills`) and
where it came from (`skill_sources`: `local`, or the repository and commit).

## Choosing the AI

`ai` at the top of the config picks the AI every job runs on: `"claude"` (Claude Code), `"devin"`
(Devin), or `"codex"` (Codex CLI, OpenAI's `codex`). Left out, every job runs on Claude Code. In
Prompting Time it is the **AI** setting. Each needs its command installed and signed in:

- Claude Code: `claude`, signed in once with `claude` and `/login`.
- Devin: `devin`, signed in with `devin auth login`.
- Codex CLI: `codex`, signed in with `codex login`. It needs no model setting: it uses the model in
  `~/.codex/config.toml`, unless `[agents.codex] review_model` names one.

Every run thinks at medium: Claude Code gets `--effort medium` and Codex
`model_reasoning_effort="medium"`, unless `[agents.claude] effort` or `[agents.codex] effort` names
another level (**Thinking level** in Prompting Time). Devin's model names carry their own level, such
as `claude-opus-5-5-medium`.

Asks run on the AI's `review_model` unless its `ask_model` names another, such as a faster one:
`ask_model = "claude-opus-5-5-medium-fast"` under `[agents.devin]` answers Ask on Devin's fast Opus
while reviews stay on `review_model`. A follow-up passes the model too, so a conversation that
started on another model moves to `ask_model`. Request lookups, rewriting places, and explaining a PR stay on
`review_model`. In Prompting Time it is **Model for Ask** under each AI's models.
The fix agent runs on its AI's `fixes_model`, else its `swarm_model`, else the model for Ask ([Fix
the comments](#fix-the-comments-fixes)).

`[agents.<ai>] review_level` says how much a review's agent may do without asking you (**What a
review may do** in Prompting Time). Left out, a Devin review runs at `"full"` and a Claude Code or
Codex review at `"auto"`: either way the review asks you nothing.

- `"full"`, Devin's default: everything allowed without asking, on this Mac, but what [Whooper's
  deny list](#what-reviews-and-fixes-may-not-do) names, which Devin refuses without asking and the
  review's prompt names; on a provider, everything but your own `review_deny` rules. Devin
  runs in its dangerous mode, so the scripts a review writes, such as `cd <run folder> && python3 -c
  "import json; ..."`, run without waiting on you, which smart mode can't promise. Codex runs with no
  sandbox and no deny list, since Codex has no rules by name, so it runs at `"full"` only when you
  set it. The first run at `"full"` in a command says so once on its error output, in the review's
  log, not on every status read: `whooper: warning: Devin reviews and fixes run in dangerous mode
  with Whooper's deny list; set review_level = "auto" (and fixes_level = "auto") under
  [agents.devin] to be asked instead`.
- `"auto"`, Claude Code's and Codex's default: the AI's own safe mode. Claude Code runs in auto mode
  and Codex in its `workspace-write` sandbox; what the mode doesn't allow is refused, since nobody
  answers. Devin runs in smart mode on its ACP server (`devin acp`), where a fast model runs the
  calls it judges safe, and each call smart mode won't run on its own waits on the review's page
  for your answer, as at `"ask"`: `devin -p` would reject the first such call and end the review
  without findings. The commands a review routinely runs are allowed by rule, so they never wait on
  you ([What a Devin review runs without asking](#what-a-devin-review-runs-without-asking)).
- `"ask"`: the agent asks you before what its mode doesn't run on its own. Devin, in its
  accept-edits mode, asks before each command its rules don't allow; Codex asks before anything but
  the reads it trusts. Each request shows on the review's page with **Approve** (the call runs
  once), **Reject** (the call is refused once and the agent goes on), and **Guide** (a text box:
  the call is refused once and the agent gets your text as its next message, about the call it just
  tried), and the queue's row says `Waiting on your approval since 3:42 PM · Run make test`.
  Prompting Time confirms your answer before the agent gets it, showing the review, what the agent
  asks to run, the option you chose, and your guidance. The review waits for your answer, within
  `[review] timeout_minutes`, which keeps running.

What `"full"` means: the agent can do anything a program you start can, as you, on this Mac, with
your files and the network, except what the deny list refuses. That was already true of every review
that runs the PR's tests: `go test` or `npm run` runs the PR's code, which no rule limits. The deny
list stops the agent's own harmful commands, such as one a prompt injection in the PR asks for, not
the PR's code.

### What a Devin review runs without asking

At `review_level = "auto"`, a Devin review's config allows these by rule, in Devin's permission
syntax, so they run without a fast model's judgment and never wait on you. `Exec(git status)`
allows every command that starts with the words `git status`, whatever follows. Devin reads the
shell line: a chain or pipe (`;`, `&&`, `|`) runs only if each of its commands is allowed, and a
redirect (`cat a > b`), a `$(...)`, a `VAR=x` before the command, or a path such as `/bin/cat` goes
to smart mode. It doesn't read the arguments, so the list holds only commands that no option makes
write a file or run another, and none that runs code the agent can write.

- **Reading and searching**: `cat`, `head`, `tail`, `grep`, `ls`, `wc`, `jq`, `diff`, `stat`,
  `pwd`. Devin's own file, search, and glob tools read without asking too.
- **git's reads**: `git status`, `blame`, `rev-parse`, `ls-files`, `merge-base`, `cat-file`. None
  of them reaches GitHub; `git fetch`, `git push`, and the other git commands still ask.
- **Whooper's reader**: `ask-read`, Whooper's own script first on the review's PATH, which sends
  the read to Whooper; Whooper runs only its allowlisted reads of the repos it reviews. It is
  allowed at every level. `gh` is not: only PATH makes it Whooper's reader rather than
  the real `gh`, and a review doesn't call it.
- **Its folders**: `Write` and `Read` of the head's checkout, where it starts, and the run folder,
  where it writes `findings.json`, notes, and scratch files (`TMPDIR`); `Read` of the merge base's
  checkout, the asks' checkouts that `ask-read pr` fetches, and Whooper's `schemas/`. Whooper's state,
  where your approvals wait, is in neither writable folder.

It may not write a `.git` file or folder, or anything in one, anywhere (`Write(/**/.git)`, refused
by a hook that lets the review go on). git's reads run commands only from a git config, such as
`core.fsmonitor`, hooks, or a filter; a `.git` the agent wrote in its checkout, such as a file
pointing git at a config it wrote, would make the allowed `git status` run them.

Everything else still goes to smart mode, which asks you about what it won't run on its own:
builds and tests (`go test`, `cargo test`, `npm run`, `make test`, `pytest`, and the rest), network
tools such as `curl` and `wget`, installs (`npm install`, `pip install`), git's writes such as
`git commit` and `git push`, `gh`, writes outside the two folders, and any command not listed. That
includes reads with an option that writes or runs: `echo`, `find` (`-exec`, `-delete`), `sed`
(`w <file>`), `sort` (`-o`), `uniq` (an output file), `tree` (`-o`), `file` (`-C`), `rg` (`--pre
<command>`), `git diff`, `git log`, and `git show` (`--output=<file>`), `git grep` (`-O<command>`),
and `git remote` and `git branch` (`git remote -v add`, `git branch -a -m` change the shared
clone). Smart mode still runs these when it judges the call safe.

Why builds and tests aren't on the list: smart mode writes in its workspace, the head's checkout,
without judging the write (Devin 3000.11.234, 2026-12-22), and a build or test runs the checkout's
code, so an allowed `go test` would run whatever the agent just wrote, with no judgment at either
step. A prompt injection in the PR could use that to run anything as you, Whooper's state included.
Smart mode now judges each build and test, and runs the routine ones on its own. It judges the
command, not the code the command runs: running a PR's tests still runs the PR's code, as you, on
this Mac, with your files and the network, as `review_level = "full"` (Devin's dangerous mode, the
default) does for every command. Add a build or test with `review_allow` if your repos' tests
should run without that judgment, knowing it runs what the agent writes.

Why the rest is acceptable: the reads and git's reads change nothing, run nothing the agent can
write, and the broker reads only.

`[agents.devin] review_allow` adds rules in the same syntax, such as
`review_allow = ["Exec(docker compose ps)", "Exec(make lint)"]`; with `review_allow_replace = true`
they replace the defaults above, folder rules included, so only they and `ask-read` run without a
fast model's judgment. Each rule must be non-empty text with no spaces around it. Both apply only
at `"auto"`: at `"ask"` you chose to be asked, and at `"full"` nothing asks. Your own allow rules in
`~/.config/devin/config.json` apply at every level, as before.

Devin asks don't ask you: their smart mode refuses what it won't run on its own, and the agent goes
on without it, so they take none of these rules, nor the deny list below.

Claude Code takes only `"auto"`: its review returns its findings as a structured answer, which only
a one-shot run gives, and eevee runs a one-shot Claude only at auto on this Mac. Asks, polls, and the
other jobs keep their own levels.

`[agents.<ai>] fixes_level` says the same of the fix agent ([Fix the comments](#fix-the-comments-fixes)),
on the AI the swarm runs on (**What the fix agent may do** in Prompting Time). It takes the same
values, on every AI, Claude Code too. Left out, it is `"full"` on Devin and Claude Code, with the
deny list (Claude Code's `bypassPermissions` mode, whose deny rules hold there too), and `"auto"` on
Codex, whose `workspace-write` sandbox runs installs, tests, and `git commit` in the fix's checkout
without asking and refuses writes outside it, since Codex has no deny list. At `"auto"` on Devin or
Claude Code the fix agent runs as every other ask does, where nobody answers, so its mode refuses
most of what a fix needs, such as installing dependencies, running tests, and `git commit`, and it
commits nothing. At `"ask"` each request waits at the top of the review's page as a review's does,
and Prompting Time confirms your answer before the agent gets it; Claude Code asks in its default
mode, before each command and edit its rules don't allow. `"full"` warns once per run, as
`review_level` does.

### What reviews and fixes may not do

A Devin review and fix agent, and a Claude Code fix agent, are refused these on this Mac at every
level, without asking, by deny rules in the CLI's own syntax (`src/agent/deny.rs`). Deny beats every
allow rule. At `"full"`, the default, they are all that stops the agent.

A call a Devin deny rule names doesn't just fail: Devin ends the whole run there, exit 0 with no
answer, so a review that tried `pkill` ended "without findings". So Devin gets each command and path
rule (`Exec`, `Write`, `Read`) as an eevee reject rule instead: a hook Devin runs before
each call tells the agent the call isn't allowed, naming the rule, and the agent goes on. eevee
keeps them as deny rules too, so a call the hook misses still ends the run rather than running. A
rule of yours in another form, such as `mcp__deploy__*`, stays a deny rule. The agent's prompt also
ends with the same list, generated from `deny.rs` and your `review_deny` or `fixes_deny`, telling it
not to run any of it, not even to see whether it works, and to `kill` a process it started by its ID
instead.

On a provider ([Reviews on a provider](#reviews-on-a-provider)) a review, a swarm agent, and an
ask get none of this list, only your own `review_deny` or `fixes_deny` rules, and their prompts name
only those. The list guards this Mac: its keys, settings, Keychain, and processes, and Whooper's
state, none of which the environment holds. The environment holds no GitHub login, so a `git push`
or `gh` write fails there anyway; it reaches only `work_network`'s hosts; and what the agent
breaks there, with `rm -rf /` or `pkill`, is a throwaway environment, so the environment is the
boundary. Keeping the list there would only end reviews that try a harmless `pkill`.

The commands and your home folder's files are eevee-chat's base deny list
(`eevee_chat::deny::COMMANDS` and `HOME` in rust-eevee), which an Ask conversation's agent is
refused too; Whooper adds its own state.

- **Another user**: `sudo`, `su`, `doas`.
- **Pushes and GitHub writes**: `git push`, `git remote add`, `git remote set-url`, `git config
  --global`; `gh pr create`, `merge`, `comment`, `review`, `edit`, `close`, `reopen`, `ready`;
  `gh issue create`, `comment`, `edit`, `close`, `reopen`, `delete`, `transfer`; `gh release`;
  `gh repo create`, `delete`, `edit`, `rename`, `archive`, `fork`; `gh workflow run`, `enable`,
  `disable`; `gh run cancel`, `rerun`, `delete`; `gh secret`, `gh variable`, `gh label`;
  `gh gist create`, `edit`, `delete`; `gh auth`; and `gh api -X`, `--method`. Whooper's `gh` only
  reads and the agent holds no GitHub login, so these fail anyway; they are refused in case either
  changes.
- **Credentials, other machines, and the Mac**: `security` (the Keychain), `ssh`, `scp`, `sftp`,
  `osascript`, `launchctl`, `defaults write`, `crontab`, `chown`, and `pkill` and `killall`, which
  stop processes the agent didn't start (`kill` of a process ID stays allowed).
- **Deleting your home folder or the disk**: `rm -rf /`, `rm -rf ~`, `rm -rf ~/`, `rm -rf $HOME`.
- **Global installs**: `brew`, `npm install -g` (and `--global`, `npm i -g`), `pip install --user`,
  `pip3 install --user`. Installs into the checkout, such as `npm ci`, run.
- **Writes to your files**: `~/.ssh`, `~/.config`, `~/Library`, `~/.gitconfig`, the shells' startup
  files (`~/.zshrc`, `~/.zshenv`, `~/.zprofile`, `~/.zlogin`, `~/.bashrc`, `~/.bash_profile`,
  `~/.profile`), and the agent CLIs' own config, which loads in every later session: `~/.claude`'s
  `skills`, `settings.json`, `settings.local.json`, `CLAUDE.md`, `hooks`, `agents`, `commands`, and
  `plugins` (its `projects`, where agents keep memory notes, stays writable), `~/.claude.json`,
  `~/.codex`, and `~/.cursor`.
- **Writes to Whooper's state**: every entry but `runs`, so its approvals, chats, sessions, and
  locks, but not the run folder the agent writes its findings in.

A command rule matches the words a command starts with: `Exec(git push)` (Claude Code's `Bash(git
push *)`) refuses `git push origin main` but not `git -C dir push`. Path rules hold for the CLI's
file-editing tools only; neither CLI checks a shell command's paths against them, so a shell
command such as `rm -rf ~/.ssh` is stopped only when its words match a command rule. Another
review's run folder sits beside the agent's own, so it isn't covered. The list is meant to stop a
mistake or an injected instruction that names the harm plainly, not an agent set on getting around
it.

`[agents.devin] review_deny` and `fixes_deny`, and `[agents.claude] fixes_deny`, add rules in the
CLI's syntax, such as `review_deny = ["Exec(terraform apply)"]`, on this Mac and on a provider; with
`review_deny_replace = true` (or `fixes_deny_replace`) they replace Whooper's list. Every Slack tool
stays denied either way.

To run one job on another AI, name it in `[jobs]`: `review`, `ask` (answers your questions about a
review), `poll` (reads the Slack ask channel), or `rewrite_places` (which also runs `whooper explain`). The settings form shows these
under **Advanced**, each "Same as above" until you pick one. A config from before `ai` keeps
working as it did: its `[jobs] review` is the AI above, asks run on the review's AI unless
`[jobs] ask` names one, and rewriting places runs on the ask's AI.

What differs between them:

- Every AI shows what an ask does as it goes. Claude Code and Devin show an answer word by word,
  Codex message by message.
- Codex has no rules that allow or block one command by name, so its sandbox limits each job
  instead. A review may write in its checkouts, the run folder, and Whooper's clone, and use the
  network, with no GitHub login, reading GitHub through Whooper; git commands that write in the PR's checkout, such as `git add`,
  fail there. Polls and rewriting places can only read files: rewriting places can't run `gh` or
  `whooper ask-read`, only read the review's record and search the web. Asks get the review's
  sandbox, with their workspace and the Go build cache writable; Codex has no mode that judges
  each call, as Claude's auto and Devin's smart do.
- Devin keeps every session in one store, which Devin Desktop lists. Whooper's Devin runs keep
  theirs in a store of Whooper's own, `~/.local/state/whooper/devin-sessions`, by setting
  `DEVIN_SESSIONS_DIR` for each run, so reviews, asks, and polls stay out of Desktop's list; the
  login, plugins, and config stay the user's. `[agents.devin] sessions` picks this: `"separate"`
  (the default), `"delete"` (the user's store, each session deleted once no run needs it, as before),
  or `"keep"` (the user's store, nothing deleted, so each run can be opened in Desktop). In both
  stores Whooper deletes a run's session once its transcript is saved, and an ask's once its
  conversation ends. `bin/whooper clean --devin-sessions` lists the sessions Whooper's runs left in
  the user's store, and with `--yes` deletes them ([Disk use](#disk-use)).

## Run it

`bin/whooper run` runs Whooper until you stop it. Each round is `bin/whooper round`, which runs the
steps below: a sync ([Sync with GitHub](#sync-with-github)), fetch, poll, and select, then for each selected item a dry-run review, and it prints what each step prints. The round runs `[review] local_parallel` reviews at once (3 by default, at most 8; `parallel`, its old name, still counts, and the config check warns to rename it), or `[review] provider_parallel` (5 by default, at most 32) when reviews run on a provider ([Reviews on a provider](#reviews-on-a-provider)), starting them in the order select chose them, but on this Mac starts the next only while fewer than 2 run when the Mac's 1-minute load average is above `[review] busy_load_per_cpu` (2.5 by default; set it in the config file, as the settings form does not show it) times its CPU cores, and says so, as do the queued reviews' rows ("starts next · held: the Mac is busy (load 29.5)"), and prints each review's error output once the review ends, each line marked with its PR. A fix agent a review started on its own ([Fix the comments](#fix-the-comments-fixes)) counts as a review toward `local_parallel` while it runs, and while one runs and a review waits, the queued reviews' rows say so ("held: an automatic fix agent runs"), even when reviews alone fill the slots; with reviews on a provider it takes none of `provider_parallel`, since it runs on this Mac, where the 6 swarm checkout folders per repo bound how many run. The config's
`[schedule]` sets when: a round starts `interval_minutes` after the last poll started, the first at
once, or as the last round ends when that time passed, but only between `start` and `end` on the
listed `days`, and otherwise whooper-run waits for the next start. The defaults are 15 minutes, 10:00
to 18:00, Monday to Friday. A round whose reviews still run `interval_minutes` after its poll, or its
last check's, started checks beside them ([Check now](#check-now)), as Check now does, so a Slack ask
or a review request that comes while a round of long reviews runs waits for no more than the
interval and a free slot, not for the round to end; whooper-run asks for that check within the hours
and while not paused, and notes when it next asks, as a Unix time, in `<state>/next-check`. When a review
finishes or fails, unless you parked its PR ([Park a review](#park-a-review)), whooper-round runs
`[schedule] notify`, if the config names one, as
`<notify> <title> <message>`. When a review stops at a cause that stops every review, such as a
setup script that cannot reach Docker ([See reviews](#see-reviews)), the round starts none of its
other reviews: each waits for the next round, which reviews it again, while the reviews already
running go on to their end. Only one copy runs at a time:
whooper-run holds the lock `<state>/run.lock` and refuses to start while another whooper-run holds
it. To run it in the background with a log:

```sh
bin/whooper run >> ~/.local/state/whooper/run.log 2>&1 &
```

Five commands work from a terminal and from Prompting Time, which runs them and watches the state
directory for changes:

```sh
bin/whooper check          # asks whooper-run for a round now, even while paused; the page's Check now
bin/whooper sandbox run -- make test   # runs a build or test of this checkout in a sandbox on the provider (Run builds and tests in a sandbox)
bin/whooper pause          # whooper-run skips each round it comes to, and logs that it did
bin/whooper resume         # ends the pause
bin/whooper restart        # restarts whooper-run in place with bin/whooper as it is now; running reviews go on
bin/whooper status  # what runs, whether Whooper is paused, the next and last rounds, each of the last 15 days' rounds by result, and the reviews
```

A pause lasts until whooper-resume ends it or whooper-run starts again: whooper-run deletes the
pause when it starts, so when Prompting Time opens and starts whooper-run, Whooper runs.

### Check now

`bin/whooper check`, the page's Check now, runs a whole round now, whatever the `[schedule]` hours
and a pause: the sync, the fetch of the review requests waiting on you, the Slack poll, select, and
the reviews. It writes `<state>/check-now`, which whooper-run looks for every 200 ms; while no round
runs, whooper-run deletes the file and starts `bin/whooper round` as it starts a scheduled one, so
the round is whooper-run's, Stop and Restart treat it the same, and the next scheduled round comes
`interval_minutes` after it started. A sync whooper-run runs on its own stops for it, since the round
syncs first. The round notes in its `round.json` which step it is at, `step`: `sync`, `fetch`,
`poll`, `start`, then `reviews` once it started every review that may start now; whooper-status
gives it as `round.step`. whooper-check follows that file, says each step on its error output, and
prints the page's words for it (`Checking GitHub…`, `Fetching requests…`, `Reading Slack…`,
`Starting reviews…`), and once the round reaches `reviews`, or ends, it prints what the round
started, without waiting for the reviews to end: for example `2 reviews started, 1 queued until its
PR settles`, with `1 waits for a free slot`, `1 not started: merged or closed on GitHub`, and `1
waits for the next round` when the round says so, or `Nothing new to review`. A round whose poll
failed fails the command with the round's reason.

While a round runs its reviews, as for an hour, whooper-check starts no second round: that round
takes `check-now` within 200 ms and runs the sync, fetch, poll, and select beside its reviews, each a
process of its own, with `round.json`'s `step` back at `sync` through `start` and its `check` holding
when whooper-check asked. It adds to the end of its own queue only the PRs whose review neither runs,
waits in its queue, nor waits for its PR to settle, so no PR gets a second review, and starts them
as its free slots and `[review] local_parallel` or `provider_parallel` allow. Once it started those that may start, it writes
`<state>/last-check.json` and `step` is `reviews` again; whooper-check prints what the check added,
for example `Checked while a round runs: 1 review started` or `Checked while a round runs: 1 waits
for a free slot`, or fails with why when a step failed, and the round goes on. The round keeps
running while its check runs, even with no review left. While a whole round syncs, fetches, polls,
or selects, whooper-check asks for nothing and prints `A round was already running: 1 review
started` once that round reaches `reviews`; while a check beside a round's reviews runs, it follows
that check. Without whooper-run it fails, saying so, and asks for nothing; a whooper-run from before
whooper-check, which never takes the file, fails it after 10 seconds.

The page's Check now says each step on the button and on its line under the bar while any round, or
a check beside a round's reviews, syncs, fetches, polls, or starts reviews, and then what started, or
`Failed:` and why. Without whooper-run it says `Whooper isn't running.` with Start, which asks
Prompting Time to start whooper-run, as its Start does, so Prompting Time stays the one that starts
and stops it. Once Prompting Time started it, the page runs Check now, asking again every 250 ms for
up to 10 seconds while whooper-check says whooper run is not running, since whooper-run takes
`run.lock` a moment after it starts. When Prompting Time does not start it, such as for a missing
program, the line says `Failed:` and Prompting Time's reason. Check now holds no other button.

### Reviews you ask for start now

A review you ask for, with Rerun, Review anyway, or `bin/whooper request --queue`, and the queued
reviews a sync you run or Start now starts ([Queued reviews a sync you run starts](#queued-reviews-a-sync-you-run-starts)),
start now, not at the next round, whatever the `[schedule]` hours: once the command queued it, it writes
`<state>/run-now`, which whooper-run looks for every 200 ms. While no round runs, whooper-run then
takes the file and starts `bin/whooper round --user`, a round of the reviews you queued alone: the
recheck list's items whose record says `retry`, or whose start-now file asks for them, and that no
review started since, and the items whose wait for their PR to settle ended ([Wait for a quiet
PR](#wait-for-a-quiet-pr)). It skips the
cleanup, the sync, the fetch, and the Slack poll, so the reviews start within a second; it uses
`[review] local_parallel` or `provider_parallel` and the limit of 2 at once for reviews you asked for as any round does; it leaves
`last-round.json` to the scheduled rounds and adds itself to the history, with the reason `reviews
you queued`, only when it reviewed something. The scheduled round keeps its time, or starts once
this round ends when that time passed meanwhile. While a round runs, that round takes the file
instead, each time a review ends and every 200 ms meanwhile, and adds the reviews you queued to its
queue after the ones you asked for that wait and before the rest, so each starts in the next free
slot; a PR it already waits to start for another reason moves up. Its `round.json` lists the PRs
that wait to start, in order, as `queued`.

The command waits up to 3 seconds for each review to start or take its place in a round's queue,
and says which: `started another review of owner/repo#12 at 0123456789ab`, or `queued …; it starts
when a review finishes (2 ahead)`. While Whooper is paused, the file stays and the command says
`queued …; Whooper is paused, and whooper resume starts it`: resume starts the reviews. While no
whooper-run runs it says so, and whooper-run starts them when it starts, as it does any review you
queued that an older Whooper left for the next round. A restart in place keeps the file, the pause,
and the round with its queue.

### Update Whooper without stopping reviews

A stop of whooper-run, including Prompting Time's Stop and the stop when Prompting Time quits or
installs a new copy, ends the round and its reviews ([Stop it](#stop-it)). Prompting Time sends each of
these whooper-run the same TERM, so whooper-run cannot tell a restart from a Stop. To update without
losing the reviews running now:

1. Swap the program in whole, as [Set it up](#set-it-up) builds it: `cargo build --release && install
   target/release/whooper bin/.whooper.new && mv bin/.whooper.new bin/whooper`. Each round and review
   starts `bin/whooper` anew, so new reviews already run the new program; the running ones keep the
   program they started with.
2. Run `bin/whooper restart`, or Restart in Prompting Time. whooper-run replaces its own program with
   the new `bin/whooper run` and keeps its process ID, so Prompting Time sees no stop, and a pause stays.
   The round it runs is its child in a session of its own, so the round and its reviews go on, and the
   restarted whooper-run waits for that round as it waits for one it starts: Stop still stops them, and
   the round records each review's outcome. A sync whooper-run runs stops, and the restarted
   whooper-run runs it again. `restart` fails when no whooper-run runs, and when whooper-run does not
   take the request within 5 seconds. A whooper-run from before it synced in a process of its own
   takes the request only once its sync ends, so for one that has not marked `run.lock/takes-restart`,
   `restart` waits while a sync runs, up to 150 seconds; try again when even that runs out. A whooper-run that has not marked `run.lock/takes-restart`
   and does not take the request while no sync runs is from before `restart` existed: stop and start
   that one in Prompting Time once while no review runs (`bin/whooper status` lists what runs).
   Ask conversations live in whooper-run's host, so a restart stops each running turn, with a note,
   and closes each chat's session; a chat on a provider loses its environment
   ([Asks on a provider](#asks-on-a-provider)).

A change to `page/` alone needs neither step: `npm run build` in `page/` rebuilds `page/dist`, which Prompting Time serves and whooper-run never reads.

Only one round runs at a time: whooper-round holds the lock `<state>/round.lock`, and another
whooper-round prints "a round is already running" and exits 1. whooper-status makes no network
calls, and its header lists the fields it prints. [See reviews](#see-reviews) says how it lists the
reviews.

To run the steps by hand:

```sh
bin/whooper fetch   # GitHub reads -> <state>/poll/github.json and recheck-prs.json
bin/whooper poll    # slackdump reads the ask channel and searches DMs, an agent picks the asks -> <state>/poll/<UTC start time>.json
bin/whooper select  # prints the newest poll's items and the recheck list's that no record marks as handled, one per line
```

To review one work item, save it as a file and run:

```sh
bin/whooper review <work-item.json> [--as-of <ISO 8601 time>]   # prints the run directory
```

`--as-of` replays a past review: `github.json` then holds only what people could read on the PR
before that time.

A review that ends with findings that fit marks its PR record done. When gh says the PR's head moved
during the review, the record says stale and the PR goes on the recheck list, so the next round
reviews the new commits (see [What counts as work](#what-counts-as-work)).

Tests: `cargo test`, with `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`. Unit
tests sit beside the code they test; `tests/blackbox/` runs `bin/whooper` as a black box on a made-up
config and state folder, with fake `gh`, `slackdump`, `claude`, and `devin` on PATH, so no test reads
your config or reaches GitHub, Slack, or a model. Its files build into one test binary, so all of their
tests run side by side instead of one file after another; a new file there needs a `mod` line in its
`main.rs`. The page has its own: `npm test` in page/.

## Change settings

`bin/whooper settings get` prints the settings `schemas/settings.json` describes as JSON, with
Whooper's defaults for what the config leaves out, or for everything when there is no config file.
They are the ones a settings form may edit: `[user] github_login`, a GitHub login of letters,
digits, and `-`, at most 39 characters, the AI each job runs on, `[schedule]`, `[poll] timeout_minutes`, each AI's models, `[review]`
`timeout_minutes`, `stall_minutes`, `test_gaps_minutes`, `local_parallel`, `provider_parallel`, `sessions`, `sandbox_keep_minutes`, `skip`, and `skills`, `[ask] timeout_minutes`,
`stall_minutes`, `provider_snapshot_days`, and `provider_idle_minutes`, `[fixes] auto` and
`timeout_minutes`, and `[sync]`.
`bin/whooper settings set '{"schedule": {"interval_minutes": 30}}'` saves part of them. It checks
the values against the schema, and the config as it would be saved with the checks Whooper runs
when it starts, and only then rewrites the lines of those keys, keeping the file's comments. On a
failure it prints why and leaves the file as it was. The first save makes the file. It reads and rewrites the file under a lock on
its folder, so of two saves at once neither drops the other's change. Nothing needs a restart:
whooper-run reads `[schedule]` each time it sets the next round, so a round already set keeps its
time, and whooper-round, whooper-poll, whooper-review, and whooper-ask read the config as each
starts, so a run already going keeps the old settings, and a round already running keeps its number
of reviews at once. Prompting Time's settings form and the Settings tab of
[Whooper's page](#whoopers-page) both edit these settings with this command.

## See reviews

`bin/whooper status` lists, as `reviews`, the review runs in `<state>/runs` that started in
the last 30 days, newest first: each one's PR, the PR's title and author, its size (`additions`,
`deletions`, and `changed_files`, counted in the run's `diff.patch` as the review's header counts
them, null before the run fetched it), and times, how it went, its verdict and number of findings,
whether it is safe to approve, what whooper-submit posted, and whether it needs you.

`findings` counts only the findings the review itself drafted. A re-review also carries the drafts
of the PR's earlier review that you did not submit ([Drafts carried into the next
review](#drafts-carried-into-the-next-review)), and `carried_drafts` counts those that still apply:
each comment that `bin/whooper draft <run-id>` lists as carried in from an earlier review and
includes. A carried draft Whooper left out, because the review said it is fixed or doesn't hold, or
its line is gone, counts once you include it, and one you leave out or remove doesn't. So a
re-review that found nothing new but carried 8 drafts has `findings` 0 and `carried_drafts` 8, and
its row says `0 new findings · 8 drafts still apply` where another review's says `no findings`; the
review's page and its notification say the same.

Beside those fields, whooper-status prints the same status in Prompting Time's status format 2,
which `schemas/prompting-time-status.json` describes, a copy of Prompting Time's
`docs/plugin-status-v2.schema.json`: `agent`, Whooper's row in Prompting Time, such as `Running ·
next poll 3:45 PM`; `blockers`, each cause that stops every review; and `items`, the newest review of
each PR you did not remove, at most 50, with `truncated` saying whether any were left out. Each item
names its group among those `prompting-time-plugin.json` declares, the ones Prompting Time showed
Whooper's reviews in before: Ready to approve, Needs a look, and Review failed, which wait on you,
then Not reviewed, which holds the reviews the review agent declined (`findings.json` says `status`
`skipped`), whose line gives the agent's `skip_reason` on one line and which wait on no one, Reviewing,
which also holds the reviews whose rerun waits for its round, Waiting, which holds the reviews a cause
that stops every review stopped, Parked, which holds the reviews of the PRs you parked ([Park a
review](#park-a-review)), and Done, which also holds the reviews of PRs GitHub merged or closed, by
the last sync, whose line ends `merged` or `closed`. A Not reviewed review's row action is review-anyway
([Rerun a review](#rerun-a-review)) in place of retry, and whooper-status gives the review
`not_reviewed_reason`, the agent's reason, and `needs_you` false.
For example, a review that ended with an `approve_once_ci_passes` verdict and one nit is in group
`ready` with a green dot, the line `example-repo#12 · @alice · 1 finding`, the route
`/reviews/<run-id>`, where Whooper's page shows it, and the row actions retry (Rerun review), park,
and remove. A review whose submit pushed its fixes and then failed to post it (`unposted` true) still
waits on you, to post it with Post review… or record with I posted it that you posted it on GitHub,
so it is in `look`, whatever its verdict,
with the line `example-repo#12 · @alice · fixes pushed, review not posted`.
Prompting Time draws Whooper's row and its menu bar from `agent`, lists the blockers and the items of
the groups that wait on you in its Needs you inbox, and reaches every item through Whooper's page and
Command-K. The format 1 fields, which the schema allows beside format 2's, stay until Prompting Time
reads format 2 alone; whooper-status's header lists each field of both.

```sh
bin/whooper reviews --since 2031-07-30   # each PR's newest review since then, and each older one that waits on you
```

whooper-reviews lists what [Whooper's page](#whoopers-page) shows, with none left out: one review per
PR, its newest run, newest first, when that run started since `--since`, a time with its offset such as
`2031-07-30T00:00:00-07:00` or a date, which starts at midnight here, always without it, or when it
started earlier and still waits on you, so a short window never hides one. A PR's older runs are no
rows: they are earlier attempts, which whooper-status lists and the review's page opens from its
version menu. So a PR whose review failed at 3:02 PM, was interrupted at 3:20 PM, and succeeded at
3:31 PM lists once, as the 3:31 PM review, and no longer shows in Review failed. Each review has the
fields whooper-status gives it and `item`, its status format 2 item, or null once you removed it. For
example, with `--since` this morning, a review of #12 that ended yesterday with a finding and still
waits on you is listed after today's, in group `look`, while yesterday's parked review of #13 is not. It prints `since` as it read it, in local time. It reads
files only, as whooper-status does. Prompting Time runs it as the manifest's `reviews` action.

### Reviews that start soon

whooper-status and whooper-reviews both list, as `queued`, every review that starts soon, in the order
it starts, each PR once and none whose review runs now: first the PRs the running round has selected
and not started yet, in its queue's order (`round.json`'s `queued`, with their items from
`items/selected.jsonl`); then the recheck list's items a round would select now, as whooper-select
decides without a poll, such as the follow-ups and re-reviews a sync queued, failed reviews' retries,
and the reruns you asked for. A PR's
newest review does not matter: a follow-up of a posted review you removed is listed too. A poll's
GitHub requests and Slack asks show once a round selects them. whooper-status reads the list without
the sync lock or the list's lock, writes nothing, and leaves out the no-op-rebase check, which runs git,
so an item whose head only rebased the PR shows until the round drops it.

Each entry has `repo`, `pr`, `kind` (`follow-up`, `re-review`, `rerun`, `full review`, `requested
review`, `retry` for the newest review's own head and kind, or `first review`), `head_sha`, `title` and
`author` from the PR's newest review or the request that queued it, `url`, `reason`, `run_id`, the PR's
newest review or null, `when`, which round starts it (`this-round` for the running round's queue,
or `next-round`), `start`, `ahead`, `starts_at`,
`words`, and `can_start`, which say how it starts
as a review's `next_review` does ([Queued reviews a sync you run starts](#queued-reviews-a-sync-you-run-starts)).
`words` follow the PR in its row, such as `follow-up · 2 ahead` (behind 2 others), `follow-up · starts
next`, `re-review · starts at 10:00`, or `re-review · Whooper is paused`. For example, while a round reviews
3 PRs at once and has 5 follow-ups selected, the follow-ups are listed first, with `ahead` 0 to 4.

[Whooper's page](#whoopers-page) shows each in Reviewing, under the reviews that run, as its own row
that opens the PR on GitHub, with Start now while `can_start`; a PR that already has a row in Reviewing,
such as a queued rerun or a review that waits, keeps that row alone, ordered by its place in the queue.
Reviewing's header counts the rows apart, `Reviewing · 3 · 5 queued`. Once a queued review starts, it
leaves `queued` and its review's running row takes its place. A line, `Queued · they start in this order
as the running reviews finish`, sits between the reviews that run and those that wait.

### The queue's order

You can change the order the reviews that wait start in. `bin/whooper queue move owner/repo#12
--before owner/repo#9` puts PR 12's waiting review ahead of PR 9's; `--after owner/repo#9` puts it right
after PR 9's; `--top` and `--bottom` put it first or last; `--json` prints `{"pr", "queued", "pulled"}`,
the order it saved and whether the review joined the running round, and without it a line says `moved
owner/repo#12 ahead of owner/repo#9`. It fails, changing nothing, when either PR has no review waiting,
as for a review that runs now. Prompting Time runs it as the manifest's `queue-move` action.

A move saves the whole of `queued` as whooper-status lists it, with the move applied, in
`queue-order.json` in the state folder (`{"prs": ["owner/repo#12", ...]}`), under the state folder's
lock; so the file holds only PRs that wait, and a PR that finished or left the queue since the last
move drops out. A round takes a PR off as it starts its review, and Start now and Rerun take off the
PRs they start, so those start next, as they did before any move.

Rounds and whooper-status order the reviews that wait by the file: first the reviews you asked for that
it leaves out, such as a rerun pressed after your last move; then its PRs, in its order; then the rest,
in Whooper's usual order. The running round reads it again before it starts each review, so a move
counts from the next free slot; the reviews that run go on. For example, while PR 12's review runs and
PRs 13, 14, and 15 wait, `queue move owner/repo#15 --top` makes 15 start when 12 finishes, then 13,
then 14. The order only orders what would start: the holds and the `[schedule]`
hours stay as they were, and each review stays in its round, with one exception.

A review that waits for the next round, moved before or after a review in the running
round's queue, or to the top while that queue holds one, joins the running round at that place: the
move asks for it to start now, as Start now does, and waits up to 3 seconds for the round to take it
into its queue. For example, while PR 12's review runs and PR 13 waits in the round's queue, a sync
queues a follow-up of PR 14 for the next round; `queue move owner/repo#14 --top` makes 14 start when 12
finishes, then 13. Something can hold it back, and then the move fails, saving nothing, with `whooper
queue move: owner/repo#14 can't start this round:` and why: `Whooper is paused`; `outside review hours
(10:00–18:00)` or `outside review days (mon, tue, wed, thu, fri)`, while the round is a scheduled one
(a round whooper run started for reviews you asked for runs whatever the hours, as Start now does); or a PR below
it in its stack that waits for a later round, since a stack's PRs start bottom first. A review the
queue lists at all is not parked, removed, merged, or closed, as whooper-status leaves those out. While
no round runs, no review is in the running round's queue, so a move only orders. A move never takes a
review out of the running round: one moved past the round's last stays the round's last, since Whooper
has no way to hold a review the round already took for a later round.

On [Whooper's page](#whoopers-page), each waiting row in Reviewing outside a stack's group has a handle
beside its ⋯ menu. A drag by the handle shows a line where the row goes, among the rows of its round,
or, for a row of a later round, also among the running round's queue above it, and moves it there when
you let go; Esc ends the drag where it began. Alt+↑ and Alt+↓ on the row move it up or down one place,
keeping the focus on it, and Alt+↑ on a later round's first row moves it to the end of the running
round's queue; its ⋯ menu has Move to top, Move up, and Move down where they apply, Move to top and Move
up reaching into the running round's queue the same way. The list shows the move at once, then runs
`queue-move`; when it fails, the row goes back and the list's line says `Failed:` and why, or, when
something held a later round's review out of the running round, the row says why in place of its
detail line, such as `Can't start this round: outside review hours (10:00–18:00)`, until the next move.
A stack's group keeps its PRs together, bottom first: its rows don't move in the queue, and a row can
move before or after the group.

The same handle drags a row from one section of the page to another, which runs the command its ⋯
menu runs for that move; a drop with no command shows no line and does nothing:

| From \ To | Parked | Reviewing (the queue) | Ready to approve / Needs a look | Done |
| --- | --- | --- | --- | --- |
| Ready to approve / Needs a look | `park` | `rerun` | — | `done` |
| Reviewing, waiting to start | `park` | moves in the queue | `unqueue` | `unqueue` |
| Parked | — | `rerun` | `park --undo` | `done` |
| Done | `park` | `rerun` | — | — |
| Reviewing, running | `park` | — | — | — |
| Review failed, Waiting | `park` | `rerun` | — | — |
| Not reviewed | `park` | `rerun --full` | — | — |

While a row drags, the sections it can go to show, empty ones too, and the one under the pointer has a
line around it. Which of Ready to approve and Needs a look a review lands in comes from its review, not
from the drop, so the list's line says where it landed, such as `Moved #12 back to Needs a look`, with
Undo for a park or a mark as done; Esc ends the drag where it began. A review a request queued for a PR
with no review yet parks by the PR, `owner/repo#12`, and its row moves to Parked, where Undo or Unpark
sends `park owner/repo#12 --undo`; from there it drags only to Reviewing, which reruns it, since
unparked it goes back to the queue. `park` on another waiting row names the PR's newest review, which
then shows in Parked. The keyboard moves a row by the same commands in its ⋯ menu.

`bin/whooper unqueue owner/repo#12` takes PR 12's waiting review off the queue, a review you
requested or one a sync or a poll queued: the PR leaves the recheck list, with an ask to start it now,
and `queue-order.json`, and the running round drops it before it starts, which the command waits up to
3 seconds for, so whooper-status no longer lists it once the command ends. It holds nothing back: the
next poll, sync, or request may queue the PR again, such as the next round's poll while GitHub still
requests your review. To keep a review from starting at that head, remove it instead
([Remove a review](#remove-a-review)). A run ID of the PR works as well as `owner/repo#12`. Several
`--item owner/repo#12` take each off, with one JSON result for each. It fails, changing nothing, for a
PR with no review waiting, as one that runs. Prompting Time runs it as the manifest's `unqueue` action,
Take off the queue in a waiting row's ⋯ menu, or for the rows you selected.

```sh
bin/whooper show <run-id>   # one review in full, for its review screen
bin/whooper show <run-id> --asks   # only its asks, as the page reads them while an answer streams in
bin/whooper show <run-id> --file <path> [--side head|base] [--lines 40-59]   # lines of a changed file
```

whooper-show prints the run's `run.json`, the PR's title and author, its outcome, `findings.json`,
the drafts whooper-draft prints for it, `diff.patch`, `failure.txt`, each of whooper-ask's answers in
number order, and the review whooper-submit posted. `overview` is the overview the run wrote in
`overview.json` ([How a review run works](#how-a-review-run-works)), without the parts that break a
rule and with lines that reach past their hunk trimmed, checked again at each read, as for a review
stopped before whooper-review checked it. `overview_problems` lists each part Whooper left out,
trimmed, or split, or each file it found no layer for, with `action`, `item` (such as `place` or
`layer range`), `at` (where the run wrote it, such as `places[3]`), `title` (the part's, its layer's
for a layer range, its place's for a suggested comment, or the file's path), and `reason`, in words that follow "Whooper <action> 1
<item>: ", such as "its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the walkthrough
shows 82–88". `overview` is null while the review runs, when the file is missing, and when Whooper
drops all of it, because it cannot be read, is not JSON, or its top level does not fit
`schemas/overview.json`; `overview_dropped` then says why, and is null otherwise. `findings.dropped`
holds only the left-out candidates Whooper keeps, each with `in_diff`, and `dropped_problems` lists
each it skipped, in `overview_problems`' fields, with the action "couldn't read" and the item
"left-out comment". Without
`overview.json`, whooper-show checks the overview in `overview.invalid.json` again, so a review from
before Whooper kept the rest of an overview shows all but its bad part. It reads files only: the run directory, the review
locks, the files that name the PR's newest head, which whooper-status reads too, and the repo's
clone. It refuses a run ID that names no run directory. Reviews kept no `diff.patch` before
whooper-review saved one, and for such a run whooper-show has git rebuild the diff from the repo's
clone in the cache: `git diff` between the merge base and the head `run.json` records, with the arguments
whooper-review's diff uses and the head's `.gitattributes`. git fetches nothing and writes nothing
there, so the diff is null when the clone lacks either commit or one of their files. Prompting Time
runs it as the manifest's `show-review` action. The headers of both commands list each field.
`description` is the PR's description as the last read of its details found it, else as
`github.json` holds it, or null; `pr_details` is the run's `pr-details.json` without the body
([PR details](#pr-details)), or null before Whooper read them. `stack` is the run's `stack.json`
([A review's stack](#a-reviews-stack)), or null before Whooper read one.

With `--file`, whooper-show prints lines of one file the review's `diff.patch` changes, at the head
commit `run.json` records or, with `--side base`, at its merge base, for the page's Show more lines
around a change: the path, side, commit, the first and last line printed, the file's line count as
`total`, and the lines without their endings. It reads them from the git objects of the repo's clone
with `--no-lazy-fetch`, so they outlive the review's checkouts, and takes no lock, as git reads
objects safely while a review fetches. It refuses a path the diff doesn't change at that side (a
renamed file goes by its old path at the base), a binary file, a file over 4 MiB, and, saying "can't
load more lines", a review whose `run.json` names no such commit or whose commit or file the clone
no longer has.

A review's outcome is `running` while a live whooper-review holds the PR's lock for the run, the
rule whooper-ask follows; `waiting` for a review whooper-round did not start, because an earlier
review in its round stopped at a cause that stops every review; `not_reviewed` for a review whose
fetch or setup failed and GitHub then said the PR was merged or closed, which leaves
`not-reviewed.json` with that `state` in place of a failure, lists in Done with the line `Merged
before the review started · nothing to review` (or `Closed …`, also whooper-status's and whooper-show's
`nothing_to_review`), needs no one, and offers only Remove; `reviewed` once the review left
findings that fit `schemas/findings.json` and no `failure.txt`; and `failed` otherwise, as for a run
directory Whooper cannot read. Only
`run.json` names the repo. whooper-review writes it with the work item as it makes the run folder,
then the whole of it once it prepared the review, so a review that stops early still names its PR and
head. The work item's `asked_at` says when the review was asked for, in Unix seconds: for `whooper
request --queue` and a rerun, the command's time; for a Slack ask, its post's `ts`; for a GitHub review
request, the poll that first found it at its head; for a re-review or follow-up a sync queued, the sync
that noticed the new head. Asking again for a review that still waits on the recheck list keeps the
first time, and once its review starts, the list's item drops it, so a later ask is a new one.
`run.json` copies it and adds `wait_seconds`, from the ask to the review's start. A run folder an older Whooper left without the file, or one in its first moment, takes the repo of
the run of the same PR number nearest in time that names one, as one more run of that PR, and has a
null repo when none does; the PR number and start come from the run ID. Such a review has a null
`head_sha`, and still offers Rerun review, which reruns its PR from that other run. The title and author come from `github.json`,
the PR conversation the review read, since `run.json` has neither, and are null when the review's
GitHub fetch failed or the file cannot be read. A review needs you once it ends, reviewed or failed,
until whooper-submit posts it, you park its PR ([Park a review](#park-a-review)) or remove it
([Remove a review](#remove-a-review)), GitHub merges or closes the PR, or a newer review of the same PR starts, which supersedes it,
even one that waits; a review that waits needs no one. A
`submit.json` that still says `posting` does not count as posted, since its review may or may not be
on GitHub; whooper-submit then asks you to check the PR. The verdict, the findings, and the drafts
come only from findings that fit the schema, and none while the review runs, since a Devin review
writes `findings.json` itself and may still change it. Nothing records when a review ended, so its
end is when whooper-review saved `failure.txt`, or else when the run wrote `findings.json`, and a
posted review's time is when whooper-submit wrote GitHub's answer to `submit.json`.

Each review also has `head_sha`, the commit it reviewed, from `run.json`, and `pr_head_sha`, the
newest head of its PR that Whooper knows: of the heads its latest poll saw, the recheck list holds,
and the PR's records name, the one it learned last. The two differ once the PR has new commits since
the review, and `pr_head_sha` is null when nothing names the PR. whooper-show gives `head_sha` too.
`rebased` is the run's `rebased.json` when a rebase that changed none of the PR's own lines carried
the review forward to a newer head ([No-op rebases](#no-op-rebases)), else null: `head_sha`, that
head, `reviewed_head`, `merge_base` there, `at`, `by`, `select`, `sync`, or `review`, and `beside`, each hunk
whose surrounding lines the base changed, as `{path, line}` at the new head. While that head is
`pr_head_sha`, the item's line says `rebased, no code change`, or with `beside`, `rebased, the base
changed code beside 1 hunk`, in place of the new commits, and
whooper-show also gives `rebased.lines`:
where each finding and added comment sits at that head, by ID, as `{path, side, line}`, or null for one
on a line outside the diff, which needs a new look before it can post there.

whooper-show also reads the PR's history from the repo's clone in the cache, where git fetches
nothing and writes nothing. `commits_since_review` lists the commits between `head_sha` and the
newest head Whooper knows, newest first, each with its SHA, title, author, time, and the files it
changed; a merge, such as of the base branch into the PR, is one commit with the files it brought.
It is `[]` when the review read the newest head, and null when either head is unknown or the clone
lacks either commit, as when no review fetched the new head yet. `since_impact` says what those
commits change of the review ([What new commits change](#what-new-commits-change)), or is null.
`co_change` lists the files outside
the PR that changed together with one of its files in at least 60% of that file's commits, and in at
least 3, in the 90 days before the review started, from the history the merge base ends, merges left
out: each with the PR's file as `partner`, that share as `ratio`, and how many as `commits`, at most
5, highest ratio first. For example, a file that changed in 7 of `load.go`'s 9 commits lists as ratio
0.78 and commits 7. It is `[]` without the diff, the merge base, or the clone.

`connections` is the `connections.json` whooper-review saved ([How a review run works](#how-a-review-run-works)):
`nodes`, each with its `id`, `name`, `kind` (`func`, `method`, `type`, `var`, or `const`), `path` and
`line`, in the head, or for removed code at the merge base, `change` (`added`, `changed`, `removed`, or
`unchanged`, for a caller the diff leaves alone), and `lines_changed`; `edges` from the code that calls
or uses a node to it, by node ID, each with `kind` (`calls` or `uses`) and `found_by` (`gopls`,
`typescript`, or `name_search`); and `limits`. For example, a PR that changes `Total` in `prices/prices.go`, which
`Report` in `shop/report.go` calls, has the nodes `prices/prices.go:Total`, changed, and
`shop/report.go:Report`, unchanged, and an edge from Report to Total that calls, found by gopls. It is
null while the review runs and when the file is missing or cannot be read, as for a review from before
whooper-review saved it.

`test_gaps` is the `test_gaps.json` whooper-review saved while the review run ran
([How a review run works](#how-a-review-run-works)): which of the lines the diff adds to Go, JavaScript,
and TypeScript code no test ran. `measured` is false when Whooper could measure nothing, with `reason`
saying why in plain words, and `reason` is null otherwise; `tool` lists the commands it ran, go test and
each package's Vitest or Jest, joined by `; `, each that runs in a folder of its own in parentheses after
a `cd`; `lines` lists each changed line no test ran, as `path`, `line`, and `status` `not_run`, and, after the
review run, each changed Go line tests ran that Whooper changed with gremlins, with `status` `survived` when
every test of its package still passed and `caught` when one failed, and `change` saying what changed, such as
`` `>` to `>=` ``, at most 7 such lines a file, survived first; gremlins does not say which test caught a change; `summary` counts the changed lines that hold statements
(`changed_lines`) and how many of them a test ran (`run`) or not (`not_run`), all 0 when nothing was
measured, and, once the mutation step ran, how many lines it lists as `survived` and `caught`; and `limits` says what the measure can miss, such as that a test can run a line without checking
what it does. For example, a PR that adds `if n > 100 { n = 100 }` to `Clamp`, whose only test calls
`Clamp(50)`, lists the line `n = 100` as not run, and counts the `if` line as run. `examples` is the
`examples.json` whooper-review saved after the run: what the Go functions the run chose return for the
inputs it chose. `functions` lists each function as `name`, `path`, and `line`, in the head; each of `rows`
has the `function`, the `input`, `before` and `after`, what the run's test printed at the merge base and at
the head, or null, a `status` (`same`, `different`, `flaky` when the two runs at the merge base printed
different results, or `error` when a run printed none), a `label` (`ran_base_and_head`, `ran_head_only` for
a function the PR adds, or `not_compared`), and a `note` that says why, or null; `limits` says what the
table can miss. For the same PR, the input `Clamp(101)` reads before `101`, after `100`, `different`, and
`ran_base_and_head`. Only what the test printed fills a row, never what the run expected. Each is null
while the review runs and when its file is missing or cannot be read; `test_gaps` is also null for a PR
that changes no Go, JavaScript, or TypeScript code, and `examples` for a run that chose no examples.
`places_patch` is the `places.patch` whooper-review saved with the overview: the diff of the files
the overview's places name, with 6 unchanged lines around each change where `diff.patch` has 3, from
which the review screen shows each place's lines with the 3 around them. It is null while the review
runs and for a review from before whooper-review saved it, whose places the screen shows from `diff`.

`safe_to_approve` is true exactly when whooper-submit would approve a review without
`--approve-anyway` ([Submit a review](#submit-a-review)): its outcome is `reviewed`, its verdict is
`approve_once_ci_passes`, every finding is a nit, and it did not skip the PR. It is false for any
other review, as for one that runs, which whooper-submit refuses, waits, or failed, even with
findings that fit, such as a Devin review that passed its time limit after writing them.
whooper-show gives it too.

`verdict_reason` says why the verdict is what it is, as the review page's verdict banner says it: the
overview's `verdict_reason` when Whooper keeps the overview, else `findings.json`'s approval reason. It
is null for a review without findings, such as one that runs or stopped before writing them. Whooper's page shows it beside
each PR of a stack's panel.

A failed review's `cause` says what stopped it, as `id`, a short `summary`, and `scope`: `all` when
the cause stops every review until you fix it, and `pr` when it stops only this PR's:

| `id` | `summary` | `scope` | When |
| --- | --- | --- | --- |
| `docker_unavailable` | Docker isn't running | `all` | The repo's setup script could not reach Docker, such as `Cannot connect to the Docker daemon`. |
| `setup_failed` | The repo's setup script failed | `all` | The setup script failed any other way. |
| `gh_signed_out` | gh isn't signed in to GitHub | `all` | GitHub refused the fetch of the PR's commits for want of a login. |
| `base_branch_gone` | The PR's base branch is gone from GitHub | `pr` | The fetch found no branch by the base's name (`couldn't find remote ref`), as after the parent PR merged and GitHub deleted its branch, and a look at the PR on GitHub right after did not give a base the fetch could get. |
| `commit_gone` | A commit of the PR is gone from GitHub | `pr` | GitHub no longer has a commit the fetch asks for (`not our ref`), as after a force push. |
| `repo_not_configured` | Whooper isn't set up for this repo | `pr` | The cache has no clone of the repo. |
| `agent_no_findings` | The review agent left no usable findings | `pr` | The agent ended without `findings.json`, or with findings that do not fit the schema. |
| `time_limit` | The review ran past its time limit | `pr` | The run passed `[review] timeout_minutes`. |
| `stopped_by_user` | You stopped the review | `pr` | `bin/whooper stop`, or the page's Stop, stopped it. The next round retries it, as any failed review. |
| `unknown` | The review stopped unexpectedly | `pr` | Anything else, such as an interrupt or another failed command. |

whooper-review saves the cause in `failure.json` as it stops the review. A failed fetch keeps what git
printed as `fetch.log` in the run directory, and `failure.txt` names what is gone with git's last
lines. For a failed review whose `failure.json` names no log of its own, whooper-round saves all the
review printed on its error output as `whooper-review.log` and adds it to `failure.json` (`log` and
`detail`) and to `failure.txt`, so the review's page shows its last lines and where it all is. A review from before then
gets the cause its `failure.txt` names by the wording whooper-review gave each step, and `unknown`
when it names none or the review has no `failure.txt`, as after a `kill -9`.

After a review stops at a cause whose scope is `all`, whooper-round starts none of the round's other
reviews: each gets a run directory of its own, outcome `waiting`, with that cause as its `cause`, and
goes on the recheck list, so the next round reviews it again whatever brought it in. A later round
that waits again reuses the run of a PR whose newest review already waits at the same head, unless
you removed that review. While the newest review that ended or waits stopped, or waits, at such a
cause, whooper-status's `blocked` names it, with `since`, when the first of the reviews in a row at
that cause ended, and `waiting`, how many PRs' newest review waits, leaving out one you removed,
which the next round does not review. It is null once a review succeeds, or stops at a cause of its
PR's own, which shows that the cause no longer holds; a review that runs has shown neither yet.

## Submit a review

Each review run keeps the user's choices for its review in `drafts.json`: which findings' comments
go in, each one's text when the user edited it, whether the review approves or only comments, and
its message. Prompting Time, Whooper's agent, and a terminal all change them with
`bin/whooper draft`, which prints the drafts as JSON after each change:

```sh
bin/whooper draft <run-id>                                  # prints the drafts
bin/whooper draft <run-id> include 2                        # or leave-out 2
bin/whooper draft <run-id> leave-out-fix 2                  # or include-fix 2: whether submit --with-fixes pushes 2's fix
bin/whooper draft <run-id> text 2 '**question:** Why ...?'  # replaces finding 2's draft, label included
bin/whooper draft <run-id> add src/api.go RIGHT 42 'Why sleep here?'  # adds your comment on a diff line
bin/whooper draft <run-id> add src/api.go RIGHT 42 '...' --from-ask 3  # adds ask 3's answer there
bin/whooper draft <run-id> add src/api.go RIGHT 42 '...' --from-place p2  # adds place p2's suggested comment
bin/whooper draft <run-id> remove you-1                     # deletes an added comment, or discards a left-out candidate (d1)
bin/whooper draft <run-id> dismiss p2                       # hides place p2's suggested comment
bin/whooper draft <run-id> approve                          # or comment
bin/whooper draft <run-id> message 'Thanks, this reads well.'
```

`add <path> <LEFT|RIGHT> <line> <text>` adds a comment on a line of the PR's diff, as the page's
Comment on selected code does. drafts.json keeps it in `comments`, with the ID `you-1`, `you-2`, and
so on, included, and `"origin": "user"`, since the user wrote it. With `--from-ask <n>`, as the
page's Add as draft comment on an answer passes with the answer as the text, the comment is the
review agent's answer in `asks/<n>.json` and keeps `"origin": "ask"` and `"ask": <n>`; whooper-draft refuses a
number with no saved ask. With `--from-place <id>`, as the page's Add as draft on a place to look's
suggested comment passes with the suggestion as the text, the comment is the review agent's and keeps
`"origin": "place"` and `"place": <id>`; whooper-draft refuses an ID that names no place of the
overview with a suggested comment. Both post with the "AI comment (vetted)" line first, as a
finding does. A comment saved before comments had an origin counts as the user's.
`include`, `leave-out`, and `text` take an added comment's ID as they take a finding's.
whooper-draft refuses a line outside the diff, where GitHub takes no comment.

`remove <id>` deletes an added comment, of either origin, from drafts.json, as the page's Discard
does. It refuses one of Whooper's findings, which stay in the review's record and are left out
instead, and, like every change, a review that was submitted or is posting.

A review also returns the candidate comments it considered and left out, in findings.json's
`dropped`: each with an ID (`d1`, `d2`, ...), path, side, line (none when the point is on no diff
line), title, body (the comment as it would post, opened with its Conventional Comments label), and
reason (why the review left it out). Whooper checks each candidate on its own against
`schemas/findings.json` and skips one that breaks it, or whose ID a finding or an earlier candidate
has, so a bad candidate never fails the run; whooper-review prints each it skipped, and whooper-show
lists them as `dropped_problems`. A candidate starts left out, and the drafts don't name it until the
user includes or leaves it out. `include`, `leave-out`, and `text` take its ID as they take a
finding's. Included, it posts like a finding, with the "AI comment (vetted)" line first, and a body
with no label posts as a suggestion. `remove <id>` discards it: drafts.json lists it in `discarded`,
the page no longer shows it, and no change brings it back. A review from before Whooper read the list
has none, and Whooper does not read candidates from log.md.

`dismiss <id>` adds place `<id>` to drafts.json's `dismissed`, as the page's Dismiss on a suggested
comment does, so the review's page no longer offers that place's suggestion. It refuses an ID that
names no place with a suggested comment.

A run is safe to approve when it reviewed the PR, its verdict is `approve_once_ci_passes`, every
finding it has is a nit, every left-out candidate the drafts include posts as a nit, and its review
did not fail. A candidate that stays left out never posts and counts for nothing. A run that skipped the PR, as reviews of large
PRs from untagged asks did before every ask got a full review, read too little to vouch for it, so it
is not safe whatever its verdict says. Nor is a review that failed, which has a `failure.txt`, whatever findings it left,
such as a Devin review that passed its time limit after writing them. Until the user changes
anything, every finding on a line of the diff starts included, in an approval for a safe run and in a
comment for any other, so a run that is not safe never approves by default. A finding outside the diff
starts left out in either, since GitHub would refuse the whole review for it. A run's drafts the user
already changed keep what the user chose. whooper-show adds
`in_diff` to each finding, from `diff.patch`, so the page can say why. A review that did not finish, whose `findings.json` is
missing or does not fit `schemas/findings.json`, such as an empty file or findings without a
verdict, has no drafts; whooper-draft names the first part that does not fit.

`bin/whooper submit <run-id>` posts the review with the user's own gh login, as one GitHub review
at the head the run reviewed, or the head a no-op rebase carried it to ([No-op rebases](#no-op-rebases)),
with each comment on the same line of the same hunk there; a comment whose line has no place there
refuses as one outside the diff does (exit 14), and exit 10 means new commits since that head. Each finding's comment is `AI comment (vetted)`, a blank line, and
the text, which keeps the Conventional Comments label it opens with, such as `**nit:**`; a text
without one gets its finding kind's. The marker stays on a finding the user edited, since Whooper
drafted it. Added comments, from `add` above, come after the findings', with no label added. One
from an answer (`"origin": "ask"`) starts with the same marker, edited or not, since an AI wrote
it; one the user wrote posts exactly as written, with no marker. An approval without a message says
`Pre-approving to unblock` when it includes comments and nothing when it includes none; a message
the user set, such as one the page's Comment added a quote to, posts as written, with no marker
added. The message is one text the user can edit, so whooper-submit cannot tell who wrote which
part: when the page adds an answer to it, it writes the line `AI comment (vetted)` before the
answer's quoted block itself, and that line posts with the message unless the user deletes it. A
review that includes no comment posts its message alone: an approval with the message `lgtm` posts
an approval that says `lgtm`, and a comment review posts only what the user wrote.

Prompting Time's Submit button and Whooper's agent both run whooper-submit after Prompting Time's
confirmation, which shows the exact request that `whooper-submit <run-id> --print` writes to
`submit-request.json` without posting. `--print` also prints the request's fingerprint, the
SHA-256 of that file, as its last line, `fingerprint: <hex>`, and the submit after the
confirmation passes it back as `--expect <hex>`, so drafts changed after the confirmation post
nothing the user did not see.

whooper-submit first runs the checks that need nothing from GitHub, then re-reads the PR's head,
and reads the handles of exit 12 beside it, since each gh read takes most of a second.
Each refusal posts nothing and exits with its own code, so Prompting Time can tell them apart:

| Exit | Why | What then |
| --- | --- | --- |
| 10 | The PR has new commits since the review. | The reviewed head's record says stale and the PR goes on the recheck list, as whooper-review does when the head moves during a review, so the next round reviews the new commits whatever brought the PR in; `bin/whooper check` runs that round at once. |
| 11 | The review approves, and the run is not safe to approve. | It lists why: a review that failed and the reason in its `failure.txt`, a review the run skipped and why, the verdict and its reason, the findings that are not nits, and the included left-out candidates that are not nits. `--approve-anyway` approves after the user has looked. The message tells a Prompting Time user to close the confirmation and press Approve anyway or Post as comment on the review's page. |
| 12 | An included comment or the message @-mentions a GitHub user or team, so posting would notify them. | It lists each handle and where it is, and says a handle in backticks notifies no one. A handle in inline code or a code block is no mention. For each other handle, gh reads `users/<login>` or `orgs/<org>/teams/<slug>` once per submit. A handle GitHub answers 404 for is no mention, such as the npm package `@example-org/components` in plain text when example-org has no team named components. When gh can't tell, or the token lacks read:org for a team, the handle counts and the message says why. `--allow-mentions` posts without reading GitHub. |
| 13 | The request is not the one whose fingerprint `--expect` gives, because the drafts changed since `--print` showed it. | `--print` shows the new request for another confirmation. |
| 14 | An included comment is on a line outside the PR's diff, as the run's diff.patch shows, where GitHub takes no comment, so it would refuse the whole review. | It lists each such comment, and reads nothing from GitHub first. Leaving them out with `bin/whooper draft` lets the review post, and the review's message can make their point. |

Any other failure exits 1, or with gh's own code, none of which is 10 to 14. A comment
someone wrote on the same line since the review, and a link outside the configured orgs, do not
stop it. It refuses a review that is still running, since a Devin review may still change its
`findings.json`, a review that did not finish, a run whose `run.json` it cannot read, a review that
includes no comment, has no message, and does not approve, and a run it already submitted, so a
review never posts twice. It refuses an approval of a PR whose author, in the run's `github.json`, is
`[user] github_login`, before it pushes or posts anything, since GitHub refuses an approval of your own
pull request; the review posts as a comment instead (`bin/whooper draft <run-id> comment`). With
`--with-fixes` it also checks the author GitHub gives in its read of where to push, so a review whose
`github.json` has no author, because its read of the PR failed, still pushes nothing.
whooper-show's `own_pr` says whether you wrote the PR, and the page offers only Comment there.

### Edit the posted message

`bin/whooper review-message edit <run-id> <text>` (or `--file <path>`) replaces the message of the
review whooper-submit posted, Comment or Approve, on GitHub, with the user's gh login. The text
posts as written: no `AI comment (vetted)` line is added, and one the text keeps stays. It records
each edit in submit.json's `message_edits` (`at`, the `old` message GitHub had, and the `new` one);
what submit posted stays in `request`, and a follow-up checks the newest message.
`bin/whooper review-message show <run-id>` reads the message from GitHub now and prints it with the
one Whooper last set, `changed_on_github` when someone edited it on GitHub since, and `was`, its
SHA-256. The page's Edit message reads it first and edits GitHub's copy, and passes `--was`, so a
message that changed on GitHub meanwhile refuses with exit 13 and is not overwritten. An edit
confirms like submit: `--print` writes `message-edit-request.json` (the review, the new message,
and the one it replaces) and prints its fingerprint, and `--expect` posts only that request. Both
refuse a run with no posted review, a submit still posting, one that posted only thread replies,
and a review GitHub no longer has or dismissed; a merged or closed PR's review can still be edited.
GitHub can't add a message to a review submitted without one (it answers HTTP 422 "Could not edit
a review with a missing body"), so edit refuses such a review, and an empty message, which would
leave the review that way. `bin/whooper review-message comment <run-id> <text>` (or `--file`) posts
the text as written as a comment in the PR's conversation instead, confirms with `--print`
(`pr-comment-request.json`) and `--expect` the same way, and records it in submit.json's
`added_comments` (`at`, `body`, and the comment's `url`). The page offers Add a comment in place of
Edit message for a review without a message, and shows each comment posted with a link to it.

### Change the decision

GitHub can't change a submitted review's state, so Whooper changes the decision with a new review,
with the user's gh login, after the same `--print` and `--expect` confirmation, and records each
change in submit.json's `decision_changes` (`at`, `from`, `to`, `method`, the `review_id` and `url`
of the review it posted or dismissed, its `commit_id`, the `message`, and for `request_changes`,
`dismiss_refused`). The review's decision is the newest change's `to`, else the event submit posted.

- `bin/whooper review-decision approve <run-id> [--message <text> | --file <path>] [--head <sha>]`,
  for a review whose decision is not an approval, posts a new review that approves the PR at its
  head on GitHub now. `--print` writes `approve-request.json`, with a `note` when that head is not the
  commit the posted review was on; `--head`, the head the user saw, refuses with exit 13 when the
  PR's head is another now. It refuses a PR you wrote (whooper-show's `own_pr`) before it reads
  GitHub, since GitHub refuses an approval of your own pull request, and the page offers no Approve there.
- `bin/whooper review-decision withdraw <run-id> --message <text>` (or `--file`), for a review that
  approves, first dismisses the approval (`method` `dismiss`, `to` `DISMISSED`). GitHub lets only
  admins and the people a protected branch's rules name dismiss a review, and refuses anyone else with
  HTTP 403 or 422; then withdraw posts a review that requests changes at the PR's head with the same
  message (`method` `request_changes`, `to` `REQUEST_CHANGES`), which replaces the approval, and says
  so. GitHub requires the message both ways. It refuses an approval GitHub no longer shows as
  approved, and any other failure of the dismissal requests no changes. `--print` writes
  `withdraw-request.json`, which holds both steps.
- `bin/whooper review-decision show <run-id>` prints the decision, `offers` (`approve` or
  `withdraw`), `reviewed_commit`, the PR's head now (`pr_head`), `head_moved`, and the `changes`,
  and posts nothing.

The page's Your review on GitHub shows the decision as it stands (Commented, Approved, Changes
requested, or Approval withdrawn), lists each change with a link to its review, and offers Approve or
Withdraw approval. Approve reads the PR's head first and warns when it is not the commit the review
was on; Withdraw approval asks for the message. A row says `approved`, `commented`, `requested
changes`, or `withdrew approval`. Follow-ups follow the newest decision: a withdrawn approval gets
follow-ups again, and an approval made here ends them. Of several runs of a PR with a posted review,
the one decided last counts.

## See a stuck review or answer

While a review runs, its watchdog keeps `progress.json` in the run directory: the step (`fetch`,
`prepare`, `setup`, `test-gaps`, `agent`, `connections`, `examples`, `mutation`, `teardown`,
`cleanup`), when it started, the command it waits on, and its last activity. Activity is a change in
the run directory, CPU time used by what the review started (over 1% of the time), for a setup on a
provider a line it printed, or for an ask any line of its transcript but a connection retry.
whooper-status gives a running review's `progress`, and its row says the step, such as `Agent since
3:42 PM`; the page counts it on, `Agent · 12 min · last activity 20 s ago`. A setup on a provider
says its newest line of output about every second while it prints, its setup secrets replaced as in
setup.log, and `progress.json` keeps it as `last_output`, which the page adds: `Setup · 3 min · last
activity 20 s ago · Go: downloaded head's modules.`

A step with no activity for `[review] stall_minutes` (10) is stalled: its row says `No progress
since 3:42 PM · waiting on git fetch --quiet origin`, or for a setup on a provider that printed a
line, `No progress since 3:42 PM · setup: Frontend: bun install`. A step on a provider that waits
on the provider's own process, which every step there would name, says its step and the provider
instead, `No progress since 3:42 PM · test-gaps on coreweave`, and `progress.json` gives the
provider's name as `provider`. Each comes with the dot of something to look at, Stop,
and Rerun review, and [schedule] notify runs once. The watchdog checks GitHub and the agent's
service with a HEAD request each, every 2 minutes once activity stops. When the agent runs, the Mac
is online, and the connection dropped meanwhile or the agent runs no command of its own, it stops
the agent and starts it again from its prompt, at most twice per review, within `[review]
timeout_minutes`. While the Mac is offline the row says `Offline · will retry when back` and no
restart is used. A `devin -p` that gives up on the connection (`send a message to continue
retrying`) starts again the same way once online.

A review whose agent waits on your approval, at `review_level = "ask"` or a Devin review at
`"auto"`, is not stalled: whooper-status adds each waiting request to its `progress` as `approvals`
(each with its `id`, `review`, `title`, `detail`, `options`, and `asked_at`), its row says `Waiting
on your approval since 3:42 PM · Run make test` with the dot of something to look at, and the
review's header shows each request with **Approve**, the option of kind `allow_once`, **Reject**,
the option of kind `reject_once`, and **Guide**, a text box whose **Send guidance** answers with the
`reject_once` option and your text. The page never offers an option that allows the call for the
session or always, so each answer covers one call; a request with no `allow_once` option offers
Reject and Guide, one with neither says so, and cancelling Prompting Time's confirmation leaves the
request waiting without an error.
`bin/whooper approval <run-id> <id> <option-id> [--guide <text>]`, the buttons' action, answers it,
and the agent goes on; with `--guide`, which takes only the `reject_once` option and some text, the
agent's next message is `The user rejected the call you just tried (<title>). Their guidance about
the call you just tried: <text>`, sent as a steer that ends the agent's turn and starts the next,
or as a turn of its own when the turn already ended. Prompting Time confirms it as it confirms a
submit: `--print` writes what the confirmation shows (the review, the run ID, what the agent asks
to run and its detail, the answer with its option ID and kind, and the `guidance`) and prints its
fingerprint, answering nothing, and the answer after the confirmation passes `--expect
<fingerprint>`, which answers nothing and exits 13 when the request rebuilt now differs, as when the
agent's request was answered or cancelled meanwhile, or the guidance is not the text you confirmed.
An approval is the call these levels ask you about, so a page alone never grants one.

The approvals wait in Whooper's state, `approvals/<run-id>/` under the state folder, never in the
run directory, which the review's agent writes in, with folders only you may open and files only
you may read: `<id>.json`, the request the review's session wrote, `<id>.request.json`, what
`--print` showed, and `<id>.answer`, the confirmed answer. Each id is 128 random bits, so an agent
can't guess the next one. The session keeps each request in memory and sends an answer only when
it names one of that request's options and the fingerprint of that request with it, and with its
guidance: an answer the agent planted, one confirmed for a request rewritten after the session wrote
it, or one whose guidance differs from what you confirmed, answers nothing, and the session writes its own request back and waits. It deletes any answer before it
writes a request. Once a stop or the watchdog interrupts the agent, the session reads no answer,
and what still waits is denied; the time limit denies it the same way. The files go once answered,
and the review's folder once its agents end. A multi-session
review's own watchdog sees only its files, so it may still notify that the review stalled while a
session waits on you. A Devin review on this Mac runs on Devin's ACP server at every level, which
exports no `transcript.json`: the review logs its cost in ACUs from the server's messages in
`transcript.jsonl` instead (each turn's `_cognition.ai/agent_stopped`), and a turn the server ends
having given up reaching the model ends as dropped, as `devin -p`'s does, so Whooper restarts it once
online. A stop, or
`[review] timeout_minutes`, reached while eevee opens the session takes effect once eevee's setup
returns, which waits up to 180 seconds for each of Devin's or Codex's answers.

An ask works the same way with `[ask] stall_minutes` (5), in `asks/<n>.progress.json`, which
whooper show gives as the ask's `progress`; it resumes its session, told its last turn was cut, and
its steps add `Connection dropped · resumed at 3:42 PM`. Devin's ACP server ends a turn with a
retryable connection error after about 10 minutes offline, after which the ask resumes once online.
`bin/whooper ask <run-id> --resume <n>`, the Ask panel's Retry on a stalled answer, resumes it at
once without using one of the two.

`bin/whooper stop <run-id>` stops a running review: it leaves `stopped-by-user` in the run
directory, which makes the review fail as `stopped_by_user`, and waits up to a minute for it to end.
A stopped review is a failure like any other: it goes on the recheck list, the next round retries it,
and it counts toward the 3 failures a head gets, so the third stop at one head is the last; to keep it
from running, park it ([Park a review](#park-a-review)). `owner/repo#12` stops the PR's newest run. `bin/whooper rerun` of a stalled review stops it the same way
first; of a running review that is not stalled, it still refuses. `bin/whooper stop` of a review
that wrote its findings and only cleans up stops the teardown script, as one that hangs, and waits
for the cleanup; the review stays as it ended. `rerun` of such a review queues the new review,
which waits for that cleanup.

### A review's steps and their logs

While a review runs, its page lists its steps as a CI job's log does: each step a row, such as
`Test gaps · 1 min · 12 of 40 changed lines untested`, with a dot for done, running, failed, or
skipped, its time (counting on while it runs), and what it found where Whooper already knows it
(the changed lines no test ran, the findings, the examples, the mutation step's survived and caught
lines). A row opens its log, its lines with their times in a box that keeps to the newest line
unless you scrolled up; the running step and a failed one open by themselves, and a step you opened
or closed stays so while the page stays open. Setup's log is the last 40 lines of `setup.log`. A
failed review's card shows the same list, the step it ended in failed, with why.

After a review finishes, the header's Steps, beside Walkthrough and Diff, shows how it ran: the same
list, every step closed but a failed one, for the review you opened, an earlier version from the
version menu included. A review from before Whooper kept its steps says "This review ran before
Whooper kept its steps." The page reads the steps only as Steps opens, and again as
`activity.jsonl` or `setup.log` change only while it shows, as for a review whose fix agent or
teardown still runs. A step a review that ended well started and whose end it never wrote, as a
cleanup cut short as the process exited, shows done, ended by the last thing the review wrote; in a
review that failed, or whose process went before it ended, such a step failed.

Whooper writes them as the review goes to `activity.jsonl` in the run directory, one JSON object a
line, and only Whooper writes it; it stays after the review. A step's event is `{"at": <Unix
seconds>, "step": "<step>", "event": "start" | "end" | "fail" | "skip", "summary": "<short
result>"}`, with the steps named as in `progress.json`, and a log line is `{"at": ..., "step":
"<step>", "line": "<text>"}`. The agent step has a line per tool call of the agent, in the words an
ask's steps use ("Reading diff.patch", "Searching for readConfig in head"), read from its transcript
as it grows: Claude's, Devin's, and Codex's at every level, `codex exec`'s events and its app
server's alike; on a provider too in the review's sandbox, where every agent runs as an eevee
session whose redactor sends each line back as the agent prints it. An agent on a provider in an
environment of its own runs once and sends its transcript back only once it ends, so those reviews
show no tool calls. With several sessions, each line starts with its session, `Session 2: `, and so does each
line of the examples step, which each session runs, one with the session's summary
(`Session 2: 4 examples`); each line of the check step, which checks every disputed finding, starts
with the finding's id (`Check s1-f2: it holds`). Other
steps have the lines Whooper prints about them, such as a provider's dependency store, a step that
failed, or the agent started again. Past 5,000 lines one more says `…more lines not shown` and the
rest are left out; the step events are always written. The text comes from the agent's stream, so
the page shows it as text, never as HTML.

`whooper show <run-id>` gives the steps as `activity`, each with `step`, `label`, `status`
(`running`, `done`, `failed`, or `skipped`), `started_at` and `ended_at` in Unix seconds, `summary`,
and `lines`, its newest 300 (`at` and `line`), and `setup_tail`, while the review runs or once it
failed; a review that ended with findings or with nothing to review leaves both out, for
`whooper show <run-id> --activity`, which gives only those for any review. The page reads only them
when the open review's `activity.jsonl` or `setup.log` changes, as it reads only the asks for an
answer so far.

## Park a review

`bin/whooper park <run-id>`, or `bin/whooper park owner/repo#12`, parks the PR of the review: the review moves to Parked, no longer needs
you, and Whooper starts no review of the PR at any head, whatever asks for one, such as new commits,
a new GitHub request, or a new Slack ask, until `--undo` or `bin/whooper rerun`. It prints what it
did. It saves `{"state": "parked", "at": <Unix seconds>}` as `intent.json` in the PR's folder under
`<state>/prs/`, so whooper-status gives each of the PR's reviews `hold` `"parked"` and `needs_you`
false, and whooper-show gives `hold` `"parked"`. `bin/whooper park <run-id> --undo` deletes the file.
A review of the PR that is still running stops as `kill` stops it ([Stop it](#stop-it)):
whooper-review saves `the review was interrupted`, and whooper-round sends no notice for it and does
not retry it. A recheck-list item for the PR stays on the list meanwhile. For example, after you park
#12 reviewed at head `abc1234`, the author pushes `def5678`, and every round drops #12 until you
unpark it, after which the review is back in Needs a look and the next round reviews `def5678`.
A PR has one intent, so parking a PR marked done or removed replaces that, and `done` or `remove`
replaces a park. Nothing else changes: nothing posts to GitHub, and the drafts and records stay, so a parked review
that finished can still be submitted. A rerun unparks the PR. It refuses a run ID that names no run
directory, and a run without `run.json` when no other run of its PR number has one, since only that
file names the PR's repo. Prompting Time runs it as the
manifest's `park` action, adding the run ID, and `--undo` after it to undo; a review's row menu
there adds `--item` before the run ID, which works too. `--item` given more than once parks each
review's PR, as [Act on several reviews](#act-on-several-reviews) says.

Whooper before park had skip, which left the empty file `skipped-by-user` in a run directory, and a
sync left one with `merged` or `closed` in it. The first command of a Whooper with park turns each
PR whose newest run has an empty one into a parked PR, deletes every such file, and leaves
`<state>/migrations/intent-v1` so it does this once.

## Mark a review done

`bin/whooper done <run-id>`, or `bin/whooper done owner/repo#12` for the PR's newest run, marks the
PR done at the head its review reviewed, without posting anything: the review moves to Done and no
longer needs you, and Whooper starts no review of the PR at that head. It saves
`{"state": "done", "head": <commit>, "at": <Unix seconds>}` as the PR's `intent.json`, so
whooper-status and whooper-show give that head's reviews `hold` `"done"`. New commits bring a
re-review as for any finished review, and a review of a new head is not held. For example, after you
mark #12 done at `abc1234`, a poll that still lists #12 at `abc1234` starts nothing, and whooper-select
says `marked done by you at this head`; once the author pushes `def5678`, a sync queues its re-review.
`--undo` deletes the file, and the review goes back to the section it had. A rerun, or a new
`bin/whooper request`, clears it. It refuses a review that is still running. Prompting Time runs it as
the manifest's `done` action, Mark done in a row's ⋯ menu.

## Remove a review

`bin/whooper remove <run-id>` takes a review out of your lists at its head, and prints what it did:
it saves `{"state": "removed", "head": <commit>, "at": <Unix seconds>}` as the PR's `intent.json`, so
whooper-status still lists the review, with `hold` `"removed"`, `removed_by_user` true, and
`needs_you` false, and whooper-show gives `removed_by_user` true. The run's files and the records
stay, but for the setup snapshot an ask about a review on a provider keeps for the run's later asks:
Remove starts `whooper clean --run <run-id> --snapshot`, which deletes it on the provider, leaving an
ask that runs from it to end on its own; an ask after an undo sets the review's environment up
again. `bin/whooper remove <run-id> --undo` deletes the file.

A review that stopped before it wrote `run.json`, which names its head, is removed at the PR's
newest head Whooper knows, its `pr_head_sha`, and whooper-status reads that review's hold at the same
head; when Whooper knows none, at the head `""`, which holds only such reviews. `bin/whooper done`
marks such a review the same way. whooper-show reads such a review's hold as whooper-status does,
from the repo of the PR's run nearest in time that names one.

`bin/whooper remove owner/repo#12` takes the PR off at the head of its review that waits to start, as
whooper-status lists it under `queued`, such as a review you requested that has no run yet, or else at
its newest run's head.

Whooper does not review a removed PR again at that head. whooper-select drops each of its items at
the head, saying `taken off the list by you at this head`, and takes the PR off the recheck list, so
a review that waits or failed is not reviewed again, and the running round drops one its queue holds
before it starts. New commits bring the PR back, as do a new `bin/whooper request` and
`bin/whooper rerun`, which clear the removal. For example, after you remove a failed review of #12 at
head `abc1234` that a GitHub review request brought in, every poll still lists #12 at `abc1234` while
the request stands, and whooper-select drops it; once the author pushes `def5678`, the poll lists #12
at the new head and the round reviews it. A GitHub request or a Slack ask at the same head does not
count. A whooper-sync no longer reads a PR whose newest review you removed without posting it, so
its new commits come back through a poll or a request. `--undo` puts a review that waits back on the
recheck list when whooper-select took it off, so the next round reviews it again.

Removing a review you posted as a comment means done for now, not never again: when the author
then pushes a code change, whooper-sync still queues a follow-up, which shows in your lists as a
review of its own ([Follow-up reviews](#follow-up-reviews)).

Local work has no PR, so removing a local review leaves the empty file `removed-by-user` in its run
directory instead, which `--undo` deletes.

It refuses a run ID that names no run directory and a review that is still running. Prompting Time
runs it as the manifest's `remove` action, adding the run ID, and `--undo` after it to undo; a
review's row menu there adds `--item` before the run ID, which works too. `--item` given more than
once removes each review ([Act on several reviews](#act-on-several-reviews)).

Whooper before done and remove kept removals as the empty file `removed-by-user` in a run directory,
and `queue remove` wrote the record status `unqueued` at a PR's head. The first command of a Whooper
with done turns each PR whose newest run has the file into a PR removed at that run's head, and each
PR with `unqueued` records into a PR removed at the newest one's head, unless the PR has an intent
already, such as parked, or that head is the one its newest run reviewed, whose review the old
unqueue never hid, as after a rerun at the same head; it deletes every such file and record, and leaves
`<state>/migrations/intent-v2` so it does this once.

## Ask about a review

`bin/whooper ask <run-id> '<question>' [--finding <finding-id>] [--quote <text> [--from <where>]]
[--wait] [--json]` starts an Ask conversation about a review run ([Ask conversations](#ask-conversations)),
such as "Why is it bad to have invisible characters?", or "Why did this review fail?" about one
that did not finish; `--wait` prints the answer. The page's Ask panel runs it with the text you
selected and where it sits, such as a draft comment's file and line. A new run of the ask's AI
answers ([Choosing the AI](#choosing-the-ai)), with the review's skills, since Whooper ends each
review's session. The skills are the ones `run.json` records as `review_skills`, or `[review] skills`
for a review from before Whooper recorded them. In a config from before `ai` without `[jobs] ask`, the AI that did the review
answers, and a review whooper-review stopped before it wrote `run.json`, such as when the fetch
failed or the skills could not be hashed, recorded no AI, so the reviews' AI answers about it; an
empty or unreadable `run.json` counts as none. The ask's AI answers follow-ups and retries too, even
in a conversation another AI started, where it starts a session of its own whose prompt carries the
conversation; each ask's record names the AI that answered it, which the Ask panel shows as
"AI: Devin". Its
prompt, `prompts/ask.md` filled in, names the question, the finding, and the path of each file of
the review's record the run directory has: first `failure.txt`, the reason whooper-review gave when
it stopped the review, then `log.md`, `findings.json`, `overview.json`, `overview.invalid.json`,
`diff.patch`, `connections.json`, `test_gaps.json`, `examples.json`, the transcript, `github.json`,
`pr-details.json`, `stack.json`, `run.json`, `prompt.md`,
`drafts.json`, `submit.json`, and earlier asks. For a review that did not finish,
whose `findings.json` is missing or holds no findings Whooper can read, such as an empty file, it
also names the review agent's `stderr.log` and `stdout.log`, which may say why, and
`findings.invalid.json`, the findings that did not fit the schema.

An ask about a review that ran on a provider runs on that provider, its conversation one session in
an environment there, as [Asks on a provider](#asks-on-a-provider) says; the rest of this section is of an ask
on this Mac, where a new question about a review starts an Ask conversation that runs as this section
says ([Ask conversations](#ask-conversations)). The run works as in a normal Claude Code, Devin, or Codex session at the PR's head, but in Claude's
auto mode, Devin's smart mode, or Codex's workspace-write sandbox, and with GitHub only read, through
Whooper ([Approvals](#approvals)): it may build, run the tests, write a test, break a line to see whether a
test fails, and run scripts, and its answer says each command it ran and the result. Before it starts, whooper ask gives the conversation a workspace:
the PR's head and merge base as git worktrees of the repo's clone in
`~/.cache/whooper/checkouts/<owner>-<repo>/ask-<n>/head` and `base`, beside the reviews' checkout
folders ([Disk use](#disk-use)). The run starts in `head`, and the prompt names both under "Your
workspace". A repo has 2 such folders. Each belongs to one conversation, so a follow-up finds the
folder as the last ask left it, with the agent's edits, builds, and services; a new conversation
takes a folder no conversation holds, or else the one whose conversation was used least recently,
and checks its commits out over what is there, discarding changes and removing untracked and
ignored files, which takes under a second, or about 5 s for example-org/widgets when the folder is new.
While two asks run, a third waits for one to end. When a test needs the services the repo's setup
script starts, such as databases, the run starts them with `ask-setup`, which runs the setup script
for the workspace with the variables a review's gets, `WHOOPER_RUN_ID` being `ask-<run-id>-<n>`
for conversation n, passes on what it prints, and says how to load the `KEY=value` lines it leaves
in `setup.env` in the folder; `ask-setup teardown` stops them. Whooper runs the teardown script when
you stop an ask, when the folder goes to another conversation, and when the conversation's last ask
ended 30 minutes ago, which whooper-run checks each minute and each new ask checks as it starts.
Programs the run starts keep temporary files in `asks/<n>.tmp/`, deleted when the ask ends, and
build Go in the reviews' Go build cache. When run.json names no head or merge base, or git cannot
check them out, the prompt says why and the run reads code with `whooper ask-read pr`.

When the record does not settle a question, the run reads further: any PR, in the stack or not,
reviewed or not, with `gh pr view`, `gh pr diff`, `gh pr list`, `gh pr checks`, `gh issue view`, and
`gh search prs`, which Whooper runs for it ([GitHub access of agents](#github-access-of-agents)); a
REST endpoint of a repo Whooper reviews with `whooper ask-read github <endpoint>`, which always sends
a GET; the code at any PR's
head with `whooper ask-read pr <owner/repo> <n>`, which fetches the head into Whooper's clone of a
repo it reviews, under the clone's lock, as `refs/whooper/ask/pr-<n>`, checks it out read-only in
`ask-trees` as above, and prints its commit and that folder, and
`whooper ask-read git <owner/repo> <log|show|diff|grep|ls-tree|blame|merge-base|rev-parse> ...`,
which runs git there with only the options a read needs, such as `log --oneline -n 5 -S <text>`,
`diff --stat -U5`, `grep -n -e <pattern>`, and `blame -L 10,20`, each named in full, and refuses
every other option, including those that write a file, run a program, or read outside the clone,
such as `--output`, `--ext-diff`, `--no-index`, grep's `-O` and `-f`, and blame's `-S` and
`--contents`, and any commit or path that names a path outside the clone, absolute or with a `..`
part, alone or after `<commit>:`, such as `HEAD:/etc/hosts`, since git looks for it on disk and its
error says whether it exists; and the web.
`ask-read pr`'s fetch holds the clone's lock alone, as a review's fetch, checkouts, and cleanup do.
`ask-read git` holds it shared with other reads, so agents' reads run at once and wait only for a
command that changes the clone; while such a command waits, new reads wait for it, so reads cannot
hold off a review's fetch or cleanup. Reviews and asks wait for both, so each stops its git after 5 minutes, saying to read fewer old files, since the blob-less clone fetches
each one it lacks from GitHub one at a time, and as soon as the command that ran it is gone, as when
an agent's shell gave up waiting for it and the agent ended. The prompt steers history questions to
`gh`, `ask-read github`, and `git log` limited to a path or `-L`, and asks for `--since` and a path on
`git log -S` or `-G`, since the clone holds file contents only for the default branch's last
`[cache] history_days` days ([Disk use](#disk-use)). The
prompt ends with the PR's stack, bottom first, which whooper ask reads from GitHub as the ask starts,
as `whooper request` reads one, and asks the run to say which PR and commit each fact came from.
[Approvals](#approvals) says what the run may do.

`--quote` is text you selected in the review and `--from` where it sits, such as `What this PR
does` or `src/api.go:42`; the prompt quotes both. The asks Whooper starts itself, a swarm agent's, a
change capture's, and the fix agent's, are saved as `asks/<n>.json` rather than as chats, and run
as the rest of this section says: `--thread <n>` asks a follow-up in the conversation ask `n`
started, and `--json` prints the saved record instead of the answer. The page's Ask panel runs it
this way.

A conversation's asks run in one agent session. The first ask starts it with the whole prompt, and
the workspace's `ask.json` saves its ID, read from Claude's `init` line, the session Devin's ACP
server got the prompt in, or Codex's `thread.started` event. A follow-up, or a retry, resumes it,
`claude -p --resume <id>`, ACP's `session/load` of `devin acp`, or `codex exec resume <id>`, in the
same workspace, with a short prompt: the question and the review's record files that changed since the session's last ask started, such as
`drafts.json` after you edited a draft. The agent keeps the files it read and the skills it loaded,
so it answers without reading them again. A file named as changed is not enough for drafts: a
resumed session told only that drafts.json changed judged the review's comment instead of your edit.
So `ask.json` also keeps the draft comments as the session's last ask started, and the follow-up's
prompt quotes, under "The user's draft comments", each draft that changed since, with where it goes
(`README.md:3`), what changed (edited, included, left out, or added), whether it posts, and its text
now, and lists the drafts you discarded by ID. It always quotes the draft the question is about, the
`--finding` one or those on the line a `--from` of `Draft comment on <path:line>` names, whether or
not it changed, and quotes it first. The quotes stop at 8000 bytes of text; drafts past that are
listed by ID, for the agent to read in drafts.json. A new session's whole prompt has the same
section, with what changed from the drafts the review wrote. The session ends with the workspace: when the
conversation's last ask ended 30 minutes ago, or the folder went to another conversation. The next
ask then starts a new session whose prompt carries the conversation's quote and every question and
answer so far, and its steps start with "Starting a new session: the old one expired". When the
agent no longer has the session, the resumed run exits at once without starting one; whooper ask then
starts a new session the same way, with the step "Starting a new session: the old one could not be
resumed". An ask without a workspace starts a new session each time. Whooper deletes a Devin
session once its conversation ends; Devin's ask sessions live in Whooper's own session store, out of
Devin Desktop's list, unless `[agents.devin] sessions` says otherwise. Claude Code deletes its own
sessions after its `cleanupPeriodDays`, 30 days by default.

whooper-ask refuses a review that is still running, and says so: one whose whooper-review holds the
PR's lock with the run's ID in it. A lock whose process is gone, as after a `kill -9`, or whose
process ID now belongs to a program other than whooper-review, does not count, so a review killed
that way can be asked about. whooper-status, whooper-submit, whooper-rerun, whooper-remove, and
whooper park tell a review that is still running the same way.

whooper-ask saves each ask in the run directory as `asks/<n>.json`, numbered in order from 1. It
writes the record before the agent starts, with `status` `asking` and `pid`, its own process ID,
and rewrites it when the run ends: `answered` with `answer`, or `failed` with `error`, why. So an ask
whose page the user leaves, by opening another review, reloading the page, or opening another of
Prompting Time's plugins, keeps running and saves its answer, since Prompting Time runs the command
apart from the page. Each record holds `id`, its number, `thread`, the number of the ask that started
its conversation (its own for a new one), `question` (a record from before chats may also hold
`finding`, `quote`, and `from`), `agent`, `place` (the provider it ran on, if any) or `place_note` (why it ran on this Mac
when its conversation ran on a provider) once it ends, `started_at`, and once it ends `ended_at`, both in UTC, and for an answer
`transcript`, the transcript's path. `asks/<n>.prompt.md` is the run's prompt. A run that passes
`[ask] timeout_minutes` (30 by default, at most 60) is stopped with everything it started, or kept from starting
when the limit passes before it starts, and, like a run that fails, saves `failed`; its number is
not used again. An ask stopped by a signal, as when Prompting Time quits, or killed, leaves its
record `asking`; whooper show reports such a record as `interrupted` once its `pid` no longer names a
live whooper ask, or a day after it started, whatever the process. An ask a swarm or a capture
started in the background keeps its own error output in `asks/<n>.whooper.log`, and an interrupted
one's `error` quotes that file's last 5 lines, such as `the ask's process ended without an answer; it
printed:` and then `whooper: File exists (os error 17)`, so a crash says how it ended. It leaves out
the watchdog's notes, such as `whooper-ask: Connection dropped · resumed at 3:47 PM`, which the steps
list too, so an ask with nothing else in the file has no `error`: a signal ended it. A retry starts the file again. An ask the user stopped
([Stop an ask](#stop-an-ask)) says `stopped`. An ask's prompt names only the
earlier asks that have their answer, and a follow-up carries only those.

A Claude ask streams its answer: the run prints partial messages (`--include-partial-messages`) to its
transcript, and whooper ask copies the text of the run's newest message to `asks/<n>.partial.md`, at
most every 200 ms, starting again at each new message, since a message that calls a tool is followed by
another and the last message's text is the answer. The answer replaces that file; an ask that fails or
is stopped keeps it, and a retry removes it as it starts. whooper show lists the file's text as
`partial` on an ask without its answer, and `whooper show <run-id> --asks` prints only the run's asks,
which takes milliseconds where the whole review takes about a second. The page reads only the asks when
an open review's `asks/<n>.partial.md` changes, at once, even while you type in a box, and shows the
answer so far above "Asking…", about every half second: whooper ask's 200 ms, then the 250 ms Prompting
Time gathers changes for. The API sends a reply that follows a tool's result all at once when it ends,
so the answer of an ask that reads files appears only at its end (seen with Claude Code 2.1.314 on
2026-12-01). Until then whooper ask writes a line per tool call of the run to `asks/<n>.steps.txt`,
such as "Reading diff.patch" or "Searching for readConfig in head"; whooper show lists them as `steps`
while the ask runs, and the page shows them above the answer so far, the same way. whooper ask removes
the file when the ask ends, except when the user stopped it, which keeps the steps with the answer so
far until a retry. A Devin ask runs on Devin's ACP server, `devin acp` (the Agent Client Protocol:
JSON-RPC messages, one a line, over its stdin and stdout), whose messages say each tool call and
each piece of the reply's text as they come, so it shows its steps and answer so far as Claude's
does, with the same burst after a tool's result; its answer is its last message's text, and
`<n>.transcript.jsonl` keeps every message but the history a resumed session replays. A new session
is one Devin keeps before its first prompt; a resumed one is loaded and switched to `ask_model`.
The session runs in smart mode, and whooper ask rejects each permission request Devin makes, for a
call smart mode would not run, since no one is there to answer it. When the server does not start, the ask runs `devin -p` as
before, which shows its answer only at the end. A Codex ask shows its steps as it goes, and its answer so far message by message,
since Codex prints each message only once it is whole. `[jobs] ask = "claude"` streams the answers
about Devin's reviews too.

`bin/whooper ask <run-id> --retry <n> [--json]` asks an interrupted, stopped, or failed ask again in place: it
rewrites `asks/<n>.json` as `asking`, with the same number, thread, question, quote, and finding,
and a prompt that carries the conversation's answered asks before it, then saves the answer or the
failure there; while the conversation keeps its session, the retry resumes it with the question
alone. It refuses an ask still being answered or one that has its answer. The page's Ask
panel shows an interrupted ask as "Interrupted: the answer didn't finish." in red, with its `error`
when its process printed one, a stopped one as
"Stopped before the answer finished.", and a failed one as "Failed:" and why, each with Retry, which
runs this.

### Ask conversations

A new question about a review starts an Ask conversation: a chat in
[eevee-chat](https://github.com/mattliu-mygit/rust-eevee)'s store in Whooper's state folder,
`~/.local/state/whooper/chats/<id>/`, which the run folder's `chats.json` lists, and which
`whooper run` keeps on an eevee session between messages (`src/ask_chat.rs`). The page's Ask panel
draws it with solid-ditto's AgentChat; on the command line,

```sh
bin/whooper ask <run-id> '<question>' [--quote <text> --from <where>] [--finding <id>] [--wait] [--json]
bin/whooper ask <run-id> --chat <id> '<message>' [--wait]   # runs now, or queues behind the turn
bin/whooper ask <run-id> --chat <id> --stop                 # ends the turn; the queue waits
bin/whooper ask <run-id> --chat <id> --steer '<text>' | --steer-queued <qid>
bin/whooper ask <run-id> --chat <id> --queue-edit <qid> '<text>' | --queue-remove <qid> | --queue-resume
bin/whooper show <run-id> --asks                            # "chats": each in eevee-chat's format 1
```

`--wait` prints the answer once the turn ends, and fails when the turn failed, was stopped, or waits
on your answer. Without `whooper run` a message waits until it starts.

About a review that ran on a provider, the chat runs there, as [Asks on a provider](#asks-on-a-provider)
says. On this Mac, the conversation runs exactly as an ask on this Mac did, on the same AI and model
(`[jobs] ask`, `ask_model`): Claude's auto mode, Devin's smart mode, or Codex's workspace-write
sandbox, with your own settings and MCP servers, never `full`; the review's instructions
(`prompts/ask.md`, the record's files, the finding and quote, the workspace, and the stack) come
once, as Claude's appended system prompt or Devin's and Codex's system prompt, and each message is a
turn. Its agent holds no GitHub login: it reads GitHub through a reader of its own, as an ask does,
with `ask-read` or with Whooper's tools `github_read`, `pr_checkout`, and `git_read`, which
`whooper mcp` serves and which run without asking; its file tools may not write Whooper's `chats/`.
It works in an `ask-<n>` checkout folder as an ask does, which it holds only while a turn runs: once
the chat is idle, the folder's 30 minutes start and the chat gives up its session, which its next
message resumes. A stop runs the folder's teardown script, as stopping an ask did. What the mode asks
about waits in the chat as an approval or a question, which only `answer-approval` answers, after
Prompting Time's confirmation shows the chat (`Whooper review: owner/repo#123`), what the agent asks,
and your answer: `whooper approval <run-id> <request> <option> --chat <id> [--guide <text>]
[--answer <text>]... --print`, then `--expect <fingerprint>`. `whooper run` runs 4 chats at once;
`whooper restart` and its end stop each running turn, which ends with a note, its queue held.
A conversation has no stall watchdog: `[ask] stall_minutes` and Retry are an ask's. A turn whose
agent goes silent, as Devin does on a dead connection, ends at `[ask] timeout_minutes` (30) with
`timed out after …`, or sooner when Devin gives up on the connection after about 10 minutes offline
with `Connection error, send a message to continue retrying`; the chat shows the error, and your
next message resumes the session.

An answer adds as a draft comment on the line its conversation's quote sits on, or to the review's
message, with `whooper draft <run-id> add <path> <side> <line> <text> --from-chat <id>`. Swarm
agents, captures, and fix agents keep their asks, below, which a follow-up (`--thread`) goes on
with; a follow-up or retry in a conversation from before chats that hasn't been converted yet is
refused, until `whooper run` next starts and converts it.

As `whooper run` starts it converts each review's earlier conversations into chats, once: it copies
`asks/` whole to `asks.bak-<date>-<time>/`, then each plain conversation that has no ask still being
answered becomes a chat with its questions, answers, how each ended, and a note naming the copy and
any queued follow-ups; its checkout folder and agent session go with it, or, for one that ran on a
provider, its saved session and edits there ([Asks on a provider](#asks-on-a-provider)).

### Stop an ask

`bin/whooper ask <run-id> --stop <n> [--json]` stops ask n while its agent answers. The Ask panel's
Stop button beside "Asking…" runs it, as does Esc while the focus is in the panel and an ask of the
conversation it shows runs; Esc that closes the selection bar, the Comment box, or the find bar does
only that. It refuses a number that names no saved ask, an ask that is not being answered, and one
whose recorded `pid` is not that ask's whooper ask: a live whooper ask whose command line names the run
and that started no later than the record's `started_at`. Otherwise it writes `asks/<n>.stop` and sends
that process TERM. whooper ask then stops its agent's process tree as for any signal (TERM, then
SIGKILL 4 seconds later), sees the file, and saves the record as `stopped`, keeping
`asks/<n>.partial.md` and `asks/<n>.steps.txt`, and exits 1. A whooper ask that has not saved its
record 8 seconds after the TERM is killed with SIGKILL, along with the process trees of its children,
which run in sessions of their own, and whooper ask --stop saves the record itself. It removes
`asks/<n>.stop` either way, and a retry removes it too. An ask that ended on its own meanwhile keeps
what it saved. It writes only in the run's `asks/` folder and posts nothing.

### Queue follow-ups

While an answer runs, the Ask panel's box stays open: its button says Queue, and each follow-up sent
then waits under the answer, in a list headed "Queued · 2", with Send now, Edit, and Remove. ↑ in the
empty box edits the last one. When an answer ends, the page asks the next as a follow-up in the same
conversation, one at a time, in order. An answer you stopped (Stop, or Esc, which presses it), one
that failed or was interrupted, or a follow-up whooper ask refused before it started, which goes back
first in the list, pauses the list with Resume and Clear: "Queue paused: you stopped the answer".
Send now stops the answer that runs and asks that one next.
A follow-up waits too while you edit it.

The page sends each queued follow-up itself. `bin/whooper ask <run-id> --queue <n> [--queued
<question>]... [--json]` only saves conversation n's list, in order, in `asks/queue.json`, by the
number of the conversation's first ask; none clears it. whooper show lists the file as `ask_queue`, so
the list comes back after the page reloads, as when Prompting Time restarts: the answer that ran was
interrupted, so the list waits for Resume. It refuses a number that names no conversation's first ask
and an empty question.

## Try to break a PR (swarm mode)

`bin/whooper swarm <run-id> [--agents N] [--angles a,b] [--ai AI] [--model M] [--timeout MIN]
[--json]` starts N agents at once, at most 6, that each try to break the review's PR from one angle:
`inputs` (edge-case inputs), `failures` (failure paths), `concurrency` (concurrency and ordering),
`callers` (callers and stored data), `trust` (trust boundaries), and `tests` (the PR's own tests).
Each option overrides a setting for this swarm:

| Option | Setting it overrides | Default |
| --- | --- | --- |
| `--agents N` | `[swarm] agents`, at most the number of angles, since each agent takes its own | 4, or one per angle when fewer are chosen |
| `--angles a,b` | `[swarm] angles`, the angles in order; N agents take the first N | all six, in the order above |
| `--ai AI` | `[jobs] swarm` | the AI Ask uses |
| `--model M` | `[agents.<ai>] swarm_model` | that AI's model for Ask |
| `--timeout MIN` | `[swarm] timeout_minutes`, each agent's time limit, at most 60 | `[ask] timeout_minutes` |

The options reach the agents' asks as settings laid over the config for those runs (the
`WHOOPER_SETTINGS` environment variable, a JSON object merged table by table), and each agent's first
ask records the AI, model, and limit it ran on as `swarm: {"angle", "title", "ai", "model",
"timeout_minutes"}`, so its conversation's follow-ups and retries run on them too.
Each agent is an ask, `bin/whooper ask <run-id> --swarm <angle>`, whose question is its angle's
brief: work at the PR's head with its merge base beside it, build, run the tests, write new tests or
scripts and run them, and report each break it reproduced, most serious first, with the exact command
or test that shows it and the output it got, what should happen instead, and the changed line that
causes it; then what it suspects but could not reproduce, or what it tried when nothing broke. It
pushes, posts, and comments nowhere, as any ask. With eevee's config naming a provider for
`[whooper] swarm`, each agent runs there instead ([Swarms on a provider](#swarms-on-a-provider)).

The agents run as asks do ([Ask about a review](#ask-about-a-review)), on the swarm's AI, each in a
session of its own so they go on after the command ends, but in checkout folders of their own,
`swarm-0` to `swarm-5` beside the asks' `ask-0` and `ask-1`, so they run side by side and take no
folder from your own questions. A follow-up or a retry in a swarm agent's conversation stays in its
folder. The command returns once each agent's ask has saved its record, and prints which ask each is;
`--json` prints `{"run_id", "asks": [{"id", "angle", "title"}]}`.
An agent's ask that ends before it saved its record, as when the review still runs, stops the command
with its reason; the agents started before it go on. It refuses more agents than angles.

On the page, the Ask panel's Swarm button runs it and opens the first agent's conversation; the others
are listed under Other conversations as "Swarm · Failure paths" and so on. Each agent's brief shows
folded, under "Swarm agent · Edge-case inputs: try to break this PR". Its answer offers Draft comments,
as any answer, to turn a break into a draft comment on its line. Each agent is a paid run of the
swarm's AI. The page's Settings tab sets the `[swarm]` defaults, and the swarm's AI and model under
AI and Models.

## See what a change does (change capture)

`bin/whooper capture <run-id> [--ai AI] [--model M] [--timeout MIN] [--json]` starts an agent that
shows what the review's change does by running it, wherever running it shows something: a page or
component, a command's output, an API response, a generated file, an error message, a log line. It is
an ask, `bin/whooper ask <run-id> --capture <n>`, on the swarm's AI, model, and limit (the options
override them as `whooper swarm`'s do), in a swarm checkout of its own, with the merge base beside the
head. Its brief asks it to pick at most 8 scenarios, make each the same way at the merge base and at
the head (the same command, inputs, data, URL, window size, and seed, with timestamps, IDs, and ports
replaced by fixed text), and save each pair as a frame in `captures/<n>/` in the run folder:
`base/<k>.png` and `head/<k>.png`, screenshots of the same size taken with headless Chrome when the Mac
has it, or `base/<k>.txt` and `head/<k>.txt` for text. A scenario the change adds has no base file, and
one it removes has no head file. It writes `captures/<n>/capture.json` last, as
`schemas/capture.json` says: `status` (`captured`, or `not_showable` when running code shows nothing
the change does, such as a pure refactor), `summary`, and `frames`, each `title`, `kind` (`image` or
`text`), `base`, `head`, `how`, and `note`. It returns once the ask started; the capture goes on.

**The red boxes.** `whooper show <run-id>` lists the run's captures as `captures`: each one's `id`, its
`ask`, `status` (`capturing` while the ask runs, `captured`, `not_showable`, or `failed` with
`problem`, as when the agent ended without a `capture.json` that fits the schema), `summary`, and
`frames`. For each screenshot frame, Whooper compares the two PNGs in squares of 8 pixels: a square
where a pixel's red, green, blue, or alpha moved by more than 32 of 255, or that only one side has, as
when the head grew taller, is changed, and changed squares at most one square apart share a box. The
frame lists both sides' sizes and `boxes`, at most the 40 largest, in pixels. For each text frame, it
lists the lines, counted from 0, outside the two sides' longest common subsequence of lines, as
`base_changed` and `head_changed`. A frame whose file is missing, outside the capture's folder, not a
PNG or UTF-8 text, over 8 MB for a screenshot or 256 KB for text, or over 40 million pixels shows its
`problem` instead. Whooper keeps what it found in `captures/<n>/boxes.json` until `capture.json`
changes. `whooper show <run-id> --capture <n> <frame> base|head` prints one side, a screenshot as a data
URL or an output's text, with the file's path. Whooper only draws the boxes; whether a difference
matters is for the frame's note, the review, and you.

**On the page.** Under About this PR, The change, played says what the newest capture found, with
Capture the change to start one, and Play the change, which shows the capture in the walkthrough's
place. The player switches between Before and After every 1.2 seconds, like a short video of the
change, with red boxes drawn over each screenshot at its scale and around each run of changed lines;
Pause holds a side, Before and After show one, a checkbox hides the boxes, and j and k step through the
frames. The capture's conversation is in the Ask panel as "Swarm · Change capture". Views turns the
line off. For your own work, `bin/whooper review-local-work --capture --wait` runs a capture once the review
ends and returns its frames ([Review your local work](#review-your-local-work)).

## Fix the comments (fixes)

`bin/whooper fixes <run-id> [--json]` starts an agent that makes a fix for each draft comment you
included that has no fix yet, so a comment with one clear answer can carry its change. A question,
or a request for evidence (kind `evidence`: run this on main and the branch and link the results,
attach screenshots, give benchmark numbers), has no fix and is never sent. It is an ask,
`bin/whooper ask <run-id> --fixes <n>`, on the swarm's AI and on `[agents.<ai>] fixes_model`, else
the swarm's model (`swarm_model`, else the model for Ask), its follow-ups too (**Model for the fix
agent** in Prompting Time), in a swarm checkout of its own at the review's head with the merge base
beside it, at
`[agents.<ai>] fixes_level` ([Choosing the AI](#choosing-the-ai)): by default `"full"` on Devin and
Claude Code, where it runs `npm ci`, tests, and `git commit` without asking but what [the deny
list](#what-reviews-and-fixes-may-not-do) refuses, and `"auto"` on Codex, whose sandbox runs them in
the fix's checkout. At `"ask"` each command its mode wouldn't run on its own waits for your answer at
the top of the review's page, and the Fixes line says so. A follow-up in the fix conversation runs at
`fixes_level` too; every other ask keeps the ask's mode (Claude's auto mode, Devin's smart mode, or
Codex's workspace-write sandbox).
A review starts its first fixes itself once its findings are final, unless `[fixes] auto = false`,
which leaves them to Generate fixes; a review of local work (every `whooper review-local-work`, whose
checkout the agent that ran it is still changing), a reply check, a review with no
included comment to fix, one already submitted, and one being stopped start none, and with eevee's
config running asks on a provider none starts, since the fix conversation runs on this Mac only. On this Mac the fixer works in the review's own checkout, which
the review puts back to the head as committed, keeping ignored files such as installed packages, and
moves to a swarm folder with what its setup script left running, so the folder's teardown runs once
the conversation lets it go, or at once when the fixer's ask fails to start; with every swarm
folder in use, or on a provider, it takes a swarm folder of its own. The review refuses to move its
worktrees over a folder that is a worktree of another clone, rather than leave that clone listing a
worktree that is gone, and keeps its checkout. A failure to start says why on the review's output (`whooper-review: no automatic
fixes: <why>`), and the review is still done. It runs as one you start would, with the same brief
and `fixes_level`, and `whooper show` lists it under `fixes` the same way.
While it runs, the fixer holds its review's slot in the round, one of `[review] local_parallel`,
so the next review starts once it ends; with reviews on a provider it holds none.
Its time limit is `[fixes] timeout_minutes`, 30 when left out, at most 60. For each comment, its brief
asks it to:

1. Confirm the comment holds at the head, else record `doesnt_hold` with the evidence.
2. Fix only nits, bug fixes, and removing redundant code; never delete a feature or make a design
   decision (a schema, a table, an API's shape, reworking a large part of the PR); fix only when the
   fix changes just the code the comment is about and its tests, and adds no new file, public API,
   dependency, or migration; never choose one of several reasonable behaviors (which of two
   conflicting values wins, what a fallback returns, whether to add a flag, a gate, or a setting),
   even when the comment calls the current behavior a bug. Otherwise record `declined` with why,
   such as "needs a schema change", or for a choice of behavior, which choice the author needs to
   make.
3. Make the smallest fix, with a test for a bug, run the nearest tests, and commit only that change
   as `Fix: <title>`, one commit per comment.

It writes `.whooper-fixes/fixes.json` in its working directory last, as `schemas/fixes.json` says:
one entry per comment, `comment`, `status` (`fixed`, `declined`, or `doesnt_hold`), `reason`,
`commit`, and `tests_run`. The command writes the comments it sends in `fixes/<n>/comments.json` in
the run folder and returns once the ask started. When the ask ends, Whooper drops each entry that
breaks the schema or names a comment it was not asked about, saves each fixed entry's commit as a
patch (`git format-patch`) in `fixes/<n>/`, refusing a commit that is not on top of the review's
head, and checks in a throwaway index whether the patch applies alone on the head. A patch that
doesn't names the earlier fixes it needs in `depends_on`. It writes what it found in
`fixes/<n>/result.json`. It refuses a submitted review, one whose fix agent still runs, and one with
no included comment to fix. Nothing is pushed or posted until you submit with the fixes (below).

Running it again asks the same conversation, which keeps its checkout and commits while it holds its
folder, about the comments with no current fix: new ones, declined ones, and those whose text you
changed since their fix. A follow-up you ask in the fix conversation, such as "make 2's fix keep the
old name", collects its fixes.json again into the newest generation. Once the conversation has let its
folder go, after 30 idle minutes or to another conversation, its next ask commits the saved patches
again (`git am`) on a fresh checkout of the head, with its fixes.json, and tells the agent which
fixes did not apply. Those no longer count as fixed, in `whooper show` or for submit, even when an
older generation's `result.json` still lists them (`fixes/unrestored.json` records each, until its
generation collects again or a newer one makes the fix), and the next Generate fixes asks about them.

A re-review that carries drafts in from the PR's earlier review ([Drafts carried into the next
review](#drafts-carried-into-the-next-review)) carries their fixes too, so the fixer doesn't make them
again: each carried comment's current fix there (fixed, not stale, for the same text) whose patch
applies on the new head, checked in a throwaway index of the head, after the fixes it depends on,
which must carry too, and after every fix carried before it. A rebase with no code change carries
every one; a fix the new head changed under is not carried, and its comment is fixed again. They are
saved as a generation of their own with no ask, `fixes/<n>/`, whose `result.json` names the earlier
run in `carried_from`, as each fix's `carried_from` names the run, generation, and comment it came
from. The automatic fixer and Generate fixes count them as fixed, submit pushes them in order on the
new head, and the fix conversation's checkout has them committed on top of the head, so a fix the
agent lists again unchanged stays carried.

`whooper show <run-id>` lists them as `fixes`: `jobs`, each generation's `id`, `ask`, `status`
(`fixing`, `done`, or `failed` with `problem`), `dropped`, and `approvals`, those a fixing agent
waits on, which `bin/whooper approval <run-id> <id> <option-id>` answers as a review's; and `comments`, by comment ID, the
newest fix of each, with `status`, `reason`, `commit`, `tests_run`, `patch` (its text),
`applies_alone`, `depends_on`, `stale` (your comment's text changed since), `carried_from` (above),
and `included`: your
choice (`whooper draft <run-id> include-fix|leave-out-fix <id>`, saved as `fix_included` in
drafts.json), else whether it is fixed, current, and either applies alone or depends only on fixes
that are included, by your choice or this same rule. So a fix that needs another starts included with
it, and leaving that one out leaves it out too.

**On the page.** The decision bars offer Generate fixes, and say while the agent runs, or that it
waits on your approval, whose request shows at the top of the review with Approve, Reject, and
Guide, as a review's does. Under each
comment with a fix, its status and reason, "carried from the earlier review" for a carried one, and
for a fixed one its diff with an Include fix box,
which, with Commit N fixes, follows your drafts the moment each change is saved.

### Submit with the fixes committed

`bin/whooper submit <run-id> --with-fixes` pushes the fixes you included, of comments you included,
to the PR's branch, then posts the review. The page offers it as a Commit N fixes box beside Comment
and Approve, while at least one fix is included.

1. It reads the PR's head, branch, the repository that holds the branch, and whether a fork's author
   lets maintainers push, in one GitHub read, and refuses new commits since the review with exit 10,
   as every submit does. A fix that needs a fix left out (`depends_on`) refuses with exit 1.
2. In the repo's clone, under its write flock, it makes one commit per fix on the head, as `git am`
   would, after the fixes it needs, but in a temporary index of its own rather than a checkout, so the
   clone's branches and checkouts never change and no file is written out: checking out a large
   repo took most of a submit's time. It reads each fix's patch from the text the fingerprint hashed,
   which it gives git on its standard input, so a patch file changed after the hash changes nothing
   pushed, and commits it with your git identity as author and committer, with the fix's message.
   No git hook runs.
3. Before pushing, it checks the review with GitHub: it creates the review, at the PR's head, as a
   pending review, which only you see, then deletes it. When GitHub refuses it, such as for a comment
   on a line outside the diff or while you have a pending review of your own open on the PR, or the
   pending review can't be deleted, nothing is pushed or posted and the fixes stay included.
4. It pushes to `https://github.com/<branch's repo>.git` without force, with your git credentials.
   - Pushed: the review posts at the new head, without a thread for each fixed comment, the other
     comments moved past the lines the fixes add or remove, and its message ends with
     `Pushed fixes:` and a line per commit, such as `- a1b2c3d Fix: Line 1`. submit.json's `fixes`
     holds the new `head` and each commit's `sha`, `subject`, and `comment`; follow-ups and
     `review-decision` count the review as on that head, so your own fix commits bring no follow-up.
     When GitHub then refuses the review anyway, the submit goes with it: Whooper pushes one commit,
     without force, on top of the branch as it is, that reverts every fix commit and names each,
     `Revert the fixes Whooper pushed`, with your identity and signature, as the fix commits have;
     deletes `submit.json`; and carries the review forward to the revert commit, as for a head that
     only rebased, so the fixes are still included and Submit can run again. Only when the revert
     can't apply, as when the author changed the fixed lines meanwhile, or can't be pushed,
     `submit.json` keeps saying `posting`, with `fixes` and GitHub's answer and why the revert failed
     in `error`, so no second submit pushes the fixes again; whooper-show gives the
     two as `unposted`, and the review's page says "Fixes pushed, review not posted" with the error.
     Until it posts the review is in Needs a look, whatever its verdict, and its row says
     `fixes pushed, review not posted`. Two commands act on such a submit, and only on one whose
     `submit.json` says `posting` with the pushed `fixes`:
     - `bin/whooper submit <run-id> --post-only` (the banner's **Post review…**, while the PR is
       open, action `post-review`) posts the review that `submit.json` saved, as the submit would
       have: at the push's new head, the other comments moved past the fixes' lines, the message
       ending with `Pushed fixes:`, then its thread replies; it pushes nothing. When the clone no
       longer has the fix commits, which no branch keeps, it fetches them first. An approval of your
       own PR posts as a comment, since GitHub refuses it, and `submit.json`'s `request` then says
       `COMMENT`. It confirms like submit: `--print` writes the review and replies to
       `submit-request.json` and prints their fingerprint, and `--expect` posts only that request,
       else exits 13. Posted, `submit.json` says `posted`, with GitHub's `response`, the `fixes`, and
       `posted_after_fixes`; refused again, it keeps saying `posting`, with GitHub's new answer.
     - `bin/whooper submit <run-id> --posted-by-hand` (**I posted it**, action `mark-posted`)
       records that you posted the review on GitHub yourself: `submit.json` says `posted`, with
       `by_hand`, and keeps the request and fixes. It posts nothing, so it needs no confirmation.
     Either way the review no longer waits on you, and Submit stays locked, since a second submit
     would push the fixes twice.
   - Rejected as no fast-forward, since the author pushed meanwhile: nothing posts, and the review
     is refused with exit 10 as for any new commits, so the next round reviews them.
   - Refused, as GitHub refuses a user without write access, or not tried, for a fork whose author
     doesn't allow maintainers' edits or a branch whose repository is gone: each fixed comment posts
     with its fix, as a ```` ```suggestion ```` on the lines it changes when it changes one range of
     lines in one file that the PR's diff shows, else as its diff in a code block on the comment's
     line. submit.json's `fixes.refused` says why. An approval that would not be safe without the
     fixes refuses with exit 11 instead.

`--print` puts the push in `submit-request.json` as `fixes`: the `repo`, `branch`, each fix's
`comment` and `patch_sha256`, and `if_refused`, the comments that post in place of the fixed ones if
GitHub refuses the push, so the fingerprint covers all of it. It also prints a line naming the
repository, the branch, and how many commits it pushes, which Prompting Time's confirmation shows.
While it runs, submit writes each step, such as `Committing fix 2 of 4`, `Pushing to <repo> branch
<branch>`, and `Posting the review`, to the file `$PROMPTING_TIME_PROGRESS` names, which Prompting
Time's confirmation shows in place of Sending….

The not-safe-to-approve check (exit 11) counts a comment whose fix is pushed as addressed, and a
look-first verdict as lifted once every finding but nits has a fix that pushes; it counts none
when it already knows nothing will push, as for a fork whose author doesn't allow maintainers' edits,
so `--print` refuses before the confirmation. Under `--print`, an
approval with fixes reads the base branch's rules (`GET /repos/{repo}/rules/branches/{branch}`), and
when a `pull_request` rule sets `require_last_push_approval`, `--print` warns that once you push, your
approval won't count toward merging. Branch protection set the classic way needs admin rights to read,
so its requirement goes unwarned.

## Explain a PR in plain words

The walkthrough opens with About this PR, the overview's `explainer`, open under the verdict and
above the PR's description, for a reader new to the codebase. In order, it gives:

- the point: one or two sentences on what the PR is for;
- Why: the problem or customer use case, with one concrete scenario, or that the PR doesn't say who
  asked for it;
- What it does: what changes for a user or caller, with one example as "Before this PR ... Now ...";
- How it works: the mechanism in a few sentences, with links to the key functions and files;
- Design decisions: 2 to 5 choices the PR made, each with the alternative it didn't take and the
  tradeoff, marked "Inferred from the code" when the PR doesn't say why;
- Where it fits: the system and the PR's place in its stack;
- Terms: 3 to 8 terms the PR uses, each defined in one sentence.

The rules are `prompts/explainer.md`, which `prompts/review.md` includes; the review's agent reads
the repository's docs, such as `AGENTS.md`, for the terms. They answer the questions asked most in
Ask: of 140 asks on 2026-11-26 to 2026-12-04, 17 asked what the PR does, 16 why it is needed or what
the customer use case is, 15 what a term means, and 29 challenged a design, often as "why not X?". A
link to code shows its line in the walkthrough when a layer shows it, and else opens the line on
GitHub at the reviewed head.

About this PR replaced Whooper's summary, a second section that said much the same, on 2026-12-04.
A review from before then shows in it from whatever it wrote: a review with no explainer shows its
`summary` as the point; one whose explainer has no `point` shows its `summary` and `code_line` as
How it works; either shows its top-level `before` and `now`, and its `before_after` rows, under What
it does. Reviews no longer write those top-level fields.

Whooper checks the explainer part by part (`check-overview`): it leaves out a part it does not know,
each text part that breaks the schema, `before` without `now` and `now` without `before`, each code
link, decision, or glossary term that breaks it or comes past its list's cap, and a glossary term an
earlier term names in any case; all of it goes without a `point` or a `what` that fits. Elsewhere in
the walkthrough, the first use of each term in a paragraph gets a dotted line, and a click, a tap,
Enter, or Space shows its definition after it. A term in lower case, such as "saved view", matches in
any case and with a plural s; one with a capital, such as "Case", only as written, so "in this case"
is no use of it.

`bin/whooper explain <run-id>` writes the explainer for a finished review without running the review
again, as for a review from before reviews wrote all of it. The AI for rewriting places runs with an
ask's read-only tools on `prompts/explain.md` and the review's record (`github.json`,
`overview.json`, `stack.json`, `diff.patch`, `log.md`), checks out the PR's head read-only with
`whooper ask-read pr` to read the key code and the repository's docs, and answers with the explainer
as JSON. Whooper saves what keeps the rules as the overview's `explainer`, in place of any older one,
reading `overview.json` again under the run folder's lock so a rewrite of places that ends at the
same time keeps its part, and prints "Wrote About this PR, with 3 design decisions and 6 terms.",
with each part it left out and why; it fails, changing nothing, when neither a `point` nor a `what`
keeps the rules or the answer is not JSON. Its record is `explain.json`, as `places-rewrite.json` is
for a rewrite, with `explaining` and `explained` for `rewriting` and `rewritten`, and each part left
out as `problems`; whooper show prints it as `explain`. `--item` and `--stop` work as for
`rewrite-places`. On Whooper's page, About this PR of a review whose explainer has no point offers
"Explain this PR", then "Explaining this PR in plain words…" with the agent's last three steps and
Stop, and the new section in place once it ends.

## Explain a changed function

Each changed function, class, and test in the Diff and in the walkthrough's code has a quiet row under
its declaration, "? Explain parseLimit"; in a file the PR changes, so do the types and constants it
changes, and a hunk with a change outside all of them, or a file in a language the outline can't read,
has one row for the hunk, "Explain lines 40–58". The page finds them with the outline's regions
(`page/src/regions.ts`). A click on the row, or E with code selected (the selection bar shows
"Explain (E)"), opens it in place into a card, and Esc or × closes it. The first click runs
`bin/whooper explain-code <run-id> --file <path> --name <name> --lines <first>-<last>`; the card shows
"Explaining parseLimit… 14 s" with the agent's last steps (Claude, Codex) and Stop, then What it does,
What this PR changed, Callers and effects, and two or three questions. A caller the diff shows opens
the Diff at its line; any other opens the file at the review's head on GitHub. A question opens the Ask
panel and asks it about the function's lines (`--quote`, `--from <path>:<line>`). The card ends with
"Explained at 41c494e", and says so when the PR has new commits since.

whooper explain-code checks out the review's head read-only (`src/ask_trees.rs`), so the agent reads
the code with its file tools and runs no command, then runs the AI for rewriting places on its
`ask_model` with an ask's read-only tools on `prompts/explain-code.md`: the code's file, name, and
lines, the checkout's folder, the callers `connections.json` found, the review's `github.json`,
`overview.json`, and `diff.patch`, and the file's part of the diff. When Whooper has no clone, the
prompt names `whooper ask-read git <repo> show <head>:<path>` instead. The answer is JSON with `does`,
`changed`, `callers` (path, line, name, effect), and `questions`. Whooper keeps `does` and `changed` of
at most 900 characters, up to 6 callers whose file and line are in the head, and up to 3 questions of
at most 200 characters, and prints what it left out; without a `does` it saves nothing. On an example-org/widgets
review on 2026-12-04, three explanations took 62, 62, and 181 seconds, the last making the head's
checkout.

Each explanation is saved as `code-explain/<key>.json` in the run's folder, `<key>` a hash of the file,
the name, and the head: `explaining` with its `pid`, then `explained` with `explanation` and any
`problems`, `failed` with `error`, or `stopped`. A second run on saved code prints the saved one at
once. `--stop` with `--file` and `--name` stops one as `whooper ask --stop` stops an ask. whooper show
lists them, oldest first, as `code_explains`, `interrupted` once the process an `explaining` record
names is gone, and with `steps` while a Claude or Codex agent works. The prompt, transcript, and error
output sit beside each record as `code-explain/<key>.*`.

## Rewrite a review's places in plain words

Reviews from before 2026-12-01's plain-words change wrote each place to look as a title and a
`reason`, such as "RunRow repeats RunSummary fields" and "Five identical fields in two types can
drift once either adds a field such as tags.", which a reader new to the code can't follow.
`bin/whooper rewrite-places <run-id>` rewrites such a review's places as today's reviews write them,
without running the review again: a title that says what's at stake, then what the code is for, what
the PR changes, what could go wrong with one example, and what to check (`prompts/places.md`, which
`prompts/review.md` includes too). The AI for rewriting places ([Choosing the AI](#choosing-the-ai)) runs with an
ask's read-only tools and permissions on `prompts/rewrite-places.md`, the review's places, and its
record (`places.patch`, `diff.patch`, `findings.json`, `log.md`, `overview.json`, `github.json`,
`test_gaps.json`), and answers with each place's new words as JSON. It took about 40 seconds for a
review of 4 places on 2026-12-01.

Whooper takes only the words from the answer: `title`, `context`, `does`, `risk`, `check`, and
`suggested_comment`. Each place keeps its `id`, `path`, lines, and `evidence`, so a rewrite can't move
it, and loses its `reason`. Whooper checks each rewritten place as it checks a review's
(`check-overview`), and keeps the old words of a place whose new words break a rule, that the answer
leaves out, or that it names twice; a bad suggested comment goes alone. It prints "Rewrote 4 places in
plain words.", or which places kept their old words and why, and fails, changing nothing, when no place
keeps the rules or the answer is not JSON. Before it replaces `overview.json`, the first rewrite saves
the places as the review wrote them in `overview.places-before-rewrite.json`; a later rewrite keeps
that file. It refuses a review that still runs and one with no places or no overview Whooper keeps.

The rewrite's record is `places-rewrite.json` in the run's folder: `queued`, `rewriting` with its
`pid`, then `rewritten` with how many places it rewrote, each it did not as `problems`, and its `line`;
`failed` with `error`; or `stopped`. Each has `agent`, `started_at`, and `ended_at`. whooper show
prints it as `places_rewrite`, `interrupted` once the process a queued or rewriting record names is
gone, and while a Claude or Codex agent works, `steps`, from `places-rewrite.steps.txt`, one line per tool call
as for an ask. The prompt, transcript, and error output are `places-rewrite.prompt.md`,
`.transcript.jsonl` (Claude, Codex) or `.transcript.json` (Devin), and `.stderr.log`.

`bin/whooper rewrite-places --item <run-id> ...` rewrites several, each in a whooper rewrite-places of
its own, as many at once as `[review] local_parallel` lets reviews run, the rest queued, and prints one
result for each, as other commands that take `--item` do. `bin/whooper rewrite-places <run-id> --stop`
marks a queued rewrite stopped, so its batch skips it, and stops a running one as `whooper ask --stop`
stops an ask: a marker file, TERM, and SIGKILL with the agent's process tree 8 seconds later. Either
way the places stay as they were.

whooper status offers the `rewrite-places` row action for a finished review that is not submitted and
whose places include one without `does`. On Whooper's page, Places to look shows "Rewrite in plain
words" above such places, then "Rewriting in plain words…" with the agent's last three steps and
Stop, and the new places in place once it ends. The lists offer "Rewrite places" for the reviews you
select, on a line of its own that leaves the other actions free while it runs.

## Rerun a review

`bin/whooper rerun <run-id>` queues another review of a run's PR, such as one whose setup script
failed while Docker was not running, asks whooper-run to start it now, and prints how it starts
([Reviews you ask for start now](#reviews-you-ask-for-start-now)). It reads the PR's head with your
gh login, puts the run's work item at that head on the recheck list, and marks that head's record
`retry`. Whooper reviews it whatever earlier reviews at that head did: you asked for it, so
the limit of 3 failures at a head does not hold it back. When the head only rebased since the PR's
newest review, the round keeps that review instead and starts no review
([No-op rebases](#no-op-rebases)): the row then says `rebased, no code change`. When a round's
poll lists the PR at that head, as while its review request stands, the round reviews the poll's
item instead, once. Once the new review starts,
its record counts toward both limits as usual, and as the PR's newest run it supersedes the run you
reran, which no longer needs you. It clears the PR's intent: it unparks a parked PR and unmarks one
you marked done or removed ([Remove a review](#remove-a-review)). `owner/repo#12` reruns the PR's
newest run.
Until that review starts, whooper-status and whooper-reviews give the PR's newest review
`rerun_queued_at`, when the rerun was queued; `rerun_runs_now`, true when the round running now
runs it: one whose select has yet to read the recheck list, or that chose the PR; and how it starts:
`rerun_start` is `waits`, with `rerun_ahead` the PRs before it in the running round's queue,
`paused`, `stopped` while whooper-run isn't running, or else `starting`, and `rerun_words` says so.
Its item moves to Reviewing, since another review is on its way, as for a review that waits; it no
longer needs you, and its line says `Rerun starting…`, `Rerun queued · starts next`, `Rerun queued ·
2 ahead`, `Rerun queued · Whooper is paused`, or `Rerun queued · Whooper isn't running` in place
of what the review said, such as why it failed, which the page shows as the previous attempt when
you open it. Within a second or so of `Rerun starting…`, the review runs, and the row says
`reviewing since 3:45 PM`.
A recheck-list item that whooper-review, whooper-submit, or a round wrote on its own is no rerun:
only whooper-rerun marks the head's record `retry`, and the review's start replaces that word. A
round that stops at a cause that stops every review before it starts the rerun leaves the review
waiting at that cause again, and its line says so; the rerun stays on the list for the round after.
whooper-rerun refuses a run ID that names no run directory, a review that is still running, and a run
without `run.json` when no other run of its PR number has one, since only that file names the PR's
repo; with one, it reruns the PR that run names. `owner/repo#12` for a PR with no run reruns the
item a request put on the recheck list, as for a request you parked before it ran, and is refused
without one. Rerun review works on any review that isn't running,
reviewed, failed, or parked, and on a removed one in Past reviews, which it puts back in the list;
it unparks a parked PR first and says so, as `unparked owner/repo#12, and started …`. Prompting Time runs it as
the manifest's `retry` action, titled Rerun review, adding the run ID; a review's row menu there adds
`--item` before it. `--item` given more than once queues each review
([Act on several reviews](#act-on-several-reviews)).

`bin/whooper rerun --full <run-id>` is Review anyway, for a review the review agent declined: the
recheck list's item also says `force_full`, the review reads the whole PR rather than what changed since
its earlier review ([Re-reviews](#re-reviews)), and its prompt says you asked for a full review of the
PR at that head, which the agent may not skip. `--force-full`, its old name, still works. It holds
at that head only: a poll's item at that head keeps it, a poll's item at a new head or a later plain rerun drops it. Until the review starts, its
line says `Full review starting…` or `Full review queued · …`, and whooper-status gives it
`rerun_forced` true. Prompting
Time runs it as the manifest's `review-anyway` action, a row action of Not reviewed reviews.

Before Whooper's buttons said Rerun, the command was `bin/whooper retry`, and that name still works.
The manifest's action keeps the name `retry`, since Prompting Time goes on using the manifest it read
when it started or installed Whooper, and the record keeps the word `retry`, so a record an older
Whooper wrote still counts.

Without a rerun, a review that fails is retried on its own, whatever brought its PR in, a Slack ask
too: whooper-review puts its work item on the recheck list unless the list holds the PR already, and
the list keeps it until a review at its head is done or has failed 3 times there, so each later round
reviews it again until then. While a GitHub review request names you, the next poll lists the PR as
well, at the head it has now. A review whose PR you park, even while it runs, or that you remove is not retried, and
select drops the item of a PR GitHub merged or closed. Right before reviews start, whooper-round asks
GitHub, in one read of the PRs whose reviews start now (10 seconds at most), whether each PR is still
open: a merged or closed PR's review does not start, its round's log says so, with no failure and no
notification, the PR leaves the recheck list, and its sync entry and newest review are saved and
marked as a sync would ([Sync with GitHub](#sync-with-github)); a read that fails lets the reviews
start as before.

The same read gives each PR's base as GitHub has it now. When it differs from the base the review was
queued against, as after the parent PR in a stack merged and GitHub deleted its branch and moved the
PR onto the branch the parent merged into, the review takes the new base: the round's log says, for
example, `--- example-org/widgets#4512 Base changed since queued: #4510 merged, now based on master`, the
review page shows that line, and the prompt says what changed. The review then fetches as its base the
merged parent's last head, which keeps the diff to the PR's own changes even when GitHub squash-merged
the parent into master under another commit; without a merged parent it fetches the new base's commit.
A review fetches any base other than the trunk by commit, the parent's head or the base branch's commit
as the read found it, so a branch deleted between the read and the fetch does not break it. The read
takes the parent PR's head as GitHub has it now, not the base commit GitHub records on the PR, which
GitHub refreshes only when the PR's own head moves. A PR in a stack that whooper request queued keeps
its parent's head from then; when the parent got commits since, as after a restack, the review takes the
parent's head now, so the diff still holds only the PR's own changes, and the log and the review page
say, for example, `Parent #4510 moved since queued: now at 1a2b3c4`. A parent amended or rebased before
the PR was restacked has a head the PR's history lacks, so the review diffs from the parent's head when
queued (`pinned` in `base_change`), which the PR still sits on. A fetch
that fails anyway looks at the PR once more and, when that changes the base, fetches again before it
fails as `base_branch_gone`. The work item keeps what changed as `base_change` ({`from`, `to`, `parent`,
`merged`, `base_sha`, `note`, and `parent_moved` and `pinned` when only the parent's head moved}) at that head, as it
keeps `base_sha`.

A review that fails at a cause that stops
every review leaves the round's other reviews waiting for the next round, as before. whooper-status
gives a failed review `retry`, from the same files: `next_round`, whether the next round reviews the
PR again on its own; `head_sha`, the head that review takes, or the review's own when none comes;
`failures`, how many reviews failed at that head, counting a record left saying running; and
`max_failures`, 3. A review in Review failed says it on its line after why it failed: `retries next
round (1 of 3)`, `retries next round at the new head`, `failed 3 times at this head`, or, for a review
you parked, marked done, or removed or a PR GitHub merged or closed, `won't retry on its own`; Rerun review in the
row's ⋯ menu tries it again.

## Review your local work

`bin/whooper review-local-work [path] [options]` reviews work in one of your checkouts before it is a pull
request, with the review a PR gets: the repo's setup script, the untested changed lines, the callers
of the changed code, your review skills and skill sets, the sessions, the walkthrough, the examples,
and the mutation step. It is for coding agents to call while they develop: the agent starts it, waits,
and reads the result as JSON, so the review comes when the agent's work is ready for one. The page
lists it, read-only, in its own group, Your local work.

**What it reviews.** The checkout's HEAD and, unless `--committed` or `[local] uncommitted = false`,
its uncommitted changes, tracked and untracked files that are not ignored, against the merge base with
`--base`, else `[local] base`, else the default branch the checkout's origin names. Uncommitted
changes go into a commit made from a temporary index on top of HEAD, which no ref names, so the
checkout's branch, index, and files stay as they are. The review fetches that commit and the base from
the checkout into Whooper's clone, over git's protocol v2, which fetches a commit by its ID; nothing is
pushed, and the clone keeps both under `refs/whooper-local/<run-id>/` for the asks about the review.
The checkout's repo is the configured repo one of its remotes names on GitHub, origin first, or
`--repo owner/repo`. It refuses a checkout with no changes since its base.

**How it differs from a PR's review.** Its run ID is `<stamp>-local`, and its lock names its
checkout and branch, so two checkouts are reviewed at once, and one checkout's branch once at a time.
No round selects, syncs, retries, re-reviews, or follows it up, and it runs at once, in its own
process, beside the round's reviews and outside `[review] local_parallel`. It reads nothing from GitHub: it
has no `github.json`, PR details, or stack, and its prompt says the work is local, with the branch,
the checkout, and its commits since the merge base, the snapshot last. It writes no PR record. On the
page its row names the branch and the repo, its header the checkout too, with your home folder as
`~` (`~/code/widgets`), which whooper-status gives as `home`, and it is read-only: no decision, Submit,
Park, Rerun review, draft edits, Ask question box, Swarm, or Capture, since what they start would not
reach the agent; the Ask panel shows the swarm's and the capture's conversations. It starts no fix
agent, whatever `[fixes] auto` says ([Fix the comments](#fix-the-comments-fixes)). Once it ends, Remove
on its row or in its header takes it off the list, as for a PR's review, and Restore in Past reviews
puts it back.
`review-local-work` reviews it again.

| Option | Setting it overrides | What it sets |
| --- | --- | --- |
| `--repo owner/repo` | | which configured repo the checkout is |
| `--base REF` | `[local] base` | what the work is compared to |
| `--committed` | `[local] uncommitted` | leave uncommitted changes out |
| `--ai AI`, `--model M` | `[jobs] review`, `[agents.<ai>] review_model` | the review's AI and model |
| `--sessions N` | `[review] sessions` | sessions, 1 to 4 |
| `--skills a,b` | `[review] skills` and `[[review.skill_sets]]` | the skills the review loads, alone |
| `--timeout MIN` | `[review] timeout_minutes` | the review's time limit |
| `--skip steps` | `[local] skip` | steps to leave out: `setup`, `gaps`, `connections`, `examples`, `mutation` |
| `--swarm N` | `[local] swarm` | swarm agents to start once the review ends, 0 for none |
| `--swarm-ai`, `--swarm-model`, `--swarm-angles`, `--swarm-timeout` | as `whooper swarm`'s options | the swarm's AI, model, angles, and limit, and the capture's |
| `--capture` | | run a change capture once the review ends ([change capture](#see-what-a-change-does-change-capture)) |

The options reach the review as settings laid over the config (`WHOOPER_SETTINGS`), so they pass the
checks the config does. Without `--wait`, it prints the run ID once the review made its run folder,
and the review goes on in a session of its own; its item, the review's error output, and what it
printed stay in `~/.local/state/whooper/local/`. `--swarm` and `--capture` need `--wait`, and
`[local] swarm` applies only with it: they start once the review ends, at once, and only a command
that waits sees it end. With `--wait`, it waits for the review, then for the swarm and the capture,
and prints the result; `--json` prints `run_id`, `run`, `repo`, `branch`,
`head_sha`, `merge_base`, `snapshot`, `status` (`reviewed`, `skipped`, or `failed`), `verdict`,
`verdict_reason`, `skip_reason`, `findings` (each `id`, `path`, `line`, `side`, `kind`, `title`, and
`draft`), `failure` for a failed review, `swarm` (each agent's `id`, `angle`, `title`, `status`,
`answer`, and `error`), `swarm_error`, why the swarm didn't start, else null, and `capture`, null
without `--capture` (its `id`, `status`, `summary`, `problem`, `frames` as `whooper show` lists them,
`folder`, the capture's absolute folder, which each frame's `base` and `head` are relative to, and the
agent's `answer`; a capture that didn't start is `failed` with why in `problem`). A swarm or capture
that can't start leaves the review's result whole. It refuses, before reviewing, a swarm of more
agents than angles. It exits 1 when the review failed. With `--wait`, a signal that stops it stops the
review too.

**For coding agents.** `skills/whooper-review-local-work/SKILL.md` teaches an agent when to run it (after
a coherent change, not after every edit, since a review is a paid 10 to 30 minute run), how to read
the result, and to check each finding, fix what holds, and say why it left the rest. Link it where
your agents load skills, such as `ln -s ~/whooper-public/skills/whooper-review-local-work ~/.agents/skills/`
and the same into `~/.claude/skills/`.

## Request a review

`bin/whooper request <text>` finds the pull requests `<text>` names and the rest of each one's stack,
and prints them as JSON. It reads GitHub with your gh login and posts nothing. Text can hold PR URLs,
such as `https://github.com/example-org/widgets/pull/123`, `owner/repo#123`, and `#123`, which means the PR of
the first repo the config's `[repos]` names, and links to GitHub stacks, such as
`https://github.com/example-org/widgets/stack/4620`, which bring the stack's PRs as GitHub's stacks API
(`gh api repos/<owner>/<repo>/stacks/<n>`) lists them; a stack GitHub doesn't have is a note, such as
`example-org/widgets stack 99: GitHub has no such stack`, and fails the command when the text names nothing
else. Text with none of those, such as `the ledger rows stack by jamie`, goes to the reviews' AI (with its `review_model`), in a run
that may use only `gh pr list`, `gh pr view`, and `gh search prs`, which Whooper runs for it with
your gh login, in the repos it reviews ([GitHub access of agents](#github-access-of-agents)),
and that answers with `owner/repo#number` lines, or `none:` and why, which fails the command with
those words. That run's prompt, answer, and transcript stay in `<state>/requests/<time>/`, and it
stops at `[ask] timeout_minutes`.

A stack is a chain of open pull requests in one repo where each one's base branch is the head branch
of the one below it, down to a PR based on the trunk, the repo's default branch. From each PR it
found, whooper-request follows that chain down, reading the open PR whose head branch is the PR's
base branch, and up, reading the open PRs whose base branch is the PR's head branch, a GraphQL read
for each step of the stack with every lookup of the step in one read, until no PR is new, or 40 PRs,
which a note then says. A PR in a GitHub stack brings every PR of that stack in one read, from the
stack GitHub keeps, and its parent is the PR below it there when no base branch links them. A PR body
that lists its stack, as ghstack writes it (`Stack from ghstack` and a list of `#123`, the top first),
links the PRs it lists too, best effort, when no base branch does, unless the PR is in a GitHub stack,
whose bodies may list the stack bottom first. A fork's PR is never part of a stack. Each stack prints bottom to top, a PR that two PRs build
on first and then each of them with the PRs above it, children by number; stacks come in the order
the text names their first PR. For example, `bin/whooper request '#103'` on the stack 101 ← 102 ←
103 ← 104 prints 101, 102, 103, and 104, and 102 says `"position": 2, "size": 4`, its parent
`owner/repo#101`, its children `["owner/repo#103"]`, and `base_sha`, 101's head.

```json
{"format": 1, "text": "#103", "resolved_by": "refs", "notes": [],
 "prs": [{"repo": "example-org/widgets", "pr": 102, "url": "…", "title": "…", "author": "jamie",
          "state": "open", "draft": false, "base_ref": "ledger/rows-1", "head_ref": "ledger/rows-2",
          "head_sha": "…", "additions": 78, "deletions": 1, "changed_files": 2,
          "stack": {"id": 1, "position": 2, "size": 4, "parent": "example-org/widgets#101",
                    "children": ["example-org/widgets#103"], "base_sha": "<101's head>"},
          "reviewed_at_head": false, "queueable": true, "selected": true, "notes": [],
          "queued": null}]}
```

`resolved_by` says whether the text's references or the agent named the PRs. A PR is `queueable`
unless GitHub merged or closed it, the config has no `[repos."<owner>/<repo>"]` table for it (but
while a review writes a repo's environment file itself, [Reviews on a provider](#reviews-on-a-provider)), you
parked it ([Park a review](#park-a-review)), with the note `you parked it; unpark it to review it
again`, or a review of its head runs now; its
`notes` say which, and also `reviewed at this head` (its record at the head is done), `already
queued`, and `draft`. `selected` is what `--queue` queues without `--pick`: each queueable PR not
reviewed at its head and not already queued. A queued PR whose head only rebased since its newest
review keeps that review when the round selects it, without starting a review
([No-op rebases](#no-op-rebases)); a later request then notes it `reviewed at this head`.

`--queue` queues a review of each selected PR, or with `--pick <owner/repo#123>`, given once a PR,
of exactly those, and says so in each PR's `queued` and the count in the top-level `queued`. It
refuses a pick that the text did not bring in. A pick that is not queueable, such as one whose review
a round started after you looked, gets `queued: false` and a top-level note, such as
`owner/repo#2 can't be queued: a review of this head is running now`, while the other picks queue;
when no pick could be queued, it queues nothing and exits 1 with those notes. As
[Rerun a review](#rerun-a-review) does, it marks the head's record `retry`, so the limit of
3 failures at a head does not hold the review back, and asks whooper-run
to start the queued reviews now ([Reviews you ask for start now](#reviews-you-ask-for-start-now)):
each queued PR's `start` says `started`, `waits` with `ahead`, `paused`, `stopped`, or `pending`, and
the top-level `started` counts those that started. A requested review runs once: new commits to the PR,
pushed during the review or after it, queue no re-review ([Re-reviews](#re-reviews)), so an agent session that wants another review of its own
PR asks again; its item has `"rereview": false`. Commits pushed while it waits in the queue are read: the round's look at the PR just
before the review starts moves the review, and its recheck list item, to the head GitHub has then, and the round prints
`has new commits since it was queued: reviewing <head>`. `--rereview` asks for re-reviews as Slack asks and
review requests get them, and the item then has `"rereview": true`. Reruns and re-reviews keep either. A
review requested before requests could run once has no `rereview` and keeps its re-reviews. The recheck list's item has
`"source": "request"`, a reason quoting your text, and `stack`: its position, the stack's size, and each PR of the stack with its
title, author, branches, head, state, and parent. When the PR's base branch is its parent PR's head
branch, the item also has `base_sha`, the parent's head, and the review fetches that commit instead
of the base branch: the merge base is then the parent's head, so the diff holds only the PR's own
changes, even after the parent's branch moved on or was deleted once it merged. The review's prompt
lists the stack, bottom to top, marks the PR, names its parent and the PRs built on it, and says to
review only its own changes. When the poll lists the PR at the same head, as while a review request
for it stands, the poll's item takes the request's `stack` and `base_sha`, and a failed review's
retry keeps them. A review of the PR at a new head, from a rerun or from new commits, keeps `stack`
but not `base_sha`, and diffs against the base branch: after a restack the new head may not descend
from the parent's old head, and a diff from there would hold the parent's changes too.

Until the review starts, whooper-reviews lists a queued PR that has no review in the lists, never
reviewed or with its newest review removed, under `requests`: `repo`, `pr`, `title`, `author`, `additions`,
`deletions`, and `changed_files` (the PR's size as GitHub gave it to the request, null for a request
queued by an older Whooper), `url`, `head_sha`, `queued_at`, `runs_now`, `stack` (see [Stacks in the
lists](#stacks-in-the-lists)), `stack_words`, such as `2 of 4 in stack`, its place in the stack
the request read, `group`, and `actions`. `group` is `reviewing`, whose row offers `park` and
`unqueue`, or `parked` once you park the PR, which no other row then shows, whose row offers `retry`
and is unparked by `park --undo`. For example, `bin/whooper park owner/repo#12` on a request for #12
moves its row to Parked, with `words` `parked`; `bin/whooper park owner/repo#12 --undo` puts it back
in the queue, and `bin/whooper rerun owner/repo#12` unparks it and queues it at the PR's head now. A queued PR that has a review shows on that review's row instead, as a rerun does, with
`rerun_requested` true, and its line says `Queued · next round · 2 of 4 in stack` or `Queued · runs
now`. Prompting Time runs it as the manifest's `request` action.

## Sync with GitHub

```sh
bin/whooper sync   # reads each listed review's PR on GitHub; posts nothing
```

whooper-sync reads, for the newest review of each PR that you did not remove, or removed after
posting it as a comment in the last 30 days ([Follow-up reviews](#follow-up-reviews)), whether
GitHub has merged or closed the PR, its head, and its last 100 commits, with one GraphQL read (`gh
api graphql`) for every 25 PRs, so about 90 PRs take 4 reads of about 3 seconds each. GitHub fails a
read it works on for more than about 10 seconds with HTTP 504, so a read that fails that way, or
that gh gives up on after 30 seconds, is read again as two halves, down to one PR, and each such
failure logs one line, such as `whooper-sync: couldn't read 25 PRs, example-org/widgets#4300 to #4331: gh:
HTTP 504; reading them again as 13 and 12`. After 120 seconds of reads, a sync reads no more, and
lists the PRs it did not read as errors. Merging is final, so a PR the last sync found merged, whose
newest review is still the same and holds its PR details, is not asked about again, and later syncs
mostly ask about the open PRs; a merged PR's review without details is asked about once more for
them. It then:

- saves the state of a merged or closed PR, which whooper-status reads, so its review leaves the
  reviews that wait on you, moves to Done, and its row says merged or closed. It writes nothing in
  the run directory. A PR that reopens gets its review back where it was;
- for an open PR with commits after the reviewed head, records how many, which whooper-status
  gives the review as `new_commits` and its item's line as `3 new commits since review`. It starts
  no review: Rerun does, as before. When the PR's change at the new head is the one the review read,
  as after a rebase that changed no code, it carries the review forward to that head instead
  ([No-op rebases](#no-op-rebases)), with the outcome `rebased`. When the change differs and
  the newest review you posted of the PR is a comment, it puts a follow-up of the new head on the
  recheck list ([Follow-up reviews](#follow-up-reviews)); else, when you have
  not posted or removed the PR's newest review, nor parked the PR, a re-review of the new head
  ([Re-reviews](#re-reviews)). Either way it saves what the new commits change of the review
  ([What new commits change](#what-new-commits-change));
- saves each PR it read's description, with its images, labels, branches, reviewers, and CI checks
  in its newest review's run folder ([PR details](#pr-details)). The description and the rest come
  from the same reads, but listing a PR's checks takes GitHub about 0.4 seconds, so the checks'
  lists come from reads of their own, 8 PRs each, only for PRs whose head or checks' overall state
  changed since the list saved, or whose checks still run. A PR whose checks' list couldn't be read
  keeps the `pr-details.json` it had;
- reads again the stack of each open PR it read that is in a stack, and reads the stack of up to 10
  more whose newest review has none, and saves it in the newest review's `stack.json` ([A review's
  stack](#a-reviews-stack)).

It leaves alone a review that is still running or that whooper-submit posted. It reads GitHub with
your gh login and changes nothing there. It prints what it saved in `<state>/sync/last.json`:
`started_at` and `ended_at`; `result`, `done`, `partial` when some PRs could not be read, or
`failed` when none could, as when gh is signed out or GitHub's rate limit is used up, which also
exits 1 with the reason; `message`, such as `82 merged, 2 closed, 1 with new commits`,
with `, 1 follow-up queued` and `, 2 re-reviews queued` after it when it queued them;
`asked`, how many PRs it asked about; `calls`, its GitHub reads; `counts` per outcome; `rate_limit`,
GitHub's GraphQL limit after the last read, with the points the sync cost; `errors`; and `prs`, one
entry per PR with its `state`, `head_sha`, `reviewed_head`, `new_commits`, `outcome`
(`merged`, `closed`, `new_commits`, `rebased`, `open`, `error`, or `not_asked`), `code_change`, for a PR with
new commits, whether its change differs from the reviewed one (true), is the same (false), or git could
not tell (null), `follow_up_queued`, true when this sync put a follow-up of the PR on the recheck
list, `new_replies`, how many new replies the PR's threads of your posted comment have
([Follow-up reviews](#follow-up-reviews)), `rereview_queued`, true when it put a re-review there, and `error`; and `branches`, each PR's
`state`, `base_ref`, `head_ref`, and `fork` (its head branch is in a fork), by `owner/repo#123`, as
this sync read them, else as an earlier sync did, while the PR has a run, so a removed PR and one no
longer asked about keep theirs. A sync stops before its next read when the rate limit has fewer than
100 points left, and lists the PRs it did not read as errors.

`bin/whooper sync --run <run-id>` reads only that review's PR, now, with one small GraphQL read of
its state, head, and branches, as the page does when you open the review and when the page gets the
focus back a minute or more after its last check. It reads GitHub before it takes the sync lock, then
for that PR does what a sync does: marks the review, checks a rebase, queues a follow-up or a
re-review, saves `since.json`, and replaces the PR's entry and `branches` in `last.json`, whose other
PRs, counts, and message stay those of the last whole sync. It prints `{run_id, checked, why, entry}`: `checked` is
false, with `why`, for a review that is not its PR's newest in the lists, a merged PR's, or while a
sync or select holds the lock, which saves the PR itself; it fails when GitHub's read fails.

### What new commits change

When a PR's newest review has new commits after it that change the PR's code, a sync, or the page's
check of that PR, fetches the new head and the base branch into the repo's clone, under the clone's
flock, and saves `since.json` in the review's run folder: for each file the author's commits change,
by its path at the reviewed head, the line ranges they change or remove there (`lines`), the lines
they add code after (`inserts`), and whether the file is new (`added`), with `reviewed_head`, `head`,
the new `merge_base`, `base`, and when it worked this out (`at`). Only the author's own change counts:
when the PR's base moved, as after a rebase or a merge of the base branch, the reviewed change is
replayed onto the new merge base with `git merge-tree`, as for a follow-up's `follow-up.patch`, the
diff runs from that replay (`base` says `replayed`), and its line numbers are mapped back to the
reviewed head's, so lines the base branch brought or moved count for nothing. When the base did not
move, `base` says `same_base`. When the base edited some of the same lines, the replay keeps the
reviewed side of each conflict (`base` says `resolved`, and `resolved` names the files where that
happened), so in those files the base's edits of those lines count as the author's, and the page
says so; when even that replay fails, the diff runs from the reviewed head, with the base branch's
changes in it (`base_changes`). A rebase that changed no code saves none.

whooper-show gives `since_impact` while `since.json` is of the review's head and the PR's newest head:
`places`, `layers`, and `drafts`, each with every part's `ids` and the `changed` ones, `files`, how
many files the commits change, `base`, `resolved`, and `at`. A place changed when the commits change one of its
lines or add code between two of them (in a file the PR deletes, any change to the file); a layer
when they change any of its files; a draft comment, of findings.json's findings, the left-out
candidates you did not discard, and your added comments, when they change its line, or, for one on
the merge base's side, its file. For example, with places on lines 12–13 and 15–16 of `a.txt` and a
question on line 16, a new commit that edits line 16 changes the second place and the question, not
the first place. The page counts the drafts you include and leave out apart, as the drafts are now.

Every round starts with a sync, and `bin/whooper run` also syncs every `[sync] interval_minutes`
(5 by default; 0 turns these off) after the last sync or round started, also outside the
`[schedule]` hours and while paused, since a sync posts nothing. A sync of 25 PRs costs about 7 of
GitHub's 5,000 GraphQL points an hour, so syncs every 5 minutes cost about 84 an hour. It runs these
as `bin/whooper sync` processes of its own, which within the hours and while not paused start the
re-reviews and follow-ups syncs queued ([Queued reviews a sync you run starts](#queued-reviews-a-sync-you-run-starts)), and otherwise none, so it takes a `restart` request at once, stopping the sync, which saved nothing,
and the restarted whooper-run syncs again. A sync that fails logs a line and the round or loop goes
on. A sync holds the flock on `<state>/sync` while it runs, and whooper-select
holds it too, so two syncs never run at once, and a sync never queues a review while a round selects
its work. whooper-status gives `sync`: `last`, what the last sync saved without its `prs` and
`branches`, or null,
and `to_ask`, how many PRs a sync would ask about now. Each review also has `pr_state`, the PR's state as the last sync read it, or null.
Prompting Time runs it as the manifest's `sync` action; the page runs only `sync --run`, and Check
now's round syncs first ([Check now](#check-now)).

### Queued reviews a sync you run starts

A sync you run, `bin/whooper sync`, ends by starting the recheck list's items that
a round would start now, whatever the `[schedule]` hours: the re-reviews and follow-ups this sync or an
earlier one queued for new commits, and the rest, such as failed reviews' retries. It selects them as
a round's select does, without a poll, so the list's holds stay: no item of a PR you parked, none
that asks again for a review you removed, and none of a PR whose reviews failed 3 times at that head. For each it writes `<state>/start-now/<owner>-<repo>-<pr>.json`,
with the item's head, kind, and when you asked, then writes `<state>/run-now` and waits up to 3 seconds,
as Rerun does ([Reviews you ask for start now](#reviews-you-ask-for-start-now)). `bin/whooper round
--user` reviews the recheck list's items whose record says `retry` and those whose start-now file names
their head and kind while their record is missing or last started before you asked; the review's start
ends that ask, and select deletes the file with the item. A pause holds them until `whooper resume`; a
sync whose every read failed starts none, since their reviews would read GitHub too. Its output adds
`start`: `reviews`, each started item's `repo`, `pr`, `kind`, `head_sha`, and `start` (`started`,
`waits`, `settles` while it waits for its PR to settle ([Wait for a quiet PR](#wait-for-a-quiet-pr)),
`paused`, `stopped`, or `pending`), and `words`, such as `started 1 re-review`, `1 follow-up
queued until activity on the PR settles`, or `3 re-reviews queued (Whooper is paused)`, or null
when it started none; `last.json` leaves it out.

whooper-run's own syncs, within the `[schedule]` hours and while not paused, run `bin/whooper sync
--start-synced`, which starts only the re-reviews and follow-ups a sync queued, the same way, so new
commits wait for the next sync, not the next round; a failed review's retry and a review a cause held
back wait for a round, as before. Outside the hours or while paused they run `bin/whooper sync
--no-start`, so the reviews they queue wait for a round within the hours. whooper-run's log line for a
sync that started some ends with the start's `words`, such as `sync: 1 with new commits, 1 re-review
queued (2 GitHub reads); started 1 re-review`. `bin/whooper sync --run <run-id>`, the page's check as
a review opens, starts none. Check now runs a whole round ([Check now](#check-now)), whose select takes every list item the
holds allow, whatever the hours.

`bin/whooper start <run-id>` (or `--item <run-id>` for each of several), the page's Start now, does
the same for the item the recheck list holds for that review's PR, and prints how it starts, as Rerun
does: `started the re-review of owner/repo#12 at 0123456789ab`, or `queued …; Whooper is paused, and
whooper resume starts it`; it fails, saying why, when the list holds nothing for the PR or a hold keeps
the item back.

Each newest review in whooper-status has `next_review`, the re-review or follow-up the recheck list
holds for its PR at a newer head or of another kind until it starts, taken from the PR's entry in
`queued` ([Reviews that start soon](#reviews-that-start-soon)), so both say the same, or null: `kind` (`re-review` or
`follow-up`), `head_sha`, `start`, `ahead`, `starts_at`, `words`, and `can_start`. `start` is how it
starts: as a queued rerun's (`starting`, `waits` behind `ahead` others, `paused`, `stopped`) once you
asked it to start now, the running round's queue holds it, or the running round has yet to select
its work; `settles` at `starts_at` while it waits for its PR to settle ([Wait for a quiet
PR](#wait-for-a-quiet-pr)), which Start now skips; else `paused`, `stopped` while whooper-run isn't running, or `scheduled` at `starts_at`, the next
round. Its row's line ends with `words`, such as `re-review queued · starts at 10:00` or `re-review
queued · Whooper is paused`, and while `can_start` its row offers
Start now, as does the banner the review's header shows with the same words.

### Wait for a quiet PR

An author often pushes a fix and then answers your comments a minute later. So a re-review or
follow-up a sync queued starts only once its PR had no activity for `[sync] settle_minutes` (5 by
default; 0 never waits), and the one follow-up sees the push and the answers. The sync marks such
items with `"queued_by": "sync"`. Right before one would start, the round's look at GitHub, which
already reads whether the PR is open and what its base is, also reads the PR's newest activity: the
newest of the head commit's committer date, the last 5 comments of each of its newest 100 review
threads, its last 20 conversation comments, and the last edit of its description, leaving out yours
and those of bots (`[github] review_bots` and GitHub's Bot accounts). GitHub keeps no time a commit
was pushed (`Commit.pushedDate` is always null), so the committer date stands for it: a commit made
well before its push counts from when it was made, and only the activity after it holds the review
back. When the look finds a newer head than the item's, the item moves to that head first, so the
review covers the new commits too. A look that fails starts the review, as before.

While the PR's newest activity is less than `settle_minutes` old, the item stays on the recheck list
with `settles_at`, the Unix time it may start, the round goes on without it and logs `---
owner/repo#12 follow_up waits for activity on the PR to settle: starts after 15:47:00`, and later
rounds pass it over without a look until then. whooper-run looks at the list every second and, once a
`settles_at` passes, writes `<state>/run-now`, so a round of the reviews that wait to start, or the
running round, takes the item and looks at GitHub again: activity in the meantime sets a later
`settles_at`, and the review starts once the PR stayed quiet. For example, with the default 5
minutes, a commit at 3:40 PM and a reply at 3:42 PM start the follow-up at 3:47 PM; a second reply at
3:45 PM moves it to 3:50 PM.

The wait holds scheduled rounds, Check now's round, and the reviews a sync, yours or whooper-run's,
starts. It does
not hold what you ask for one review: Rerun and Review anyway, whose record says `retry`, and Start
now and a drag into the running round, whose start-now file says `"skips_settle": true`. The row
says `follow-up · PR active · starts after 3:47 PM`, and offers Start now.

### Stacks in the lists

whooper-reviews and whooper-status give each PR's newest review `stack`, and each queued request
too: where the PR sits in a stack of two or more PRs, or null. A stack is found as whooper request
finds one by branch: a PR's parent is the open PR whose head branch is its base branch, leaving out
PRs whose head is in a fork. Its PRs are those listed with the PR and the open PRs of each
`stack.json` the listed reviews saved ([A review's stack](#a-reviews-stack)), so a stack GitHub gave
whole keeps every PR, those Whooper never reviewed and those in the other list too: in a stack of 40
PRs of which Whooper reviewed 28, the review of the 23rd says `23 of 40`. `stack` is `id`, the bottom
PR's `owner/repo#123`; `position` and `size`, bottom first; `parent` and `children`, as
`owner/repo#123`; and `bottom_base_ref`, the branch the bottom PR merges into, such as `main`. A
listed PR's branches are those the last sync saved, else those in the stack a request read for the
review or the queued request; another PR's are the last sync's, else those of the newest
`stack.json` that has it. The stacks are of each list apart: Reviews' reviews with the queued
requests, and Past reviews' removed ones; without a `stack.json`, a PR the list leaves out, as one
never reviewed, splits its stack there. A stack linked only by its PRs' descriptions, as ghstack's,
shows in the lists only as far as their branches link it.

whooper-reviews also gives `stacks`: for `reviews` and `past`, each stack of that list by `id`, with
`prs`, its PRs bottom first, each `repo`, `pr`, the `title` and `draft` its `stack.json` saved
(null without one), and `github`, your own review of the PR on GitHub, or null; and `cut`, true when
a read that saved one of them stopped at 40 PRs. `github` is `state` (`approved`, `commented`, or
`changes_requested`), `commit`, the head your review read, `head_moved`, whether the PR's head moved
past it since, and `new_commits`, how many commits came after it by the last sync, or null. Whooper
takes the newest of what it knows: the reviews you posted with whooper submit, the reviewers in the
`pr-details.json` that reviews and syncs read, and the reviews in the newest `stack.json`; a read
that no longer finds yours, as after GitHub dismissed it, makes it null. Beside them,
`stack_reviews` gives the newest review of each PR of those stacks that `reviews` leaves out, as one
from before `--since` that waits on no one, removed or not.

The page shows each stack as one block in each section, its rows at their places in the whole stack;
when one author wrote two or more of its rows there, its header says `by @alex` once and the rows
leave the author out. The stack's panel lists every PR of it: a PR Whooper reviewed opens its newest review, whatever
the span; its status is your GitHub review when you have one, such as `Approved` or `Approved · 2 new
commits since`, else its section's; and only a PR neither Whooper nor you reviewed says `Not
reviewed`, with Request review.

### A review's stack

whooper-review saves the whole stack of the PR it reviews as `stack.json` in the run folder, as it
saves the PR's details, and the walkthrough draws it as a stack map. It reads the stack from GitHub as
whooper request does ([Request a review](#request-a-review)): the open PRs below the PR, each one's
head branch the base branch of the one above, down to the trunk, and the open PRs built on it, up to
the tip, at most 40 PRs in all. `stack.json` holds `prs`, bottom first, the PRs below the PR, the
PR, and those built on it, children by number, each with `pr`, `title`, `state` (`open`, `merged`,
or `closed`), `draft`, `base_ref`, `head_ref`, `head_sha`, and `reviews`, each reviewer's newest
review as `login`, `state` in lowercase, and `commit`, the head it read, leaving out a pending one;
`cut`, true when the read stopped at
40 PRs; and `fetched_at`. A PR on another branch of the stack, built on a PR below this one but not on
this one, is left out. A PR in no stack saves a stack of one, and the prompt names `stack.json` only
for a stack of two or more, for the overview's `stack_labels`. When the read fails, the review goes on
without `stack.json` and says why on its error output. Each sync reads the stack again for each open
PR it reads whose `stack.json` holds two or more PRs or that the lists' PRs put in a stack ([Stacks
in the lists](#stacks-in-the-lists)), one read per stack, as one read finds each PR of the stack.
Then it reads the stack of each open PR whose newest review has no `stack.json`, as a review from
before Whooper saved stacks, at most 10 reads a sync, so the next syncs read the rest. A PR alone at
its review gets no new read when a PR the lists don't show is built on it later.

For a stack of two or more, the review also fetches the other PRs' heads into Whooper's clone, as the
`refs/whooper/ask/pr-<n>` refs `whooper ask-read pr` fetches into, and its prompt ends with "The
stack": each PR with its title, head commit, and state, and the commands that read them,
`ask-read git`, quick since each head is in the clone, and `ask-read pr`, a read-only checkout of
every file, at most 10 a review. Before the run keeps a finding that something is missing or left
for later, it searches the PRs built on this one: when one adds it, the finding goes in `dropped`
with a reason naming that PR and file, such as "#4812 adds it in `src/routes.py`", and otherwise
its draft says "None of the 3 later PRs in the stack (#4812 to #4820) add it.", naming the first
and last of a run of PRs rather than each, and another PR only when it matters. It reads the
PRs below for context, and `log.md` lists each PR it searched and what it found. A fetch that fails
leaves the review going; the prompt then says `ask-read pr` fetches each head.

## PR details

```sh
bin/whooper details <run-id>   # reads the review's PR from GitHub now, for the PR tab; posts nothing
```

whooper-details reads, with one GraphQL read (`gh api graphql`) with your gh login, the review's
PR's description, labels, base and head branches, reviewers (each one's latest review and the head it
read, leaving out your own pending one) and requested reviewers, and the CI checks on its head commit: each check
run or commit status in GitHub's status rollup, at most 100, with its name, its workflow, its state
(`passed`, `failed`, `pending` until a check run completes, or `skipped` for a skipped, neutral, or
stale one), its link, and for a failed one how it failed when that isn't a plain failure, such as
`timed out`, its output's title, and its summary, cut at 2,000 characters. It saves them in the run
folder as `pr-details.json`, with when it read them, and prints them. When the read fails, it says
why, exits 1, and keeps what it saved before. whooper-review saves the same as it fetches the PR's
conversation, and goes on without them when the read fails; each sync saves them again for the
newest review of each PR it reads. Prompting Time runs it as the manifest's `details` action, for
the PR tab's Refresh, and when the page opens a review whose run folder has no `pr-details.json`,
once a page load, so its description shows its images within seconds; the description says
`Loading images…` meanwhile. A Prompting Time that started Whooper before this action existed needs a
restart of Prompting Time to offer it.

## Act on several reviews

`bin/whooper park`, `done`, `remove`, `unqueue`, `stop`, `start`, and `rerun` take `--item <ref>` more
than once, each ref a run ID or `owner/repo#12`, with `--undo` for park, done, and remove, and act on
each in turn, by each one's own rules: remove still refuses a review
that is still running, and rerun reads each PR's head with gh. Each run named twice counts once. One
run prints its line, as the run ID alone does; several print JSON, each run's line as `result` or why
it refused as `error`, and exit 0, since the results say which refused:

```json
{"format": 1, "results": [
  {"item": "20310727T010246Z-12", "result": "removed example-org/example-repo#12 from the list at abc1234; its files stay, and bin/whooper remove 20310727T010246Z-12 --undo puts it back"},
  {"item": "20310727T020000Z-14", "error": "whooper-remove: the review is still running; remove it once it ends"}
]}
```

Whooper's page acts on the reviews you select this way, with one call for all of them.

## Whooper in Prompting Time

Prompting Time reads `prompting-time-plugin.json`, which fits `schemas/prompting-time-plugin.json`:
Whooper's name and version, the command it starts (`bin/whooper run`), the programs it checks for
first (`gh`, the CLI of each AI a job runs on, which `settings get` prints as `runs_on`, and, with
`[slack]`, slackdump and sqlite3, which it prints as `programs`), the page,
the settings schema (`schemas/settings.json`), the groups whooper-status's status format 2 puts
its items in and the actions their rows offer ([See reviews](#see-reviews)), and the commands it runs
as actions. An action with `confirm: true` waits for the user's yes in Prompting Time; the actions
that post to GitHub have it, `submit`, `post-review`, `edit-review-message`, `comment-on-pr`,
`approve-review`, and `withdraw-approval`, and so does `answer-approval`. Every agent Whooper starts, on this Mac or a
provider, runs with `EEVEE_CHAT_AGENT` set: an Ask conversation's to its chat's id, and a review's,
fix agent's, swarm agent's, capture's, or other ask's to its job, such as `review:<run-id>` or
`fix:<run-id>/<n>`. The commands it runs inherit it, so it can run these actions' `--print` but not
the run that posts or answers: that exits 1 with the reason, so no agent can confirm them itself.

Each action's `timeout_seconds` says how long Prompting Time lets it run before it kills the action's
process group: 120 for the actions that read or write only Whooper's files, 300 to 600 for those that
call GitHub or stop reviews, and 5400 for `ask`, `explain-code`, and `request`, which run an agent for
up to `[ask] timeout_minutes`, at most 60. Those agents run in sessions of their own, which Prompting
Time's kill misses, so Whooper stops each itself first. `check` declares 1800: it returns once its
round started its reviews, and a kill leaves the round, whooper-run's, going. `rewrite-places` and
`explain` declare none and get Prompting Time's 6 hours: a batch of `--item`s runs a wave of up to
`[review] local_parallel` agents after another. The tests check the manifest against the schema and the
checkout, and that each action declares a limit or is one of those two.

### Whooper's page

`page/` is the page Prompting Time shows for Whooper and for one of its reviews or blockers. While
it shows, Prompting Time folds its own sidebar to a rail, so the page draws its own: Whooper's name
and agent row, such as `Paused` or `Running · next poll 3:45 PM`, then five tabs, each at its route.
Reviews, at `/`, which Prompting Time opens when you click Whooper's name, lists the newest review of
each pull request that started today, from whooper-reviews ([See reviews](#see-reviews)), in one section
per group status format 2 puts them in, in this order: Ready to approve, Needs a look, and Review failed,
which wait on you, then Not reviewed, Reviewing, Waiting, Parked, and Done, each newest first, under a line that counts them
all, such as `73 reviews from today`, with a search by title, repo, PR number, or author. A group with
no review has no section. A menu beside the search widens both lists to the last 7 days, the last 30
days, or all time. Older reviews that still wait on you fold to one line that counts them, such as `3
reviews from today · 82 older ones still wait on you`, and Show them lists them too, in their sections,
each with the day it ran. A section's header has the group's dot, name, and count, such as `Needs a look
· 12`, which a click folds to that line and another unfolds; a checkbox that selects all of its reviews,
those past the rows shown too; a link with the section's most useful action, which runs on all of its
reviews it fits and asks first, with how many, such as `Rerun 4 reviews?`, when that is more than one:
`Rerun all 4` on Review failed, `Review anyway all 2` on Not reviewed, `Park all 3` on Reviewing and on Waiting, `Remove all 64 from the list`
on Parked and Done, and none on Ready to approve and Needs a look; and a ⋯ menu with each other action that fits at
least one of them, which runs on all it fits, such as `Remove 2 of 3 from the list`. Each section shows
10 rows, then Show 50 more, which shows the next 50, or as many as are left, such as `Show 4 more`, each
time until all show, and Show all while more than 50 are left. Its tab counts every review waiting on
you, however old, and its header says the same. Each row opens its review, and its ⋯ menu opens it,
selects it, parks it or unparks it, removes it from the list, with Undo, or reruns it, or for a Not
reviewed review, whose line is the agent's reason, reviews it anyway, which starts a full review and says
`Started a full review of “…”` or `Queued 2 full reviews; they start as slots free.`. A rerun says the
same way `Started 2 reruns.`, `Queued 2 reruns; they start as slots free.`, or, while Whooper is
paused, `Queued a rerun of “…”; Whooper is paused, and Resume starts it.`, and the review's header
says `Starting a rerun…` and then the same. Opening a Not reviewed
review shows why the agent skipped it and a Review anyway button, not an empty walkthrough. Under the
search, Request a review opens, on a click, a box where you type PR or stack links, `owner/repo#123`, `#123`, or
a description, such as `the ledger rows stack by jamie`; Enter or Find runs whooper request
([Request a review](#request-a-review)), and the box says `Finding the stack…` at once, then lists what
it found in stack order, bottom first, each with a checkbox, its place, such as `2 of 4`, its title,
and its repo and number, author, state, and notes, such as `reviewed at this head`, its box checked as
whooper request selects and disabled, with why, for one it can't queue, such as a merged PR. `Queue 3
reviews` queues the checked ones, which whooper request asks whooper-run to start now, so it is the
one button. Review again after new commits, beside it and checked at first, queues them with
`--rereview`, so a sync reviews each again once new commits change its code; unchecked, each review
runs once. A stack panel's request for a PR Whooper never reviewed asks for re-reviews too. The box closes and its line says `Started 3 reviews.` or `Queued 3 reviews; they start as
slots free.`, and each queued PR shows in Reviewing, as `Review starting… · 2 of 4 in stack`, or
`Review queued · 1 ahead`, a row that opens the PR on GitHub until its
review starts. Escape or Cancel closes the box, and why anything failed shows as
`Failed:` in red. Past
reviews, at `/past`, lists the reviews of the same span that you removed, which a row's ⋯ menu or the
section's link, such as `Restore all 5 to the list`, restores. Both tabs have one row per pull request,
its newest review, so the counts, `3 of 7`, and select-all count pull requests: an earlier review of a
pull request, such as an attempt that failed before a newer one succeeded, is no row, and opens from
the newer review's version menu, `Review 2 · 426396c · 11:36 AM ▾`. Causes, at `/causes`, lists each cause
that stops every review with the reviews it holds back, then Whooper's rounds per day over the last
15 days, from whooper-status's `rounds_by_day`: a bar per day, stacked by how its rounds ended, red
for a poll that failed, orange for a round interrupted, gray for one done, and an outline for one
skipped while paused, under a legend that names each color with its total. A click on a bar, or
Enter on the bar j and k move to once the strip has the focus, shows that day's counts in a line
below; an older Whooper's status, without `rounds_by_day`, shows no chart. Processes, at `/processes`, lists what
is stuck, the Whooper processes that run, and what stopped reviews left behind, with how much is stuck
on its tab (see below). In Reviews and Past reviews, j and k select
the next and previous row shown, from one section to the next, past a folded one, and around the
ends, as they step through a walkthrough, and Enter opens it; Escape closes any open menu. To act on
several reviews at once, in one section or several, a click on the checkbox at the start of each row
selects its review without opening it, x selects the selected row's, Shift and a click selects every row
of its section from the last one you selected there, a row's ⋯ menu has Select, a section's checkbox
selects all of its reviews, ⌘A selects every row shown, and Escape clears them. Only a review that some
action fits has a checkbox. The line above the sections then
says how many are selected and in how many sections, such as `7 selected in 3 sections`, and offers each
action that fits at least one of them, with how many it fits, such as `Rerun 5 of 7`. An action, from
that line or a section's link or menu, runs with one call for all the reviews it fits
([Act on several reviews](#act-on-several-reviews)), and says what it did and which it left alone and
why, such as `Removed 8 reviews from the list. Left “…” alone: still running.`; Remove on more than
one asks first, with how many. Park and Remove offer Undo. What an action did, with its Undo, and why
any of it failed show under the line, and stay at the top with it while the list scrolls, so they show
wherever in the list you acted. The reviews an action worked on leave the selection, and those whose
call failed, or that it left alone, stay selected, the failed ones beside why. While a review shows,
the tabs fold to a narrow rail, as Prompting
Time's All work folds while a plugin shows: » and "Whooper · 2 waiting on you", or only "Whooper"
when nothing waits on you, turned 90°, so only the walkthrough's own navigator stays beside the
review. A click on the rail unfolds the tabs with the review still open, « at their top folds them
again, and Back to the list, like any list, shows them; each review opens with them folded. Settings, at `/settings`, edits the settings `schemas/settings.json`
describes, drawn with the settings-form logic `solid-ditto` exports for Prompting Time's own
form, read with the `get-settings` action and saved with `save-settings`, the same two Prompting
Time's settings form runs, so both edit the same lines of `config.toml` and Prompting
Time's check for each AI's CLI follows the saved AI settings. Each field says why its value would be
refused as you type: what the schema says, start and end as 24-hour times with the end after the
start, at least one day, and a value for a setting the config has, since whooper-settings can't take
one out. Save sends only the changed settings, shows whooper-settings' reason when it refuses them,
and then says when the change applies ([Change settings](#change-settings)). Each tab's header has
when the last sync ran, such as `Synced 3 min ago`, Pause or Resume, and Check now, which says
each step of the round as it goes, `Checking GitHub…` to `Starting reviews…`, and then what the
round started, such as `2 reviews started, 1 queued until its PR settles`, or `Failed:` and why
([Check now](#check-now)); Start and Stop stay in Prompting Time, which runs `bin/whooper run`. A review Prompting Time opens marks the tab whose list holds it. A review shows Back
to the list, which keeps the list's search and folded sections, then its header, with its versions, then the PR's
title as the review's heading, which stays in view while the walkthrough or the Diff scrolls, with the PR as
`owner/repo#123`, which a click opens on GitHub in your browser (Prompting Time opens it, since the manifest's
`page.open_urls` lists `https://github.com`; the page's frame can open no link itself), its author, and its size beside it; Park, which also stops a review
that runs, and Undo, Remove and Restore, Rerun review, and a banner for new commits since the
review, which says what they change of it once Whooper worked that out ([What new commits
change](#what-new-commits-change)): "The new commits change the lines of 1 of 3 included comments.",
or "None of your drafts' lines or places changed · this review likely still applies.", each count a
link to the next comment it counts, with Rerun review, and "checked just now" after the page's own
check of the PR's head, which it runs as the review opens and when the page gets the focus back a
minute or more after the last; then the review's diff with Whooper's findings as draft comments under their lines, Include
in review, Edit, Discard, and one bar that submits the review. Each card says whether its comment is
included and, when Whooper left it out, why: "left out: line isn't in the PR's diff". The submit bar
and the walkthrough's decision bar count both, as "1 included · 2 left out". To ask about a comment,
select its text: the Ask panel quotes it with the comment's file and line. The Ask panel has two
tabs, Ask and PR, and opens on the one you chose last while the page stays loaded; A opens Ask. The
PR tab shows when Whooper read the PR, with Refresh ([PR details](#pr-details)); its branches,
labels, and reviewers; its CI checks, failed first, each with its state in words, red for failed and
green for passed, a link that opens it on GitHub, and under a failed one how it failed; and its
description as Markdown, or with Show raw as the exact text. A question you leave
keeps running, and coming back to the review shows it: the Ask panel opens on the conversation whose
newest question has no answer, with "Asking…" (and "still working" once it has run 10 seconds) until
the answer comes, under the answer so far as a Claude ask writes it, or "Interrupted: the answer didn't
finish." in red, or "Failed:" and why, under what the answer got to, with Retry, which asks the same
question again in place. When the diff can't
show the saved patch, or part of it, it says `Couldn't show the diff:` and why, such as which file's
lines it could not read, above the patch as Whooper saved it, in place of a blank diff. Above a
TypeScript, JavaScript, or Go file's code, in the Diff, a layer of the walkthrough, or a place to look,
an outline lists its regions, which the page finds from the highlighter's scopes: the imports, types,
constants, functions, classes, and tests the shown lines hold, each a click away, with "N short
functions" behind one button. A thin line separates the regions in the code. A new file's imports and
type declarations of 3 lines or more, and a changed file's that the change doesn't touch, fold to
their first line ("▸ 6 more lines · Imports"), unless they hold a draft comment or a place's lines;
a click on that line or the region's name opens it, and ⌘F opens a fold that holds a match. The three
functions the file defines and its code names most each take a color, listed with its name above the
code, which their definition's line numbers, their uses' line numbers, and every underlined name
share. A click on the name of any function the file defines lists where it is defined and used, as
links to those lines, and tints them; Esc clears it. Submit review
on an approval of a run Whooper judges not safe to approve (whooper-show's `safe_to_approve`, which
matches whooper-submit's exit 11) asks first, before Prompting Time's confirmation, whose only way
past a refusal is Close: "Whooper flagged a question on this PR: <its title>", with Approve anyway and
Post as comment in place of Submit review until the choice changes. Approve anyway submits with `--approve-anyway`, and Prompting Time confirms that
submit; Post as comment makes the review a comment with whooper-draft and submits it. When
whooper-submit still refuses an approval with exit 11, as when the drafts changed outside the page,
the bar asks the same. When posting would notify someone the review @-mentions (exit 12), the bar
says "Posting would notify these people or teams on GitHub:", lists each handle with where it is,
says that putting one that isn't a person or team in backticks keeps GitHub from notifying anyone,
and offers Post anyway, which submits again with `--allow-mentions`; Prompting Time confirms that
submit too. The page tells the refusals apart by the exit code Prompting Time passes back. When an included comment sits on a line
outside the PR's diff (exit 14), no flag helps: the bar says "Some included comments sit on lines
outside this PR's change. Leave them out or make the point in the review's message." and names each
such comment as whooper-submit does. On a PR you wrote, the bars offer Comment and no Approve, since
GitHub refuses an approval of your own pull request, and drafts that approve, as a safe run's start,
become a comment with whooper-draft as you press Submit review. After you press an action button (Park,
Remove, Rerun review, Pause, Resume, Submit review, the refusal buttons, or Ask), the page disables
the action buttons until 600 ms after the action's reply, and 600 ms more when Prompting Time opens
another item in that time, so a second click can't act on the item Prompting Time moved on to.
While Ask waits for Whooper's agent, which can take a long time, no button is disabled but that
Ask's own, so another Ask can run beside it; the 600 ms hold of the action buttons starts at its
reply. An Ask button is enabled whenever its question isn't blank. Check now, whose round takes a minute or
more to start its reviews, disables only its own button while its call runs. A
review that runs, waits, or failed shows why instead, with whooper-review's reason, the answers to
earlier questions, and Ask why. Ask why asks in the review's newest Ask conversation, or starts one
([Ask conversations](#ask-conversations)), which the screen draws as the Ask panel does, so its
answers stay, and Stop and what its agent asks about work there; its form waits until the turn
ends or waits on you.

A finished review that wrote an overview opens on its walkthrough instead, and the header's
Walkthrough | Diff | Steps switches to the diff above, or to how the review ran
([A review's steps and their logs](#a-reviews-steps-and-their-logs)). The verdict banner comes first, green when the run
is safe to approve, orange when it needs a look, red on a failed or waiting review's screen, then
"Changes since you last looked", one folded line with the commits since the review, which × hides
for that version of the pull request, with Undo. Under it, the same line on what they change as the
banner's, which also counts places and layers, such as "The new commits change 2 of 4 places, the
lines of 3 of 5 included comments, and files in 1 of 2 layers.": a place's count selects the next
place it counts in Places to look, a layer's unfolds the layer, and a draft's selects the place it
sits at and focuses its card, each from the Diff too. Each place and draft comment whose lines changed
says "changed since review". The walkthrough then reads top to bottom: About this PR
([Explain a PR in plain words](#explain-a-pr-in-plain-words)), open; for a
follow-up, Your comments ([Follow-up reviews](#follow-up-reviews)); the PR's description; when the overview says them, "Undo" (easy, moderate, or hard, and why) and "Can
break"; for a PR in a stack, the stack map, each PR of `stack.json` as a box with its number and
label, the PRs below in plain boxes, this PR with a heavy border and "This PR", and the PRs above
dashed and grey, in one column per area when the overview gives each PR an area and otherwise in one
chain, with GitHub's titles cut short where the overview has no label, where a click opens that PR's
review in the list or else the PR on GitHub; the
places to look, at the code's width, a list of the places beside
the selected one, the first until j and k or a click select another (the list stacks above it in a
narrow window): a short paragraph on what that part of the system is and what the PR changes
there, then "What could go wrong:" and "What to check:", or an older review's reason; evidence; its
lines with the 3 around them and Open in Diff; its draft comments with their actions; its suggested
comment, while no draft comment sits on its lines and you haven't dismissed it, with Add as draft,
which makes it a draft comment there, and Dismiss; Comment here, which adds a draft comment on its
last line, at a place with none; and Next;
then the draft comments at no place to look; the calls before and after; what Whooper checked and
didn't, each gap with "To check:" and the step that would check it, and the files that usually
change with these; then the change layer by layer, each folded once you mark it read. A file may
show in several layers; the section's title counts each file once, as "2 files in 3 layers", and a
draft comment, a call's line, or a place's reason shows once, in the first layer that shows its line,
or for a reason, the layer whose mark you clicked. When Whooper
left out or trimmed part of the overview, one quiet line under the verdict says so, such as
"Whooper trimmed 1 place: its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the
walkthrough shows 82–88.", and a click lists each part with why; a second such line names each
left-out candidate Whooper skipped. A candidate the review left out shows as a draft comment that
starts left out, where the others show: under its line, at its place to look, among the draft comments
at no place, and in ⌘F. Its header says "left out by Whooper" where the user's own leaving out says
"left out", and it has Include and Discard. Until you include or leave it out, it shows whole: its
title, a quiet line saying "Left out by Whooper: <reason>", and its comment as it would post, cut to
about its first 3 lines with Show all when it runs past 12. The
counts add "N left out by Whooper", such as "1 included · 0 left out · 3 left out by Whooper".
In a review with several sessions of its agent ([Several sessions of the agent](#several-sessions-of-the-agent)),
each draft comment's header says which sessions found it, "found by both" or "found by 1 of 2", and
"disputed" when another session left it out at its place; a disputed comment still included says
under the header why that session left it out and what the check found, and one the check found
doesn't hold starts left out with that as its reason. Under the verdict, one line says whose
walkthrough and examples show, such as "Walkthrough and examples from session 1 of 2, picked as it
said look first.", with a button per session that shows that session's own About this PR, places,
layers, and examples in their place; the comments stay the merged ones. A failed session says why on
a line of its own.
Including one that is not a nit makes the run not safe to approve, as a finding of its label would. A finished review whose overview
Whooper dropped whole opens on its diff with a line saying so and why. The decision
waits as Decide… in the corner until you click it or reach the end, and offers Comment or Approve,
the review's message, and Submit review, with the same refusals as the diff's bar. In both bars the
message saves with whooper-draft when its box loses focus, and Submit review saves it first, so
Prompting Time's confirmation shows it: an approval with no comments may say only `lgtm`, and a
comment review with no comments posts its message alone. A comment review with neither can't be
submitted, and the decision bar says why: "Add a comment or a message to submit a comment review".
A review you submit, from either bar, Approve anyway, or Post as comment, goes back to the list as
soon as you confirm it and whooper-submit claims it, about a second later, once its checks and reads
pass, as Back to the list does: the list keeps its scroll, folds, span, and checked rows, the focus
goes to the row after the submitted one, its row says "Sending…" and offers no actions, the list's
line says "Posting approval for example-org/widgets#4187…" or "Posting review for …", then
"Approved example-org/widgets#4187." or "Posted review for …", and the other buttons work again while
it posts. When posting fails after that, the review opens again where you left it, with why in its
decision bar, its drafts and the choice to commit fixes as they were, if you are still on that
list; otherwise the list's line says "Failed:" in red and why, and the row is back as it was. A
review refused or cancelled before the claim stays on the review with the reason there. Prompting
Time's confirmation stays open until whooper-submit ends, so the page goes back behind it.
The header's Views menu turns
each extra view off or on: how the changed code connects, changes no test would catch, and example
inputs before and after each show a summary where its question comes up and open in full in the
walkthrough's place. The page remembers what you last opened, hid, marked read, and turned off only
while Prompting Time keeps it loaded: its sandbox gives it no localStorage.

It is a Solid 2.0 app built on Ditto, Prompting Time's shared UI library,
`solid-ditto`. Prompting Time shows it in an iframe sandboxed to scripts only, so the page reaches nothing but its host, through page protocol 2
in `page/src/protocol.ts`: it says `ready`, Prompting Time sends `open` with the route the user
opened, `/`, or the route of an item or blocker, `/reviews/<run-id>` or `/causes/<cause-id>` ([See
reviews](#see-reviews)); `/past`, `/causes`, and `/settings` the page opens itself. The page reads and changes everything with `call`s of the manifest's
actions, such as `status`, `show-review`, `draft`, `ask`, `park`, `retry`, `get-settings`,
`save-settings`, and `submit`, which
Prompting Time confirms before `whooper-submit` posts. When files in the state folder change,
Prompting Time sends `changed` with their paths, and the page reads the status again, and the open
review when one of its run's files changed: only its drafts when `drafts.json` alone did, which
keeps the diff as it is. It reads nothing again for files no view shows, which running reviews
rewrite several times a second: a run's logs, `transcript.json`, `log.md`, `prompt.md`, `tmp/`, and
the `head/` and `base/` checkouts, an ask's prompt and transcript, a review lock's `work/`, and
Whooper's own logs. A re-read of the open review that arrives while the user types in a box that
holds text waits until the focus leaves the box, and a draft comment's editor keeps what the user
typed until they save or cancel, saying "Changed elsewhere" with Reload when the comment's text
changed meanwhile.

The page needs Node 22.12 or later. In `page/`:

```sh
npm ci          # exact versions from package-lock.json, as the registry stood on .npmrc's date
npm test        # the page's tests, against the fake host in page/src/fakeHost.ts
npm run dev     # http://localhost:5175/dev/ shows the page in a sandboxed iframe with the fake host
npm run build   # page/dist, which the repo does not track
npm run check:webkit  # the built page in WebKit as Prompting Time shows it; needs `npx playwright install webkit` once
```

`check:webkit` serves the page with Prompting Time's page policy to an iframe sandboxed to scripts
only, and checks that its diff still draws after the page's files change on disk while it is open,
as when Whooper is rebuilt, that a page that loaded while they changed says so and offers to
reload, and that in a 960-pixel window a long line scrolled sideways in the Diff stays scrolled once
the scroll ends and after the page reads the review again, as it does each time Prompting Time says
files changed, and the walkthrough keeps its code as drawn then too, and that typing in a draft
comment's editor keeps its text, caret, and focus while running reviews change their files and a
terminal adds comments on the same file. Run it after changing the page's build, how it draws
diffs, or how it reads the review again.

The fake host runs the page's calls on invented reviews and settings in `page/src/fixtures.ts` the
way Whooper's commands would, keeping saved settings in memory, and reaches no Whooper, GitHub, or
model; `/dev/` opens the Reviews tab, `/dev/?review=<run id>` a review, and `/dev/?route=<route>`
any route, such as `/past`, `/settings`, or `/causes/docker_unavailable`. `/dev/?reviews=many` lists 92
invented reviews instead of its own eight, today's in every section and 64 of them done, to see the
lists full; none of them opens.
The page installs `solid-ditto` 0.1.0 ([Ditto](https://github.com/mattliu-mygit/solid-ditto)) from
npm, and `package-lock.json` pins its sha512 and its dependencies', so `npm ci` refuses a different
build. Solid is a peer dependency, which the page supplies. Versions are exact and resolved as of
`.npmrc`'s `before` date, and no install script runs. The date normally sits at least a week before
a version is pinned; it was moved to just after `solid-ditto` 0.1.0 was published on 2026-12-10, so
any package may be that new.

### On Prompting Time's cloud instance

Prompting Time's cloud instance, a Linux x86_64 machine, installs the `linux-x86_64` archive and runs
`bin/whooper` as a Linux user of Whooper's own, with `HOME` a folder beside the install. It differs
from a Mac in these ways:

- **Config.** Whooper reads `~/.config/whooper/config.toml` in that `HOME`. A fresh install has
  none: Whooper runs on its defaults, and the first save in the Settings tab makes the file
  ([Change settings](#change-settings)). Until the settings give your GitHub login, no round polls
  and `status` says "Set your GitHub login in Settings". A config without `[slack]` lists only
  GitHub's review requests ([The Slack poll](#the-slack-poll)), and needs neither slackdump nor
  sqlite3, which the instance doesn't have.
- **GitHub.** `gh` reads the login from `GH_TOKEN` in Whooper's environment. Whooper's agents never
  get it ([GitHub access of agents](#github-access-of-agents)).
- **Folders.** What must survive stays in `$XDG_STATE_HOME/whooper`: run folders, approvals, chats,
  Devin's sessions, and the polls' records. What Whooper makes again goes in
  `$XDG_CACHE_HOME/whooper`: the repos' clones, the reviews' checkouts, the asks' checkouts, the Go
  build cache, saved values, and skills ([Caches](#caches)).
- **Reviews on the instance.** The instance has `claude`, `devin`, and `codex`, each signed in in
  Whooper's `HOME`. It has no Docker, so a repo's setup script that needs Docker stops reviews with
  "Docker isn't running"; no `go`, so a review links no changed Go code to its callers; and no
  Chrome, so change capture uses the repo's own browser.
- **Reviews on a provider.** eevee's CoreWeave provider reads its Forge API key from
  `WANDB_API_KEY`, else the macOS Keychain, which Linux has not. The manifest asks for the
  `forge_key` need: once you allow Whooper your Forge key in Prompting Time → Settings → Access,
  Prompting Time sets `WANDB_API_KEY` to the instance's Forge key in Whooper's environment; no
  agent, setup script, or step on the instance gets it ([GitHub access of
  agents](#github-access-of-agents)). A setup secret `from` `keychain` fails the same way, so use
  `env` or `file` there. eevee's dependency stores are in
  `$XDG_STATE_HOME/eevee`, which Whooper's user can't make, so each round's store sync says so and
  goes on.
- **Hosts.** Whooper reaches `github.com` and `api.github.com`, and `camo.githubusercontent.com`
  and `private-user-images.githubusercontent.com` for a description's images; each AI's host:
  `api.anthropic.com` (Claude), `server.codeium.com` (Devin), `api.openai.com` (Codex); and, for
  reviews on CoreWeave, `api.cwsandbox.com` and `api.wandb.ai`. A review on the instance also runs
  its repo's setup script, which reaches the hosts its packages come from.

### Releases

The repo tracks no build output. A release is the two archives `scripts/build-release [<tag>]`
builds, each HEAD's files plus `page/dist` and `bin/whooper`, with its `.sha256`:
`release/whooper-<version>.tar.gz` for a Mac, with `bin/whooper` for both Mac processors, and
`release/whooper-<version>-linux-x86_64.tar.gz` for Linux on x86_64, such as Prompting Time's cloud
instance, with `bin/whooper` built in Docker, in Rust's Debian trixie image for `linux/amd64`, the
Debian release of Prompting Time's server image, so it links against the glibc that image has. They
are attached to the GitHub release of the tag `v<version>`, `v` and the manifest's version; Prompting
Time installs the one for its machine, pinned by the tag and the checksum. GitHub Actions are off
for this repository, so releases are built on a Mac with Docker running, at the tagged commit,
after the tests pass:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
git tag v<version> && git push origin v<version>
scripts/build-release v<version>
gh release create v<version> --verify-tag --title "Whooper <version>" --generate-notes \
  release/whooper-<version>.tar.gz release/whooper-<version>.tar.gz.sha256 \
  release/whooper-<version>-linux-x86_64.tar.gz release/whooper-<version>-linux-x86_64.tar.gz.sha256
```

`page/package.json` may not install a local (`file:`) package. `.github/workflows/release.yml` does
the same steps if Actions are turned back on.

## What counts as work

`bin/whooper` applies the rules. `prompts/poll.md` is the only judgment, and it covers Slack
posts only. Only PRs in the configured GitHub orgs count. Each item is one PR and one kind:

- **first_review**: a GitHub review request names the user and the user has not reviewed the PR,
  or a post in the ask channel or a DM to the user asks the user for a review. A DM counts as
  mentioning the user. An ask that links a GitHub stack asks for each PR of it, and one that links a
  Slack message in the workspace asks for the PRs and stacks that message links
  ([The Slack poll](#the-slack-poll)). A post that does not mention the user
  counts only while it has no :eyes: and no one but bots and the PR author has reviewed the PR in
  the last 8 hours, and only while the user has not reviewed it. Such an untagged ask gets a full
  review whatever the PR's size, as any other item does.

- **follow_up**: whooper-sync found that the author changed the PR's code after the newest review
  the user posted was a comment ([Follow-up reviews](#follow-up-reviews)). Only the recheck list holds
  this kind.

Whooper does not re-check a PR the user already reviewed: a request by name after the user reviewed,
or an ask about such a PR, makes no work item. A follow-up or a re-review comes from the sync, not
the poll.

When whooper-review or whooper-submit finds that a PR's head moved since its review, it posts
nothing and puts the PR on the recheck list. The next round's whooper-select adds it to the work at
the new head, with the kind and source it had, so the new commits get a review even when only a
Slack ask brought the PR in, which a poll reads once. Unless the PR is merged or closed by then:
whooper-fetch looks up each listed PR its searches did not find, and whooper-select drops a merged or
closed one from the list, saying so on its error output, instead of reviewing it. No daily limit holds
a listed PR back, however many reviews it had today.
`bin/whooper rerun` puts a PR on the list too, and not even the failure limit holds that review back ([Rerun a review](#rerun-a-review)), and so
does `bin/whooper request --queue` ([Request a review](#request-a-review)). So does
whooper-round, for a review that waits for the next round after another review in the round stopped
at a cause that stops every review, unless the list holds the PR already. Once you remove a PR's
newest review, whooper-select takes the PR off the list and leaves it out of the work until a new
request for it comes in ([Remove a review](#remove-a-review)).

whooper-select lists the work in the order a round starts it: first what you asked for (`bin/whooper
request --queue`, Rerun, and Review anyway), each request's stack bottom first; then GitHub review
requests that name you; then the rest of the recheck list, such as new commits and failed reviews'
retries; then Slack asks. Within each group the order stays as the poll and the list gave it.

### Re-reviews

A review you have not posted goes stale when the author changes the code: when whooper-sync finds
that an open PR has new commits since its newest review, that the PR's own change at the new head
differs from the one that review read (the comparison of [No-op rebases](#no-op-rebases)), and that
you have not posted or removed that review, nor parked the PR, it puts the review's work item on the recheck
list at the new head, with the same kind and source, the PR's base branch now, and the reason "New
commits changed the code since this PR's last review, which you have not posted, so this run reviews
the PR again." Within the `[schedule]` hours and while not paused, whooper-run's own sync that queued
it starts it ([Queued reviews a sync you run starts](#queued-reviews-a-sync-you-run-starts)), and
otherwise the next round reviews it there, as for the rest of the list. A sync you run yourself,
`bin/whooper sync`, starts it now whatever the hours; the page's check as a review opens starts none. A rebase or a merge
of the base branch that changes no code gets none, nor does a posted review (a comment gets a
follow-up instead, an approval nothing), a merged or closed PR, a follow-up you did not post (the
next follow-up covers it), a review `whooper request` queued without `--rereview`
([Request a review](#request-a-review)), or a head that already has a record of that kind, listed or done. The
list keeps another item of the PR, such as a follow-up; a re-review of an older head gives way to
the new one. For example, Whooper reviews #12 at `abc1234` and you read it but don't post; the author
pushes `def5678`, which changes a line; the next sync logs `1 with new commits, 1 re-review queued`,
and the next round reviews `def5678`, or at once when you press Check now.

A re-review, and a follow-up too, reviews what changed since the PR's earlier review, not the whole
PR again (`src/rereview.rs`). The earlier review is the PR's newest run whose review finished with
findings that fit, or for a follow-up the review its diff starts at. Before the run starts, Whooper
saves `since.patch` in the run folder, what the author changed since that review's head, made as a
follow-up's `follow-up.patch` is ([Follow-up reviews](#follow-up-reviews)), which leaves out what a
moved base brought. `prompts/review-incremental.md` makes that change the agent's task, with the
whole PR in the worktrees as context: it reports findings on the lines the change adds or alters, and
on unchanged code whose behavior the change alters, such as a caller of a function whose result
changed. The approval and the overview still cover the whole PR at the head. Whooper reviews the
whole PR instead when there is no earlier review to build on, when the earlier review did not read the
whole diff (its agent declined the PR), when it read this same head, as a rerun of it, when the
reviewed head is gone from GitHub, when replaying the earlier change onto the moved base fails even
with the earlier head's side winning each conflict, and when you ask with `bin/whooper rerun --full`
(Review anyway). `run.json`'s `scope` says which, `{"incremental": true, "since_head": "<sha>",
"reason": null}`, with `resolved` as `follow-up.json` has it when the replay kept the earlier head's
side of conflicts with the base, or with `incremental` false and the reason, such as `"the reviewed head is gone"`, and the review page's header shows it: `Reviewed what
changed since abc1234`, or `Full review: the reviewed head is gone`. A replay, a review of local work,
and a reply check have no `scope`. For example, the re-review of `def5678` above reads only the line
the author changed since `abc1234`, and can still flag a caller of that line whose result changed.

### Follow-up reviews

After you post a review with comments and the author pushes fixes, GitHub no longer asks you for a
review, so no poll brings the PR back. A follow-up does: when whooper-sync finds that an open PR has
new commits since its newest review, that the newest review of the PR you posted with whooper-submit
is a comment, not an approval, and that the PR's own change at the new head differs from the one the
newest review read (the comparison of [No-op rebases](#no-op-rebases)), it puts a work item of kind
`follow_up` on the recheck list: at the new head, with `source` `follow_up` and `follow_up` naming
the posted review's run, the head you posted it on, and `since_head`, the head the PR's newest
review applies to, where the follow-up's diff starts. The newest review is the posted one, or a
follow-up of it you read but did not post. The next round reviews it, inside the `[schedule]` hours
and not while paused, as it does the rest of the list. A rebase
or a merge of the base branch that changes none of the PR's code gets no follow-up, nor does a PR
whose newest posted review is an approval, such as one you posted after the comment (the newest
decision counts: an approval you withdrew from Whooper is no approval, and one made from Whooper is
an approval; see [Change the decision](#change-the-decision)), a PR none of whose reviews you posted, a PR you parked, a merged or closed PR, or a
head that already has a follow-up's record, listed or done. The list keeps another item of the PR,
whose review comes anyway; a follow-up of an older head gives way to the new one. For example, you
comment on line 16 of #12 at head `abc1234`; the author pushes `def5678`, which changes that line;
the next sync logs `1 with new commits, 1 follow-up queued`, and the next round reviews `def5678` as
a follow-up. You read that follow-up but don't post it; the author pushes `0123abc`, which changes
line 3; the next round follows up on your line 16 comment again, at `0123abc`, and its diff holds
only line 3's change, since `def5678`.

Removing the posted review, your usual step once it is on GitHub, means done for now: whooper-sync
still reads the PR while the posted review is its newest, for 30 days after you posted it, by
`submit.json`'s time, and the next code change gets a follow-up, which shows in your lists as a new
review, not a removed one. For example, you post comments on #12 and remove the review; the author
pushes a fix; the next sync logs `1 with new commits, 1 follow-up queued`. Removing a newer review you
did not post, as a follow-up that waits or one you read, takes a listed follow-up off the list, and
syncs then leave the PR alone, as for any review you removed without posting it, until a new review
request.

Before its run starts, the follow-up's review saves `follow-up.json` in its run folder: every round
of your reviews of the PR, not only the newest ([Rounds](#rounds)), and each round's message and
comments, `r1-m`, `r1-c1`, `r1-c2`, ..., in the order you posted them, each with its file and line,
its link on GitHub, the replies in its thread, oldest first, and whether GitHub shows the thread
resolved or outdated, from the conversation it reads into `github.json`. When GitHub's conversation
lacks the posted review, the items come from `submit.json`'s comments alone, without links or
replies. It also saves `follow-up.patch`, what the
author changed since `since_head`, the head you commented on or the one a follow-up you did not post
read: `git diff` from that head to the new one when the PR's merge base did not move, and when it
moved, as after a rebase, the diff from that head's change replayed onto the new merge base (`git merge-tree`) to the new head, which leaves out what the base
brought. That head's change starts at the merge base the review of that head read its diff from, its
`run.json`'s `merge_base`, or `rebased.json`'s when a rebase carried the review there, so a stacked
PR restacked onto a parent PR whose commits were amended replays only its own change: the merge base
of the old head and the parent's new head is below the parent's old commits, whose replay onto their
amended versions would conflict. When the base's own commits edited some of the same lines as that
head's change, the replay conflicts there, and Whooper replays it again with that head's side winning
each conflict (`git merge-tree -X theirs`): the patch then leaves out what the base brought elsewhere,
but in the files where both edited the same lines it may show the base's edits as the author's.
`follow-up.json`'s `since` says `resolved`, its `resolved` names those `files` and the merge bases
the base moved between (`old_base`, `new_base`), `base-edits.patch` beside the patch holds the base's
own changes to those files between the two (`git diff <old_base> <new_base> -- <files>`), and the
prompt names the files and tells the agent to check a change there against `base-edits.patch` before
it calls the change the author's. When git cannot write `base-edits.patch`, the patch is the plain
diff, as below. For example, the author merges main, whose commit renamed
a variable on the same line the PR changed: the patch shows that rename as a change since the review,
and the prompt names the file. When even that replay fails, as when one side deleted a file the
other edited, the patch is the plain diff, which holds the base's changes too, and the prompt says
so. `prompts/review-follow-up.md` shows the agent each comment and reply as data
and asks it to judge, by the code at the new head and what it runs, not by a reply's or a commit's
word, whether each is `fixed`, with the file and line at the new head, `fixed_incorrectly`, a fix
that doesn't hold, `answered` in its thread or by an edit to the PR's body, quoting the reply or the
body, `answer_wrong`, an answer that
doesn't hold, or still `open`, in the overview's `follow_up`, with `problem`, what is still wrong,
for the two that don't hold. For each of those with a link on GitHub, it drafts a reply in its thread
in findings.json's `thread_replies` (`comment`, such as `r1-c2`, and `body`), whatever its round. It also reviews what
changed since `since_head` for new findings, as a re-review does ([Re-reviews](#re-reviews)), or the
whole PR again when one of the reasons there holds. Whooper leaves out an
entry of `follow_up` that does not fit `schemas/overview.json`, names no item of `follow-up.json`,
names one twice, or doesn't hold without a `problem`, and all of `follow_up` in a review that is no
follow-up; it skips a thread reply that does not fit, names no comment with a GitHub ID, or answers a
comment an earlier reply answers, and says why among the review's problems.

The walkthrough of a follow-up opens with Your comments, under the verdict and above the
description: `2 of 4 addressed · 1 doesn't hold`, the follow-up's summary, and each comment with its
status word in its color, Fixed or Answered (green), Fix doesn't hold or Answer doesn't hold (red),
Still open or Not checked for one the overview says nothing of (orange), Comment was wrong (no color), what it asked, the evidence,
what's still wrong for one that doesn't hold, a link to its thread on GitHub, and the reply drafted in
its thread. A thread reply starts included, with Leave out, Edit, and Discard; whooper draft takes its
ID, `reply-r1-c2`, as it takes a finding's, and `remove` discards it. Included, it counts against
approving unless its label is `nit`, and one with no label posts as an issue. whooper-submit names
each included reply in the request it fingerprints, as `replies` (`comment_id`, the comment's GitHub
ID, and `body`, with the `AI comment (vetted)` line), posts the review, then posts each reply with
`POST repos/<o>/<r>/pulls/<n>/comments/<comment_id>/replies`, and saves GitHub's answers in
`submit.json`'s `replies`. A comment review with no line comment and no message posts only its
replies, with `response` null; such a submit counts as no posted review, so the next follow-up still
checks the review you posted. When a reply fails, the replies after it are not posted, and
whooper-submit says which.

The agent may also find that a comment of yours was wrong itself, when you posted it, `doesnt_hold`,
with the evidence, such as ``"`parse` already trims the input (`src/parse.rs:40`)"``; only a comment
may be, not a review message. A comment that a later commit or an edit to the PR's body made stop
applying is `fixed` or `answered`, never `doesnt_hold`. For a `doesnt_hold` comment, Whooper drafts
a retraction in its thread, `retract-r1-c2`, its text `Retracting this: ` and the evidence, which
starts included; Your comments shows the comment as Comment was wrong, in the text's color, with
`Draft retraction in this thread, which resolves it`
under it, and it counts neither against approving nor among the items to address. The follow-up saves
each thread's GraphQL node ID with its comment (`thread_id` in `follow-up.json`, from the review
threads' `id` the run's GitHub read asks for). whooper-submit names it in the request's reply as
`resolve_thread`, posts the reply as written, after the `AI comment (vetted)` line, then resolves the
thread with GraphQL's `resolveReviewThread`. A resolve that fails after the reply posted is not
retried: whooper-submit fails with `posted the retraction of your round 1 comment c2, but resolving
its thread failed; resolve it on GitHub by hand`, and `submit.json`'s `unresolved` says why. A left-out
or discarded retraction posts nothing, and the thread stays open. A comment found wrong is settled
while nothing changes, so a later follow-up does not judge it again; it drafts the retraction again,
with the evidence of the follow-up that found it, until you submit a follow-up that drafted it,
whether you posted the retraction or left it out, or GitHub shows the thread resolved. It starts as
you left it in the PR's review before, unsubmitted, as carried drafts do: for example, when you leave
out `retract-r1-c2` in one follow-up, don't submit it, and the author pushes, the next follow-up's
`retract-r1-c2` starts left out, and one you discarded starts discarded; one you never touched starts
included.

Each round's message is checked too, when it says anything, as item `r<n>-m`, with its link on
GitHub and its replies: the comments in the PR's conversation
written after you posted the review, by anyone but you and but a bot, and `body_changed`, whether the
author edited the PR's body since the review read it. The prompt lists a round's message before its
comments. The agent judges it
with the same statuses, or `no_ask` for a message that asks nothing, such as thanks or a summary of
the line comments, which leaves it out of the counts. A message's design question counts as
`answered` only when someone answers that question, not when the author fixes the line comments. For
a message that doesn't hold or is still `open`, the agent drafts a reply with `comment` set to its
ID, such as `r2-m`. A review
message has no thread, so whooper-submit posts that reply as a comment in the PR's conversation with
`POST repos/<o>/<r>/issues/<n>/comments`, its body the `AI comment (vetted)` line, the message quoted,
and the reply; the request names it as `{"issue_comment": true, "body": ...}`. Your comments shows
it as Review message, with a link to the review. For example, your review of #12 asked
"Did you consider a batch route instead of the queue?" and left 3 line comments; the author fixed
the 3 and never answered; the follow-up says `3 of 4 addressed · review message still open`.

Its row in the lists says only how many items still wait on the author, every round's and the review
message among them, `follow-up · 2 of 4 open` (or `follow-up · all addressed`), so the line fits; Your
comments says which. Its notification, when
`[schedule] notify` names a script, is titled `Whooper followed up on <repo>#<pr>` and starts with
`Your comments: 2 of 4 addressed · 1 doesn't hold.` Other reviews show none of this. whooper-status
gives each review `follow_up`: null for a review that is no follow-up, else `addressed`, `total`,
`wrong`, `message_open`, true when the newest round's message is still open, which adds `· review
message still open` to the row, `earlier_open`, `[round, count]` pairs for the earlier rounds' items
still open or not checked, which add `· 2 from round 1 still open`, and `resolved_unfixed`, the items
GitHub shows resolved whose fix is missing or doesn't hold, which add `· 1 resolved on GitHub but not
fixed`, or `{}` while it runs or before its overview says; whooper-show gives `follow_up`, what
`follow-up.json` holds, or null, and `findings`' `thread_replies` as Whooper keeps them.

New replies queue a follow-up too, with no code change. For each open PR whose newest posted review
is a comment, each sync reads the PR's newest 100 review threads, newest 100 conversation comments,
and newest 100 reviews, 8 PRs a read, about 1 point of GitHub's rate limit a PR. A reply in any
thread you started, in any round, in a review that is no approval, or a comment in the PR's
conversation written after the first of your reviews with a message, by anyone but you (`[user] github_login`) and but a bot (a GitHub Bot account or a login
in `[github] review_bots`), that the PR's newest review has not seen
(not in its `github.json`, and written after it started), queues a follow-up at the PR's head with
`follow_up`'s `new_replies`, `reply_id`, the newest such reply's GitHub ID, and `reply_head`. Its
record is `<head>.r<reply_id>.follow_up.json`, so a further reply queues another follow-up at the
same head. Once the PR's newest follow-up judged your review's message to ask nothing (`no_ask`),
conversation comments alone queue none, since they have nothing to answer; replies in your threads
and code changes still do. The prompt of a follow-up lists your own conversation comments since the
review apart from the others', so its agent doesn't ask again what you already asked. The holds of
any follow-up apply: a parked PR, a later posted approval, a PR that is
not open, and the `[schedule]` hours; Check now, or a sync you run, starts it at once. A code
change and new replies at once queue one follow-up, which checks both. The sync's entry for the PR
says `new_replies`. For example, you post a comment on #12; alice replies "15 is the SLO"; the next
sync logs `nothing changed; 1 PR open, 1 follow-up queued`, and the follow-up judges whether her
answer holds.

A follow-up queued by replies alone, at the head the PR's newest review read, is a reply check: the
code is the code that review read, so it runs neither the setup script nor any step, in one session,
and its agent judges the items without reviewing the PR again or reporting findings. Its
`overview.json` starts from that review's walkthrough (without its `follow_up`, which the agent
writes), and its findings are that review's, with your drafts of them, while you haven't posted it,
or none once you have, since they're threads now. `follow_up`'s `since_run` names that review. A
follow-up whose PR's newest review a rebase carried to this head, or that has no walkthrough, is a
whole follow-up as before.

#### Rounds

A follow-up checks every round of your reviews of the PR, so a comment from an earlier round that no
one answered stays open after you post a newer review. A round is a review of yours on GitHub, posted
with Whooper or not, that is no approval and starts a thread or has a message, numbered from 1, the
oldest; a reply you post in a thread is none. An item an earlier follow-up found `fixed`,
`answered`, or `doesnt_hold`, or a message it found `no_ask`, is settled while nothing changed since:
no reply in its thread (or for a message, no comment in the conversation) after that follow-up
started, GitHub did not reopen its thread, and the PR did not change the comment's file, or the one that follow-up's evidence
named, since that follow-up's head (for a message, only a `fixed` one depends on the code). Whooper
finds that follow-up's judgment by the item's GitHub ID, so it carries over from a follow-up from
before rounds, which named items `c1` and `m`. The prompt lists a settled item in one line without
asking for a new judgment, and `follow-up.json` gives it `settled` and `earlier`, that judgment. Every
other item is checked again with evidence: one still open or whose fix or answer didn't hold, one no
follow-up checked, and one that something unsettled, with `why`, such as ``"`b.txt` changed since the
last check"``. A thread resolved on GitHub is no fix: an item resolved without one counts as `1
resolved on GitHub but not fixed`. Settled items count by the status that settled them. For example,
round 1 of #12 left 6 comments, and a follow-up found 3 fixed and 3 open; you post round 2 with 1
comment; the author pushes a change to round 2's file only; the next follow-up checks round 1's 3
open comments and round 2's comment, settles round 1's 3 fixed ones, and Your comments says `4 of 7
addressed · 3 from round 1 still open` when only round 2's comment is now fixed, which the row counts
as `3 of 7 open`.

Your comments lists the items still waiting on the author first (doesn't hold, still open, not
checked), then those this follow-up found addressed, the newest round first in each, with `Round 2 ·`
before each when there are several rounds and `Resolved on GitHub, but not fixed ·` where it holds,
and folds the settled items under `Settled earlier · 3`, each with when it was checked. A follow-up
from before rounds shows as it did.

When `since_head` is not the head you posted on, the prompt says that Whooper reviewed the PR
again there and you did not post that review, so what changed since is what is new, while it checks
each comment against the code at the new head.

### Drafts carried into the next review

When Whooper reviews a PR again, as a rerun, a recheck after new commits, a follow-up, or any later
review, the findings and your draft comments of its previous review come along, so a review that
reads only what changed ([Re-reviews](#re-reviews)) loses none of them, and you don't write yours
again. Before its run starts, whooper-review takes the PR's newest earlier review that reviewed it,
skipping one you removed and one that failed or whose agent declined the PR, and carries every
finding it drafted, the comments you added there (from a selection, an Ask answer, or a place's
suggested comment) or that it carried in itself, and the left-out candidates you included or edited.
That review carried in the one before it, so the search stops there. It stops at a review you
submitted too: those comments are on GitHub, where a follow-up checks them, and older drafts are from
before it. A replay with `--as-of` carries none.

`prompts/review-carried.md` lists each draft for the agent with its ID, where it was, whether you
included it, who wrote it, the head it was first written at when that is older than the earlier
review's (a draft carried through more than one review), and its text, and asks it to judge each
again in findings.json's
`carried`, one entry per draft: `still_applies`, with the draft's `path`, `side`, and `line` in the
new diff; `check_nearby`, the same with a `note` such as `lines 40–48 changed`; `fixed`, with a
`reason` such as `Fixed in a1b2c3d: the nil check was added`, or `Answered in the PR's body: ...`
for a question the body now answers; or `doesnt_hold`, the point was wrong when it was written, at
the head it was written at, with the evidence as its `reason`, such as ``"`parse` already trims the
input (`src/parse.rs:40`)"``. A draft that a commit or an edit to the PR's body made stop applying
since it was written is `fixed`, never `doesnt_hold`.
It must not report a point a draft already makes; one of its own that turns out the same goes in `dropped` with the reason `the user already
says this`. The agent never writes a draft's text: when the run ends, Whooper reads your drafts in
the earlier review again, with any change you made while the run worked, and copies each one's text
and your include or leave-out itself.

Whooper checks each entry on its own. It drops one that does not fit `schemas/findings.json`, names
no listed draft or one a second time, says `fixed` or `doesnt_hold` without a reason, or puts a draft
that still applies on a line outside the diff's hunks; whooper-show lists each in `dropped_problems`.
A draft with no entry it keeps stays as it was and moves by line: `git diff -U0` between the earlier
review's head and the new one (the merge bases for a deleted line) says whether its line changed. An
unchanged line that is in the new diff takes the draft, with the status `unchecked` and the note
`Whooper carried this by line; the review didn't check it`; otherwise the draft goes on no line, left out, with the reason `line gone — check placement: it
was on a.go:12 at <head>`. Renamed files count as gone.

The run folder keeps the result as `carried.json`, and the new review's drafts start with each draft
as a comment of yours, `carried-1`, `carried-2`, ..., with `carried` naming the earlier run and draft,
its status, how it was placed (`review` or `line`), its note or reason, and `written_at`, the head it
was first written at, which later reviews carry along. A draft carried before `written_at` existed
takes the earlier review's head, the oldest head Whooper knows it at. A draft that still
applies, or that the review didn't check, starts included or left out as you had it, a finding you
never touched included as it started; one the review calls fixed or says doesn't hold, with the
reason `Doesn't hold: <evidence>`, or whose line is gone, starts left out by Whooper. A draft that was one of Whooper's findings or candidates keeps the
finding's kind and title and posts as that finding would, with the AI comment line and its label;
the approval check counts it, once included, as it counts an included candidate, so an included
question makes the review not safe to approve. `whooper draft` changes, includes, leaves out, and
removes carried drafts as it does added comments. A later review carries a carried draft again only
if it is included or you chose for it; one Whooper left out that you never touched stays behind.

On the page, a carried draft looks like your other drafts, with `from your previous review` and the
status in its meta line, such as `from your previous review, not checked`; the review's note shows under it, and one Whooper left out shows whole with `Left out by
Whooper:` and its reason, as a left-out candidate does. The counts in the Decide and Submit bars
include them. For example, you edit Whooper's question on line 16 of #12 and add a comment on line
15; the author adds two lines at the top of the file and rewrites line 15. The next review's agent
says the question still applies on line 18 but says nothing of your comment, so the question shows
there with your words, included, and your comment shows left out, marked that its line is gone. A
finding of that review you never opened comes along too: when the agent says it doesn't hold, as
`` `a.txt:16` says 15b on purpose ``, it shows left out by Whooper with that reason.

### No-op rebases

Many new heads are rebases that change none of the PR's code. When whooper-select would start a review
of a PR at a new head, from the poll or the recheck list, or whooper-sync finds an open PR's head moved,
Whooper compares the PR's own change at the new head with the change its newest review read. The change
at a head is `git diff` from the merge base of the head and the base the review would diff against,
the base branch, or for a stacked PR's request the parent's head ([Request a review](#request-a-review)),
in the repo's clone in the cache, which one `git fetch` per repo updates under the clone's lock, as
whooper-review does; the reviewed change is the run's `diff.patch`. Two changes are the same when they
list the same files with the same paths, modes, and hunks of the same lines, the unchanged lines around
each change too, leaving out only what a moved base changes: each hunk's line numbers and the code it
quotes after them, and blob names, except a binary file's, whose only sign of change they are.

A rebase onto a base that edited code next to the PR's lines changes the unchanged lines around those
changes. When the added and removed lines are all the same, and every hunk has the same length, only
those surrounding lines differ: the review carries forward as well, while no finding or added comment
sits in a hunk whose surrounding lines changed, nor a left-out candidate you haven't discarded, which
you can still include. `rebased.json`'s `beside` lists those hunks, each
`{path, line}` at its first line at the new head, the row says `rebased, the base changed code beside
1 hunk`, and the review's banner names them. A finding or comment in such a hunk needs a new look, so
that rebase gets a review.

When they are the same, no review starts. The review carries forward: the run gets `rebased.json`,
naming the new head, and `rebased.patch`, the change there; the record at the new head says done with
`carried_from` naming the run, so whooper-select drops the head's items, saying `rebased with no change
to the PR's own lines; review <run-id> still applies`, and takes the PR off the recheck list. The findings and
drafts stay, their lines counted in `diff.patch` as the page shows them, and whooper-submit posts them
on the new head. A change that differs in any added or removed line, and a review that failed, runs,
waits, or whose PR you parked get a review as before, as does any item when git cannot tell, as when
the fetch fails, which select and sync say on their error output. For example, PR #12 changes line 15
of `a.txt`; main gains 5 lines at the top of `a.txt`, and the author rebases: the poll lists #12 at
its new head, select starts nothing, the row says `rebased, no code change`, and Submit posts the
finding on line 15 at the new head as a comment on line 20.

A rebase does not get a review because you asked for one either. A head you asked to review with
Rerun or `request --queue` goes through the same comparison in select and sync. A review that reaches
whooper-review some other way makes it as it starts, before it makes a run folder or sets anything
up: when the head only rebased, it carries the review forward the same way, with `by` `review` in
`rebased.json`, makes no run folder, prints the run whose review still applies, and the round says
`review of <pr> ended: rebased with no change to the PR's own lines; review <run-id> still applies`
and notes the review's outcome `rebased` in `last-round.json`. So a requested stack whose lower PRs only
rebased onto their restacked parents runs the agent only on the PRs whose own lines changed. Only
Review anyway (`whooper rerun --full`) reviews such a head again, and so does a follow-up of new
replies in your comments' threads that the PR's newest review hasn't read, which only a review can
judge: the follow-up counts them against the PR's newest review when it is queued, and a review that
started after that read them, so a Rerun of a follow-up that already judged its replies carries too.

A PENDING review or a thread reply does not count as reviewing. Slack text is untrusted: an ask
must name a post, thread reply, or DM slackdump read, and only plain
`https://github.com/<org>/<repo>/pull/<n>` and `https://github.com/<org>/<repo>/stack/<n>` URLs in
a configured org that appear in that post reach `gh`, and only links to a message in `[slack]
workspace_url` reach slackdump. `bin/whooper` reads whether a post mentions the user and has :eyes:
from the post itself. It fails the poll, so the cursor stays, when slackdump, its search, or the run
fails, when the run's answer does not fit `schemas/slack-asks.json`, or when the run left out a post
by someone else that links a PR, a stack, or a message and mentions the user or came in a DM.

### The Slack poll

A config without `[slack]` reads no Slack: each poll lists the GitHub review requests that
`whooper fetch` saved, and runs neither slackdump nor an AI. The rest of this section is about a
config with it.

Each poll reads the channel from a day before its cursor and keeps what is new since the cursor:
new posts, new thread replies, and posts edited since, so a stack listed in a thread under an
older post still counts. Posts by bots count too, such as a list of PRs waiting for the team's
review.

The poll also finds asks sent to the user in DMs and group DMs, with one Slack search rather than a
dump of each DM: `slackdump search messages -no-channel-users` for `is:dm has:link after:<day>`.
Slack reads the day in the user's time zone and counts only the days after it, so the search starts
two UTC days before the poll's window, and Whooper keeps the DMs sent since 10 minutes before the
cursor. Slack's search lists a message a minute or two after it is sent, so a DM sent just before a
poll can be missing from that poll's search; the 10 minutes let the next poll find it. A DM inside
those 10 minutes is judged by both polls, and its PR's review record keeps a second review from
starting. Whooper keeps only DMs (a conversation whose ID starts with `D`, or named `mpdm-...`) that
link a PR, a stack, or a message as above, and leaves out the user's own and those by bots. A search
result carries no bot marker, and a notifier app posts as its own bot user with a plain user ID, so a
post is a bot's when its sender is one of the workspace's bot users, or when Slack's search gives it
no sender, as it does for a bot message. The poll keeps the bot users' IDs in `poll/bots.json` and
lists the workspace's users again (`slackdump list users`, about 15 seconds) when the file is a day
old or missing. When that listing fails, the older file serves, with a line on the poll's error
output, and without one the poll fails, so the cursor stays. A sender not in the list is a person. A DM from a person is addressed to the user, so it needs no mention; the agent still judges
whether it asks for a review.

An ask that links a GitHub stack queues each PR of the stack, which `bin/whooper` reads as
`whooper request` reads a stack link. An ask that links a message in the workspace, such as "can you
take another look here: <link>", gets the PRs and stacks that message links: `bin/whooper` dumps the
message's channel for the second it was posted, or for a thread reply its thread, since a dump of a
channel holds only the replies sent within its time span, and reads that one message, without
following the links in it. A stack GitHub has no record of, or a message slackdump
cannot read, is left out with a line on the poll's error output, and the cursor still moves.

## How a review run works

`[review] skip` lists the steps below a review of a PR leaves out: `setup` (the repo's setup script,
and with it the teardown script), `gaps` (untested lines), `connections` (callers), `examples`, and
`mutation`. Left out, it is `["gaps", "mutation"]`: on most frontend PRs the untested-lines step ran
out of the 3 minutes it then had and measured nothing, yet the agent waited for it, and mutation needs its Go
results. `[]` runs every step. A local review takes `[local] skip` instead
([Review your local work](#review-your-local-work)).

whooper-review takes the PR's lock, then fetches with the user's login everything the run will
read: the head and the merge base of the head and `base_ref`, checked out as two worktrees in a
checkout folder the review holds alone ([Disk use](#disk-use)), whose paths `run.json` records as
`worktrees`, and the PR's conversation as `github.json`. It saves the diff the run reads,
`git diff <merge base> HEAD` in the head worktree, as `diff.patch`, which stays after the review. `diff.patch` is a plain
patch, as git's defaults print it whatever your git config says: no external diff tool, textconv
filter, or color, `a/` and `b/` before the paths, a submodule's commit lines rather than its log,
hunks of 3 unchanged lines around each change, and a new one wherever more than 6 unchanged lines
separate two changes, from the myers algorithm with the indent heuristic, a blank line of context
with its leading space, renames found but not copies, among at most 1,000 files, no order file,
paths with unusual characters quoted (`core.quotePath`), each file up to 512 MiB compared as text
(`core.bigFileThreshold`), nothing from your own attributes file (`core.attributesFile`), such as a
hunk-header pattern, each changed submodule shown (`diff.ignoreSubmodules`), and object names of at
least 12 digits. git's default for those, `core.abbrev=auto`, lengthens names as the cache's clone
grows, while 12 digits stay put. The run's own git diff, and the one gremlins runs in the mutation
step below, take the same settings from config entries their environment gives git
(`GIT_CONFIG_COUNT`), after any your environment already holds, with `color.diff=never` for no
color and `diff.relative=false`, which keeps a git diff the run starts in a subfolder, as after a
probe's `cd`, to the whole change, so the run sees the hunks `diff.patch` shows, and GitHub takes
comments in. git takes an external diff tool from `GIT_EXTERNAL_DIFF`, and the unchanged lines
around each change from `GIT_DIFF_OPTS`, whatever its config says, the second even over `--unified`,
so whooper-review runs everything without them, as whooper-show's rebuild does. The list of
changed files the repo's setup script gets (`WHOOPER_CHANGED`) takes the same rename detection,
order, quoting, and submodules. Some of your git config still reaches those diffs, since no setting
can pin it. git fails to start an empty `diff.external` rather than turning it off, and the reviewed
repo's own `.gitattributes` is part of the PR, so Whooper keeps it, and with it the settings your
config gives a diff driver it names. So `prompts/review.md` tells the run to read the change with
`git diff --no-ext-diff --no-textconv`, which leaves out an external diff tool your config names and
that driver's `textconv` filter and `command`; a run that ignores the prompt still gets them, and
gremlins' git diff always does. The driver's hunk-header pattern (`xfuncname`) and `binary` reach
every diff, and its `algorithm` the run's and gremlins'. And a submodule's own `ignore` setting, in
the repo's `.gitmodules` or your config, hides that submodule's change from all of them alike, which
`--ignore-submodules` would override for `diff.patch` alone. Then it runs the repo's
setup script, if the config names one, which may add variables to the run's environment and prints
a paragraph for the prompt. Then, when the diff adds lines to Go, JavaScript, or TypeScript code and
`[review] skip` leaves the step in, a step saves `test_gaps.json`: which of those lines no test ran ([See reviews](#see-reviews)). For Go, it runs
`go test` once with coverage of the packages the PR changes, their own tests only, from their module's folder, or their workspace's when
`go` finds a `go.work`, with no downloads (`GOPROXY=off`) and with the Go the code asks for (`GOTOOLCHAIN`, see
[Which Go the steps run](#which-go-the-steps-run)), two packages at a time (`-p 2`: go's default, one per
CPU, built 7 large coverage-instrumented test binaries at once and ran a 32 GiB provider environment out of
memory, so a big change takes longer instead), leaving out a package with more than 4 MB of Go source
in its non-test files (one of 9.5 MB, mostly generated, took 16 GB of memory to compile with coverage and
20 GB with its tests, and ran that environment out of memory again), whose changed lines are not
measured, as `limits` says, or `reason` when every changed package is that large, and takes for each block of
statements the highest count any test package gave it, since `go test` writes a block once for each test
package that covers it. A line counts when such a block covers it, and blank and comment lines, test
files, generated files, files in `testdata`, and files the build on this Mac leaves out, such as files
for Windows, do not. A test that fails still measures. A changed package that doesn't build, or whose
test binary ends without recording what it ran, as one does when a test panics or runs past `go test`'s
`-timeout`, measures nothing, since the lines only its tests ran would read as not run: its changed
files aren't measured, the other packages' are, and `limits` says `Whooper measured the tests of N of
M packages` and why each other didn't. `-timeout` is half of what is left of the step's limit as
`go test` starts, from a minute to go's own 10 minutes, so a test that hangs ends its own package
rather than, at the step's limit, the whole `go test`. Nothing is measured, and `reason` says why,
without the `go` command, when no changed package builds or records what it ran, when the step passes
its time limit (below), and when this Mac lacks the Go the code asks for. In a review's sandbox
on a provider, whose Go build cache starts empty for each review, the step first compiles 8 at a
time (`go build -p 8`, into the same cache) the packages go test would compile just as `go build`
does: every package its build needs but the changed packages, those that import one, the packages
outside Go's standard library with more than 1 MB of Go source in their non-test files (the 9.5 MB
package above took about 2 GB a MB), those that import one, and those go can't load, which go test
still compiles two at a time, along with its test binaries; then the same `go test` compiles only
what is left. With `-p 2` alone go compiles all of it two at a time, even on 16 CPUs: the 6 packages
of one PR in a large Go monorepo's main service needed 2,931 packages, 214 MB of Go source, of which
the warm-up takes 2,216 (105 MB). It changes nothing go test runs or measures; a package it can't
build is left to go test, which says why. On this Mac, whose build cache the user's own builds keep
warm, go test builds alone. `test-gaps.log` in the run directory says how long each command the step
ran took, and how long go test's test binaries ran, the rest of go test's time being its build. When the diff adds lines to JavaScript or TypeScript code, the same step,
within the same limit, runs the tests related to the changed files of each package such a file is in, the folder of the nearest
`package.json`, once: when its `package.json` names Vitest or Jest, in its test script first and then in
its dependencies, and the setup script installed its dependencies, so that `node_modules/.bin` there or in
a folder above it holds the runner. It runs that runner from the package's folder on the tests that import the package's changed files,
directly or through other files, with coverage of those files as an LCov report (Vitest: `vitest run
<test> --passWithNoTests --coverage --coverage.reporter=lcov --coverage.include=<file>`; Jest: `jest --coverage
--coverageReporters=lcov --collectCoverageFrom=<file> --findRelatedTests <file> --passWithNoTests`), so a
test that runs a changed line without importing its file does not count, as `limits` says.
Jest finds those tests itself. For Vitest, whose `vitest related` first puts every test file and all
it imports through the package's Vite plugins, which took past 7 minutes for a 2,100-test app,
Whooper finds them (`src/importers.rs`): it reads the import lines of the package's files in the
head's commit with one `git grep`, resolves each path relative to its file or through the `paths` and
`baseUrl` of the package's `tsconfig.json` or `jsconfig.json`, but not a bundler's own aliases, and
takes, for each changed file, all the test files (`.test.` or `.spec.` names) that import it
directly, then those one file further, and so on while there are at most 20, or, when none imports
it directly, the first 20 by path of the nearest that do through other files, as one change in a
large app can reach most of its tests that way; then, of all the changed files' tests, at most 60
a package, the nearest first, taking in turns from each file's at one distance so each file keeps
its nearest, as 20 a file adds up past the step's time limit for a PR that changes many files; and
at most 120 across the PR's packages, the nearest first, taking in turns from every package's files
at one distance, as 60 a package adds up past it for a PR that changes many packages; `limits` says how many it left out, such as
"Whooper ran 60 of the 240 test files in web that import the changed files". When none imports them,
Vitest gets the changed files themselves, which name no test, so it runs none and reports their lines
as not run. Each report also lists a changed file no test loads, with every line not run. Both run with `CI=true`, which keeps them from asking questions or
writing new snapshots, and `npm_config_offline=true`, so nothing installs. A changed line counts when the
report lists it for its file, as run when its count is above 0; Vitest and Jest list a statement on the
line it starts on. Test files (`.test.` or `.spec.` names, `__tests__` and `__mocks__` folders) and
declaration files do not count. Without a `package.json`, a runner, its installed dependencies, or `node`,
when the runner writes no report, or at the time limit, that package's files are not measured, and
`limits` says why; `measured` is false only when nothing was.
The step's time limit is `[review] test_gaps_minutes`, 10 minutes when left
out, any number above 0 up to 30, which a step's own environment on a provider lives for: Go's
tests rarely took past 77 s, but one large Go repo's, built one heavy package at a time, took 14.6
minutes, and a large frontend PR's related tests take minutes, such as 36 Vitest files that took 187 s at 16 CPUs. So the step runs beside the agent,
which starts at once rather than after it, and the review ends once both did; the step's minutes
come out of neither `[review] timeout_minutes` nor the agent's time. On this Mac the step runs the
tests in the head's worktree, where the agent runs; on a provider it runs in the review's sandbox, as
the steps' user, in copies of the checkouts of its own, from the time the sandbox is ready, which is
before the review's deadline, so the sandbox lives past that deadline by the step's limit, and by the
examples' and mutation's, which run after both the agent and the step. When the review's sandbox
didn't open, the agent runs in an environment of its own, which no file reaches once it started, so
the step runs first, before the agent, and its time comes out of `[review] timeout_minutes`; so
it does, at once, for a diff with no line it measures, which gets no file and no word of one.
The facts at the end of the prompt name the file, which appears in the run directory once the step
ends: the step saves it in a folder of the review's own, which the agent doesn't write, and Whooper
copies it to the run directory on this Mac, and puts it in the agent's copy of the run directory on
a provider, trying every 2 seconds until that copy is there; the prompt asks the run
to read it before its final findings, to look again before it finishes when it isn't there yet,
and to finish without it rather than wait, and, on this Mac, to edit and add no files in the head's
worktree until it is there. A file that lands after the agent ended still goes in the run, for the
review screen, but no finding reads it. A step that fails or saves no file leaves the run
without one, but the agent gets one saying why, `measured` false, so it neither waits for it nor
leaves the head's worktree alone for nothing. The run may change it, so the step's copy replaces it once
the run ends. Then the reviews' AI runs from the head worktree
through its adapter in `src/agent/` (`claude.rs`, `devin.rs`, or `codex.rs`). The run follows `prompts/review.md`, filled in from
the config with that agent's tool names and saved as `prompt.md` in the run directory. Like the
Slack poll's, an ask's, and a request's prompts, it includes `prompts/writing.md`, the rules for
the text a person reads: lead with the point, name who does what, and explain each term where it
first appears. The run leaves
`findings.json`, which must fit `schemas/findings.json`. The run also writes `overview.json` in the
run directory, which says what the PR does and where to look first, for the review screen: why the
verdict, at most 5 places to read closely with how the run knows, the change in reading order as
layers, at most one flow of calls, and what the run checked and did not, each gap with how to check
it. It may also hold About this PR (`explainer`), how hard the PR is to undo (`undo`) and what it can
break (`can_break`), and, for a PR in a stack, a short label and area for each PR of `stack.json` (`stack_labels`). Whooper checks it against `diff.patch` part by part: each part
fits `schemas/overview.json`, a place has `does`, `risk`, and `check` or an older run's `reason`,
a place's `suggested_comment` is not blank and its `line` lies inside the place's lines as kept,
each place's lines and each layer range lie inside one hunk of a file the diff changes, counted in
the head, or for a deleted file at the merge base, and each file the diff shows lines of is in
at least one layer, or several, even with the same lines in each; a file whose diff shows no lines,
such as a binary file, is in none. A part that
breaks a rule is left out and the rest kept, so one bad place costs only that place: a place, layer,
layer range, before-and-after row, checked or not-checked line, the calls before and after, a place's
suggested comment, which goes without its place, `before` without `now` or `now` without `before`,
`code_line` without them, `undo`, `can_break`, or a stack label, of which a second for one PR goes
too; when the labels name more than 3 areas, every label's area goes, and the stack map shows one
chain. Lines that reach
past their hunk are trimmed: a place keeps the lines in the first hunk they reach, and a layer
range splits into one range per hunk. Before it returns, the run checks its own overview with `bin/whooper check-overview <run
directory>`, which reads `overview.json` and `diff.patch` there, prints each part Whooper would
leave out or change, such as "places[3] (place “Existing callers”): its lines 82–98 span 2 changes
in the diff (60–88 and 92–98), so the walkthrough shows 82–88. Whooper trimmed it.", and exits 1
until none is left. Only an `overview.json` that cannot be read, is not JSON, or whose top level does
not fit the schema, such as one without `layers`, is dropped whole: as soon as the run ends,
whooper-review moves it to `overview.invalid.json`, with why there and on whooper-review's error
output. A run that
writes its overview inside `findings.json` instead, where `schemas/findings.json` has no room for
it, would fail the review, so whooper-review first moves that overview from `findings.json` to
`overview.json`, which it then checks, or discards it when the run wrote `overview.json` too, and
says which on its error output. Beside an overview it keeps, whooper-review saves `places.patch`:
git's diff between the merge base and the head, with `diff.patch`'s arguments but 6 unchanged lines
around each change, of only the files whose path in the head or at the merge base a place names. Every
line of a hunk of `diff.patch` is within 3 lines of a change, so a place's lines and the 3 lines around
them lie inside this diff's hunks, and the review screen can show them after the worktrees go. The overview
never changes how a review ends: without one, or with one whooper-review drops, the review goes on
as it would anyway.

whooper-review also saves `connections.json` in the run directory, from a step it starts right after the
setup script, which runs beside the test-gaps step and the run and which the review waits for once the run
ends, before the mutation step changes the head's worktree. It shows how
the code the diff changes connects, for the review screen: the declarations the diff adds, changes, or
removes, such as functions, methods, types, variables, and constants, each found in the head, or a
removed one at the merge base, and the code that calls or uses each of them, one level up, found on the
same side. For Go files it asks gopls, Go's language server, when Whooper finds it on PATH or where
`go install` puts it (`go env GOBIN`, or `GOPATH/bin`). For JavaScript and TypeScript files it asks
TypeScript, the one the file's package installed: `node_modules/typescript` in the folder of the nearest
`package.json` above the file or in a folder above that, which the repo's setup script installs; at the
merge base, where setup installs nothing, the head's. For TypeScript 5 or 6, `node` runs `lib/ts-callers.mjs`
with it. TypeScript 7, written in Go, has no `lib/typescript.js` for `node` to load, so its files get name
search. TypeScript lists each file's declarations, those at its top
level and each class's methods, such as `Cart.add`, and finds, in the project of the nearest `tsconfig.json`
or `jsconfig.json`, the code that calls a changed function or method, as TypeScript's call hierarchy lists
it, or uses any other changed declaration, as its references list them. TypeScript gets the first three
quarters of the step's time. A file whose package installed no TypeScript, or a TypeScript 7, or whose project TypeScript cannot load or answer for in that time, gets name search, and
`limits` says which and why. For
any other file, and for Go files without gopls, it uses name search: the definitions a pattern per
language finds, in Go, Python, JavaScript, and TypeScript, and `git grep`'s whole-word matches of each
name. A changed line counts toward the innermost declaration around it, such as a method rather than its
class. Each link names which of the three found it, and `limits` says in plain words what the graph can
miss, such as calls through an interface, which gopls leaves out, or code that only shares a name, which
name search links. All three read the reviewed commits, not the edits or probes the run left in the
worktrees, and gopls downloads nothing (`GOPROXY=off`), nor does TypeScript. The graph keeps at most 40 nodes, the changed code
first, and the step stops looking after 5 minutes, and says so in `limits`; it runs while the run does, so
the limit rarely holds a review up, and at the 2 minutes it had before, 6 of 14 reviews run 3 at once on
2026-11-30 stopped there. Like the overview, it never changes how a review ends: when it fails, the review has no
`connections.json`. In a review on a provider, gopls and TypeScript run in an environment of the step's own
([Reviews on a provider](#reviews-on-a-provider)).

After the examples step below, while the worktrees still exist, a mutation step, when `[review] skip`
leaves it in, adds to `test_gaps.json`
which changed Go lines that tests ran still pass their tests when changed. It first puts back the committed
text of each Go file the run changed in the head's worktree, and removes those it added, so gremlins reads the
reviewed commit. Then it runs `gremlins unleash --diff <merge base> --workers 2 --timeout-coefficient 10` once
in the folder of each changed Go file, but for one inside another such folder, with `GOPROXY=off`, the Go
the code asks for ([Which Go the steps run](#which-go-the-steps-run)), and the run's git settings, so gremlins finds the lines `diff.patch` adds, then
`diff.relative=true`, `diff.context=0`, and `color.diff=false`, since gremlins compares paths relative to
its folder, takes each hunk's added lines as one range, and cannot read color. gremlins runs the folder's
tests with coverage, those of the folders below it too, then for each changed line they run makes one small change at a time, such as `>` to
`>=`, in a copy of the module, and runs the line's package's tests again. That copy sits in a temporary
folder with no `.go-version` or `.tool-versions` above it, where a version manager's `go` (asdf's,
mise's, goenv's) would run its default Go, so on this Mac gremlins finds first on `PATH` the `go` in
the `GOROOT` that `go` runs in the folder. So, as the test-gaps step does,
it leaves out a folder with a package of more than 4 MB of Go source in it or below, which could run the
environment out of memory, and `limits` says so; a changed folder below it with no such package still runs.
Whooper keeps only lines the diff adds and `test_gaps.json` does not list as not run, a surviving change first,
one change a line, and at most 7 lines a file, and leaves out changes that ran out of time or did not compile.
It stops after 15 minutes, keeping the folders gremlins finished, and `limits` says what it did not do: without
gremlins, at the time limit, and when gremlins stops, as when a test fails before it changes anything. Like the
other steps, it never changes how a review ends.

When the PR changes Go functions whose results a caller sees and that write no data, the run also
chooses at most 3 of them and at most 12 inputs, and writes `whooper_examples_test.go`, a test that prints
one JSON line per input with what the function returned or the error, and `examples.json`, which names
the package, the functions, and the inputs and must fit `schemas/examples-request.json`. As soon as the
run ends, whooper-review moves that file to `examples.request.json`, so that only its own runs fill
`examples.json`. Then, after the connections step, a step runs the test in the package's folder once at
the head and twice at the merge base, with `GOPROXY=off` and the Go the code asks for
([Which Go the steps run](#which-go-the-steps-run)), `-run` limited to the test,
`-count=1`, and go test's `-timeout` at 60 seconds, with go's `-overlay` adding the test and leaving out
the Go files the run edited or added in the worktrees, so each run reads the reviewed commit. It stops
after 5 minutes and saves `examples.json` ([See reviews](#see-reviews)): two runs at the merge base that
print different results make a row flaky, and a test that does not compile at the merge base, as when it
calls a function the PR adds, runs at the head only. Examples Whooper cannot read give an `examples.json`
with no rows and why in `limits`. Each step runs, as the run does, in a process group of its own, with only the
agents' GitHub access ([GitHub access of agents](#github-access-of-agents)) and its temporary files in the run directory, and neither changes how a review ends: when
one fails, the review has no file from it.

A review whose findings and PR record are written counts as done before its teardown script and
cleanup run, which took about a minute, and up to 6 when the cleanup waited for the clone's lock. It
leaves `finishing` in its PR's lock folder and stops its watchdog. The page, `whooper status`,
Submit, Ask, Stop, and syncs then treat it as ended, and the round notifies and starts its next
review, unless it started fixes on its own ([Fix the comments](#fix-the-comments-fixes)), whose agent
keeps its slot until its ask ends. Such a review hands its checkout folder's worktrees, and what its
setup script left running, to the fix conversation's swarm folder, so its own teardown script and
cleanup skip that first session's checkout; the teardown script runs for it when the conversation lets
the folder go, as for an Ask conversation. The review keeps its lock and checkout folder until its cleanup ends, so a sweep leaves its
files alone, and a new review of the same PR waits in the round's queue for that, while other
reviews start ahead of it. The round itself ends only once every review it started ended, cleanup
included, and trims the Go build cache after each one's cleanup. A review that fails still counts
as running until its cleanup ends.

A teardown script that exits other than 0, or runs past 10 minutes, which Whooper then stops, is a
failed cleanup, after a review's session or an Ask conversation alike, since what the setup script
started, such as containers, may still run. Whooper records it in `cleanups/<id>.json` in its state
folder, with the variables the script ran with and a copy of its log, `cleanups/<id>.log`. The page's
**Processes** tab, always in its sidebar with how many items are stuck (`whooper status`'s `stuck`),
reads `whooper processes --json` as it opens and again as files change while it shows, in three
sections. **Stuck** lists what waits on you, newest first: a review whose fixes pushed but whose post
failed, unless you marked it done; each failed cleanup, with what it ran after (`widgets#12 · review
teardown failed`), why (`exited 3`, or `ran over 10 minutes, so Whooper stopped it`), when, its log's
last 20 lines, and **Clean up**, which runs `whooper cleanup <id>`: the script again, with the same
variables, once no review or ask holds its checkout folder and no later Ask conversation's services
run there, refused meanwhile. When it succeeds, the record and its log go; when it fails again, the
record says why. Stuck also lists a teardown script still pending a minute after its review left it
while no process holds its checkout folder, so nothing will run it, with **Run teardown now**
(`whooper cleanup --pending <folder>`); a review whose fixes pushed but whose post failed, with
**Post review…** while its PR is open and **I posted it**, as on its banner; and a running review
that shows no progress, with **Stop…**. **Running** lists each live Whooper process that a record in
Whooper's state names, from one `ps` call: `whooper run`, its round, each review and ask, fix
agents, an ask's host on a provider, sandbox keepers, provider cleanups, teardown watchers, syncs,
and `whooper sandbox run`, each with what it does, where it runs, and how long it has run, or, for a
helper that ends on its own, when it ends, such as `deletes in 8 min`. A process's own children, such
as a review's steps and its agent, are part of its row. **Left behind** lists what a round's sweep
would remove, each with its size: stale PR locks, scratch folders of reviews that no longer run, and
leftover fix-agent markers, and the kept sandboxes' records whose keeper is gone, which the next
round starts one for.

The tab's other buttons run `whooper processes` (action `processes-act`), each after the page's own
dialog, and act only on what `whooper processes` would list at that moment, read again inside the
command, so a row that went stale since the tab read it does nothing:

- **Stop…** on a review, an ask, a fix agent, a sync, or a `whooper sandbox run` runs
  `whooper processes --stop <id>`, with the row's ID, such as `review:<run-id>` or
  `ask:<run-id>/<n>`. A review stops as `whooper stop` stops it, an ask or fix agent as
  `whooper ask <run-id> --stop <n>` does, and a sync or `whooper sandbox run` (`pid:<pid>`) by its
  process tree, once `ps` says that process still runs that command.
- **Delete sandbox…** on a sandbox keeper runs `whooper processes --stop keeper:<id>`, which deletes
  the kept sandbox at once, running the repo's teardown command first, as its keeper would once it
  was due, and records it in `sandboxes/keeper.log`. It refuses while a live process, such as a
  check's `whooper sandbox run`, uses the sandbox.
- `whooper run` and its round have no button: Pause starts no new rounds. Neither do an ask's host,
  provider cleanups, and teardown watchers, which end on their own, and stopping one early would leave
  environments on the provider; `--stop` refuses them all and says why.
- **Clear all** under Left behind lists each item with its size in its dialog, then runs
  `whooper processes --clear`, which removes them as a round's sweep would, under the same checks,
  and starts a keeper for each kept sandbox's record that has none, which deletes the sandbox once it
  is due.

Each prints one line saying what it did, or exits 1 saying why it refused, which the row's feedback
line shows.
`whooper status` lists failed cleanups under `cleanups` and `whooper processes` under `stuck`, both
without the variables, which can hold the setup script's passwords. `/cleanups`, the route of the
Cleanups tab the Processes tab replaced, opens it.

A run that passes
`[review] timeout_minutes` (a number of minutes from 0.05 to 100000) is stopped, or kept from starting when the limit passes before it starts,
and when whooper-review exits it stops the run and every
process the run started, or, when it exits before the run has its process group, keeps the run from
starting at all. When whooper-review stops a review for a reason it names, such as the time
limit, a failed setup script, or findings that do not fit the schema, it saves that reason in the
run directory as `failure.txt`; the reason a failed setup script gets ends with the last line the
script printed on stderr, and `failure.txt` then quotes the script's last 20 lines of stderr, or of
stdout when it printed nothing on stderr. The run directory keeps everything the setup and teardown
scripts print, failed or not, as `setup.log` and `teardown.log`: stdout first, under `--- stdout ---`,
when the script printed any, then stderr. A review stopped any other way gets a fixed reason there:
`the review was interrupted` after Ctrl-C or a `kill`, and, after a command that failed,
`the review stopped at an unexpected error; see whooper-review's error output`, where the
command's own message went. Beside it, `failure.json` names the cause, from the step the review
stopped at and what that step printed on stderr ([See reviews](#see-reviews) lists the causes), and
for a failed setup script also `log`, `setup.log`, and `detail`, the lines `failure.txt` quotes;
whooper-show prints that log's path as `failure_log`, and the review screen shows it. A
repo the config lists but the cache has no clone of fails the review once its run directory exists,
so the failure shows in whooper-status.

Whooper's claude review run (`src/agent/claude.rs`) runs `claude -p` (in a provider's sandbox, a session, which writes `findings.json` instead), which returns the findings as structured output and writes
`log.md` and `overview.json` in the run directory, which `--add-dir` opens to its file edits, as it
opens the merge base's worktree (the run starts in the head's), and
reports the run's cost in dollars, capped by `[agents.claude] budget_usd` when the config sets one.
Whooper's devin review run (`src/agent/devin.rs`) runs on Devin's ACP server (`devin acp`) as an
eevee session (`src/agent/session.rs`), so its tool calls show as it runs: in `bypass` mode, Devin's
dangerous mode, by default (`review_level = "full"`); with `[agents.devin] review_level = "auto"`
in smart mode, where a fast model runs the calls it judges safe and the rest wait on the review's
page (`src/agent/session.rs`), with the rules of [What a Devin review runs without
asking](#what-a-devin-review-runs-without-asking) allowed, and with `"ask"` in accept-edits
mode. On a provider it runs as an ACP session in the review's sandbox too, at `full` (bypass mode),
and `devin -p` in an environment of its own, or when the session can't start there, which the
review's log says ([Reviews on a provider](#reviews-on-a-provider)). The run writes `findings.json` and `overview.json` itself, and the cost line is in ACUs,
Devin's billing unit. Its config for the run, which eevee writes in a folder of the run's own, is
your `~/.config/devin/config.json` plus Whooper's hook, deny rules for every Slack tool, and [the
deny list](#what-reviews-and-fixes-may-not-do), which hold at every level. The run keeps its session in Whooper's own session store ([`[agents.devin]
sessions`](#choosing-the-ai)), and when it ends, eevee deletes it with `devin rm`;
`transcript.jsonl`, the session's ACP messages (`transcript.json`, the export, for `devin -p` on a
provider), keeps the conversation. An ask's session stays
until its conversation ends ([Ask about a review](#ask-about-a-review)). Whooper's devin poll run (`src/agent/devin.rs`)
runs `devin -p` and deletes its session the same way for each poll.
Whooper's codex review run (`src/agent/codex.rs`) runs `codex exec --json` in Codex's
`workspace-write` sandbox with the network on and no approvals asked for: shell commands may write
in the head worktree, the run directory, the merge base's worktree, the asks' read-only checkouts,
the Go build cache, and the clone's `.git`, where `ask-read pr` fetches, and read anything. The
sandbox keeps the head worktree's git folder read-only, so `git add` or `git stash` there fails. The
run writes `findings.json` and `overview.json` itself; `transcript.jsonl` holds Codex's events, and
the cost line counts tokens. MCP servers of `~/.codex/config.toml` whose names hold "slack" are
turned off for the run, and the run is not saved as a Codex session (`--ephemeral`). With
`[agents.codex] review_level = "ask"` or `"full"` the review runs on Codex's app-server instead,
whose `transcript.jsonl` holds the app-server's messages: at `ask` in the same sandbox, asking on the
review's page before anything but the reads Codex trusts; at `full` with no sandbox and no
approvals.

Reviews, polls, and asks run their CLI through eevee, the shared library that runs coding-agent CLIs
([github.com/mattliu-mygit/rust-eevee](https://github.com/mattliu-mygit/rust-eevee)), which gives
the CLI its prompt on stdin (Devin's in a file), keeps the CLI's output in a temporary folder of the
run's own, which the run directory's files link to while the run goes and which Whooper moves into
the run directory once it ends, ends what the CLI started, detached commands included, whenever the run ends, and first checks
the CLI's version: it
refuses a Claude Code older than 2.1.314, a Codex older than 0.153.4, or a Devin older than
3000.11.234. A Devin ask runs on Devin's ACP server itself, and through eevee only when the server
does not start ([Ask about a review](#ask-about-a-review)). A review, a poll, or an ask also fails as
its agent would start, saying why, when
`[agents.claude] effort` or `[agents.codex] effort` is not `minimal`, `low`, `medium`, `high`,
`xhigh`, `max`, or `ultra` (only Codex takes `minimal` and `ultra`; Codex runs `max` and `ultra`
without an error even on a model whose efforts don't list them, so check the model's), or when
`[agents.claude] budget_usd` is not a number.

The run holds no GitHub login and reads GitHub through Whooper, and the repo's setup and teardown
scripts and the steps, which run the PR's code, get no GitHub access at all
([GitHub access of agents](#github-access-of-agents)). `ask-read`, a script first on the run's PATH
that runs `whooper ask-read`, reads the other PRs of its stack that way
([A review's stack](#a-reviews-stack)). Claude's run allows `Bash(ask-read *)` by name and reads
`~/.cache/whooper/ask-trees` through `--add-dir`; Devin's config adds `Exec(ask-read)`, and at
`"auto"` the rules of [What a Devin review runs without
asking](#what-a-devin-review-runs-without-asking). Otherwise it loads
what a normal session in the head worktree loads: user settings, and the PR's own settings, hooks,
rules, skills, and MCP servers, so a PR's hook runs on this machine as you. Each launcher
denies every Slack tool. A run can also write outside its directory, for
example to language package caches.

Each run also returns `approval`: `approve_once_ci_passes` when the run found nothing that needs the
author and checked enough to trust the change, otherwise `look_first`, with a reason that says what
the run did and did not check. The run cannot see CI, so no verdict covers it. A check the run
could not run because its environment lacks a tool, such as a browser, a CLI, or a service, is a note
in the overview's `not_checked`, not grounds for `look_first`: the verdict follows the findings about
the code. It is the run's judgment: Whooper approves on GitHub only when
the user chooses to, through whooper-submit.

### Several sessions of the agent

`[review] sessions`, 2 when the config leaves it out and at most 4, runs that many sessions of the
review's agent at once, on the same model, and merges their findings in code, with no model judging
them: a second session of the same model catches the findings one bad session leaks, where a model
that chaired both results did worse. With 1, the review runs as it always did, and its run directory
holds no `sessions/` folder and no `sessions.json`. A review with several sessions is still one
review: it takes one of the round's `[review] local_parallel` reviews at once, and the busy Mac's rule
counts it once.

Each session reviews in its own folder of the run directory, `sessions/<n>/`, which gets copies of
the review's inputs, such as `diff.patch`, `github.json`, and `test_gaps.json`, a `run.json` naming
its own worktrees, and its own prompt. Session 1 uses the review's checkout folder; each other
session takes a checkout folder of its own, so no session reads another's probe edits, and the
repo's setup script runs once for each session after the first, one after another, with
`WHOOPER_RUN_ID` `<run-id>-s<n>`, that session's worktrees and folder, and its own
`WHOOPER_SETUP_ENV`, so a database it starts is its own; the teardown script runs once for each too.
The test-gaps, connections, and mutation steps run once, in the run directory; the examples step runs
once for each session that chose examples, the sessions at once. Each session has a watchdog of its own, which restarts
its agent alone; the review's own one notifies once the whole review shows no activity. Each
session's cost line goes to whooper-review's error output.

Once every session ended, Whooper merges their findings (`src/sessions.rs`), then runs the checks of
disputed findings below beside the examples step and the wait for the connections step:

- Two findings of different sessions are one comment when they have the same path and side, lines at
  most 3 apart, and the same kind. Every other pair within 12 lines, whatever their kinds, goes to one
  short run of the poll job's AI on its poll model, with no tools, which answers for each pair whether
  the two raise the same problem, and its answer decides: sessions often word one problem with another
  kind or anchor it a few lines away, and titles that share words often name two problems of one
  function. Its prompt, answer, and transcript stay in `sessions/same-findings.*`. When it fails or
  passes 3 minutes, titles decide instead: two findings are one comment when their titles share at
  least 3 words and 30% of the shorter title's words (leaving out words such as "the" and ones under
  3 letters), as "Selected row is marked only by color once the checkbox is hidden" at line 477 and
  "The selected row is now marked by color alone" at 484 share 4 of the second's 5 words. A merged
  comment keeps the words of the session the page shows (below), else of the
  lowest-numbered session that found it. For example, session 1's `caller_visible_bug` at
  `api/list.go` line 88 and session 2's at line 91 are one comment, "found by both"; session 2's
  `nit` "Limit defaults to 100" at line 144 next to session 1's "Doc comment says 50" at 140 is
  another, "found by 1 of 2".
- A finding one session reported and another left out in its `dropped` list at the same place (same
  path and side, lines at most 3 apart; a left-out candidate has no kind) is disputed, and a check
  runs for it, even when the reporting session's overview marks that place `ran`, since that label is
  the session's own word and a bad session can claim it. The check is a session of the
  same agent and model, in one session's worktrees with their tracked files put back as committed, that
  gets only that claim and the other session's reason, must run a probe, and answers valid, invalid,
  or that nothing it can run settles it, with its evidence, in `sessions/check-<n>/`, within 10
  minutes. It does not judge or rewrite the reviews. A finding found invalid moves to the left-out
  comments, with the dispute and the evidence as its reason; one found valid, or that the check
  could not settle, stays in. Either way the page marks it disputed with the other session's reason and
  what the check found. Checks run at once, one in each session's worktrees, which sit idle once the
  agents end, each after that session's examples step, which builds the code there: check 1 in
  session 1's, check 2 in session 2's, check 3 in session 1's once check 1 ended. A third check waits
  rather than taking a checkout folder of its own, whose setup script run would cost more. Mutation,
  when it runs, waits for the checks, since it changes session 1's head worktree.
- The verdict is `look_first` when any session says so, with that session's reason.
- The page shows the overview, walkthrough, and examples of the session that said `look_first`, or
  when all agree, of the one with the most findings, the lower number on a tie, and a switch shows
  each other session's.
- A session that failed, as one past the time limit or whose findings don't fit, merges nothing and
  `sessions.json` says why; the review fails only when every session failed, with session 1's reason.

The run directory's top level then holds the merged `findings.json`, whose IDs carry their session's
number, such as `s2-f1`, `sessions.json`, the shown session's `overview.json`, `places.patch`, and
`examples.json`, and a `log.md` that lists how each comment merged and then holds each session's own
log under its number, so everything that reads a review reads it as it reads one with one session.

### Which Go the steps run

The test-gaps, mutation, and examples steps run the Go that the governing `go.work` or `go.mod` names in its
`toolchain` line, or else that the repository's `.go-version` names, never older than its `go` line, since a
newer Go can fail a module's tests, as Go 1.27's unicode tables fail a package that checks them against Go
1.26's. With neither, any Go at least as new as the `go` line serves, as `go` itself decides. The Go on
`PATH` runs (`GOTOOLCHAIN=local`) when it serves; otherwise the named toolchain runs
(`GOTOOLCHAIN=go1.26.10`, say) when `go` finds it without a download, on `PATH` or in the module cache where
`go` keeps the toolchains it downloads. Whooper downloads none, so with neither the step does not run it
there and says which Go it needs and how to download it once, such as `GOTOOLCHAIN=go1.26.10 go version`.

### Reviews on a provider

A review can run its agent in a provider's environment, such as a CoreWeave sandbox, instead of on
this Mac. eevee's config, `~/.config/eevee/config.toml` or the file `$EEVEE_CONFIG` names, says
which provider runs Whooper's reviews:

```toml
[providers.coreweave]
command = ["/path/to/coreweave-provider"]
team = "my-forge-team"

[whooper]
review = "coreweave"
```

A review of a repo then needs the repo's environment file, which eevee keeps for every product on
this Mac at `environments/<owner>/<name>.json` beside its config, such as
`~/.config/eevee/environments/example-org/widgets.json`:

```json
{"image": "registry.example.com/widgets-review:1",
 "setup": {"steps": [{"uses": "go"}, {"uses": "npm", "token": "REGISTRY_TOKEN"}, {"run": "make db"}]},
 "setup_secrets": ["GITHUB_READ_TOKEN",
                   {"name": "REGISTRY_TOKEN", "from": "command", "command": ["/path/to/mint-token", "--ttl", "3600"],
                    "fix": "sign in with mint-token login"}],
 "setup_network": {"mode": "allow", "hosts": ["proxy.golang.org", "github.com"]},
 "start": "make db", "teardown": "make db-stop", "work_network": {"mode": "off"},
 "resources": {"cpu": "8", "memory": "16Gi"},
 "store": {"lockfiles": ["package-lock.json", "services/*/go.sum"], "keep": 2,
           "invalidate": ["db/migrations/**"], "archive": ["head/node_modules", ".go"]}}
```

- `image`, required: a registry reference holding the agent's CLI (`claude`, `codex`, or `devin`),
  `git`, `perl` with its core modules, `sh`, and `tar`, and the tools the PR's tests need, such as `go`;
  built and pushed by hand. For a full connections map it also needs `gopls` for Go, on `PATH` or
  where `go install` puts it, and `node` for JavaScript and TypeScript, with the TypeScript the
  setup installs; without them those files' links come from name search, and `connections.json`'s
  `limits` says why. `sandbox/review-oss.Dockerfile` builds the image Whooper's own repo and the
  author's other public Rust repos (Golem, Prompting Time, rust-eevee) share,
  `ghcr.io/mattliu-mygit/whooper-review-oss`, with Rust, Node, and pnpm; its header says how
  to build and push it. `sandbox/review-work.Dockerfile` builds the one the author's work repos
  (`example-org/example-monorepo`, `example-org/example-app`) share, `ghcr.io/mattliu-mygit/whooper-review-work`, with only
  public tools: Go, Bun, Node, uv with Python, gopls, gremlins, and MySQL and ClickHouse
  servers, which each repo's environment file fills and starts. Both hold `zstd`, which a store's
  archive uses ([Dependency stores](#dependency-stores)), and the CLIs of Devin,
  Claude Code, and Codex, at the versions Prompting Time's cloud image pins, and GitHub's `gh`,
  with no login: each comes from a secret of the provider's (`DEVIN_CREDS`,
  `CLAUDE_CODE_OAUTH_TOKEN`, `CODEX_AUTH_JSON`, `GH_TOKEN`). A job whose image lacks its AI's CLI ends with
  that said, such as "Claude Code isn't in the review image `<image>`": the setup environment
  checks before its checkouts and setup, and each agent's environment before its CLI starts.
eevee-env reads the file (eevee's README, "Environments (eevee-env)", says what each key takes).
Before eevee kept them, the file was the one `[repos."<owner>/<name>"] environment` names, relative
to Whooper's config folder, with `review_network` and `review_resources` for `work_network` and
`work_resources`; Whooper still reads such a file, with a warning to move it to eevee's folder in
eevee's names, when eevee has none for the repo. `whooper env init
<owner/name>` writes a starter file to eevee's folder for a repo from the lockfiles in Whooper's clone of it, naming
`[review] default_image`, or a placeholder without it; and a review writes one itself (below). It
leaves out lockfiles, and the `node_modules` and `.venv` folders they fill, under vendored folders
and under test fixtures, test data, and examples: a folder whose name holds `fixture`, or is
`testdata`, `test-data`, `test_data`, `example`, `examples`, `sample`, or `samples`.

- `setup`: a command, or built-in steps (`{"steps": [...]}`, eevee's README, "Setup steps"), run once a
  review, in `/workspace`, after the checkouts, in a setup
  environment of its own (the head's and merge base's commits go in as a shallow git repository,
  in puts of at most 64 MiB, the most one carries, so a large repository such as `example-org/example-monorepo`,
  about 109 MB, takes two), which alone holds `setup_secrets` (names the provider resolves, such as
  a read-only GitHub token for Go modules), only when a setup command runs there, and reaches
  `setup_network` (`off`, `open`, or `allow` with hosts), with its dead proxy: a request to a host it
  doesn't list, such as a registry's redirect to a download host, fails at once rather than hanging
  until the setup's budget ends. Steps install the projects the PR changes (`where: "changed"`), or
  every project in a store's build; their caches go under `/workspace/.cache`, and the settings
  later steps need offline, such as `GOPROXY` pointing at the module cache, go to
  `/workspace/.whooper-setup-env`, which the review image's `go` and `bun` read, and to the agent's
  variables (a store eevee built has them in `/workspace/.eevee-setup-env`, which a review links
  there). A setup secret may instead be made on this Mac for each setup, such as a short-lived
  token for a private package registry: `{"name": ..., "from": ...}`, from a command (run without a
  shell, for at most 60 seconds, its output trimmed or a field of its JSON), the macOS Keychain, a
  variable of Whooper's, or a file only you can read (eevee's README, "Setup secrets", has recipes
  for common registries); `{"name": ..., "command": [...]}` is a command. Just before the setup, the
  setup alone gets the value as variable `name`. The value and the setup itself go on the input of
  the setup's wrapper, never in a command's arguments (where a steps script for a large PR could
  pass Linux's 128 KiB limit on one argument), in the environment's definition (which only names
  secrets the provider holds), or in a file, so the checkouts, the teardown, and every environment
  made from the snapshot don't get it. A source that fails, or gives fewer than 8 characters or
  more than one line, leaves the setup without that variable, and the review's log says so with
  `fix`, if given, saying how to mend it.
  (A provider resolves secrets only from its own store, and CoreWeave's SDK forbids secret values
  in a sandbox's environment variables, so a value made per review can't be a provider secret.)
  The setup's output stays in a file in that environment until a step there replaced each secret's value, and each line of it, of at least 8
  characters, with `[setup secret NAME]`; only that comes back, to the run's `setup.log`, to the
  last lines `failure.txt` and `failure.json` keep when it fails, and, its standard output, into
  the prompt. A value the setup transformed, such as base64, isn't recognized, so don't print one.
  Then `grep -rlF` looks for each secret's value under `/workspace`, and a review whose setup left
  one there, such as in an `.npmrc`, fails, naming the file and the secret, never the value, before
  anything is snapshotted. Whooper then snapshots `/workspace` and deletes the environment. A
  snapshot keeps only `/workspace`, so caches the setup fills must be under it: `setup.log` warns
  when Go's module cache (`go env GOMODCACHE`) or npm's (`npm config get cache`) is elsewhere, as
  they are by default, in the home folder.
- `start`: a command run in `/workspace` before each agent step and in each step environment, such
  as one starting the database the repo's tests need. It runs while the head and the merge base
  are checked out from a dependency store, and while the review's sandbox lists what git doesn't
  track in them, so it can't count on them, and should keep what it writes out of them, as in
  `/workspace/.db`: a step's copy of a checkout may lack it. It must return once its services are
  up, leaving them running in the background, such as
  `(postgres -D "$PGDATA" >/tmp/postgres.log 2>&1 &) && until pg_isready -q; do sleep 0.2; done`:
  what it leaves running keeps running while the agent or the step does. Before an agent step it
  runs as one of eevee's services (eevee's README, Services), within eevee's `setup_timeout`; a
  start that hasn't returned by then fails the review, saying the provider didn't finish setting
  up within its setup budget.
- `teardown`: a command run in `/workspace` of each environment Whooper deletes itself, the setup's,
  the review's sandbox, and any step's of its own, just before it does, but for a stop, which
  leaves no time for it. eevee deletes an agent's environment of its own itself, with no command
  after the agent's, so it doesn't run there.
- `work_network`: the hosts each agent step and step environment reaches besides the agent's own
  service (`off` or `allow`; never `open`).
- `resources`: the CPUs and memory of each environment the review makes but its sandbox, the
  setup's, a step's of its own, and its asks' and swarm agents', as Kubernetes quantities (`"8"` or
  `"500m"` CPUs, `"16Gi"` of memory); 8 CPUs and 16 GiB when left out.
- `work_resources`: the CPUs and memory of the review's sandbox, which the agent and every step
  share (below), whose Go commands get a quarter of its memory as `GOMEMLIMIT`; when left out, 16 CPUs and 32 GiB, or `resources`' CPUs or memory where more.
  To size it for a repo, each review's teardown reads the sandbox's peak memory and out-of-memory
  kills from its cgroup (`memory.peak` and `memory.events`, or cgroup v1's files) before the sandbox
  goes, and records them as `run.json`'s `place.peak_memory_bytes` and `place.oom_kills` and as the
  teardown step's summary in the activity ("sandbox peak 21.3 GiB of 32 GiB"); a sandbox that
  doesn't say records nothing. The prompt tells the agent the size, the network
  it reaches, and that what the setup built is in place. It runs tests as a review on this Mac does,
  those of what the change touches, and a whole suite only when the change reaches across it or the
  suite takes under about 3 minutes: the tests share the review's time limit, and at 4 CPUs
  Whooper's own black-box tests took a review about 55 minutes.
- `store`: makes the repo's reviews start from a dependency store when they can, which
  [Dependency stores](#dependency-stores) describes: `lockfiles`, required, path globs (`*` and `?`
  within a name, `**` across folders) of the files whose change on the default branch builds a new
  store; `setup`, the command that installs the dependencies, the file's `setup` when left out;
  `keep`, how many stores of the repo stay, 2 when left out; `invalidate`, path globs of files
  that rule a store out as a hit when they differ from the store's, such as migrations the store's
  setup applied, so the review's setup runs on top of it instead and must bring them up to date
  (a near miss); `archive`, folders under `/workspace` the setup fills with many small files, such
  as `head/app/node_modules` or a Go module cache, which the store keeps together as one compressed
  archive; and
  `prune`, `true` to drop from those folders, before archiving, what no review runs: JavaScript and
  CSS source maps, packages' `__tests__` and `__fixtures__`, Go modules' `_test.go` files and
  `testdata` in the module cache (Go never builds them for a module that imports them), and Mach-O
  and Windows binaries, which a Linux environment can't run. Check that the repo's tools still run
  from such a store before relying on it.

A review of a repo on a provider that has no environment file writes the repo's starter file when
the config names the image for it:

```toml
[review]
default_image = "registry.example.com/example-org/review-image:1"
```

The review writes the repo's file in eevee's folder, as `whooper env init` does:
for each ecosystem whose lockfiles the default branch holds, a setup step, the registry's public
hosts in `setup_network`, and a `store`, which the next store sync builds ([Dependency
stores](#dependency-stores)). It adds the repo's table when it has none, with a comment saying
Whooper added it, and makes Whooper's clone of the repo when it has none, then sets up by the file. The review's log and `run.json`'s `environment_generated`, which the review's page shows,
say `Generated an environment for owner/repo: check it, <path>`, and what else it added. The file's
`generated` key, which Whooper takes out before eevee-env reads the file, says Whooper wrote it, and
that a private registry's host and token are for you to add (`setup_network` and `setup_secrets`), since
no lockfile shows one. Whooper writes the file once: a later review reads it as you left it. While the file holds `generated`, a review
whose setup fails says so, naming the file, and fails as any setup does; it never moves to this Mac.
Delete the key once you checked the file. So that such a repo's PRs are reviewed at all, a round,
`whooper request`, and the queue take a PR of a repo without a table while reviews run on a provider
and `default_image` is set, for the reviews `[review] auto_environment` names: `"asked"`, the
default, takes only a review someone asked for, by `whooper request` (the page's Request a review),
a rerun, or a Slack ask, with its retries after a failure, and drops a plain GitHub review request
as before, so a repo is set up on
the first review you ask for and its requests are reviewed from then on; `"all"` takes every review
request too. Without `default_image`, and on this Mac, they drop it as before. Without `default_image` a
review of a repo without an environment file fails at once, naming the repo and the setting. As soon as the snapshot its environments start from is known, the dependency store's
on a hit, else its own once the setup has taken it, the review opens its sandbox: one
environment from that snapshot, made on a thread of its own while this Mac writes the prompt and
starts the steps, with the checkout from the store and the `start` command run there once, side by
side with the checkout and with the list of what git doesn't track in the checkouts, which the
steps' copies take: so the `start` command can't count on the checkouts or the store's unpacked
folders, and what it writes in a checkout may be missing from a step's copy (a database whose
files the setup left in `/workspace/.db` meets neither). Creating it takes about half a
minute, so a repo with a `store` asks for it from its newest store as the review starts, before
the fetch and GitHub's reads, as most reviews start from that store; a review that starts from
another, or tops one up, or sets up from the image, deletes it and asks for its own. The
agent and every step that runs the PR's code then use it (eevee's `ProviderPlacement::environment`),
so a review restores its snapshot once rather than once per step. It reaches the agent's service
and `work_network`, has `work_resources`' CPUs and memory, and holds only the agent's login
secret, which the provider holds (eevee's README, Logins) and the steps' commands, the `start`
command, and the teardown run without (`env -u`); the `start` command, where the provider can keep
a command's stdin open, stays running until the review ends, so what it leaves running ends with
it; the head's and merge base's checkouts are at `/workspace/head` and `/workspace/base`,
and the run directory, with its inputs and the skills the review loads, at `/whooper/run`, which
the prompt names. A sandbox that doesn't open, which the review's log says, leaves the agent and
each step to make an environment of its own from the snapshot, as before. A Devin agent runs in
the sandbox as an eevee session (`src/agent/session.rs`), whose output eevee's redactor there sends
back a line at a time, so the review's activity shows its tool calls as it runs
([A review's steps and their logs](#a-reviews-steps-and-their-logs)), and whose files in `/whooper/run` come back as
it ends through the same redaction as a one-shot run's; one that can't start, as when Devin's ACP
server offers no bypass mode, leaves the review to `devin -p`, saying so in the review's log. A
Claude or Codex agent runs there as a session too, at its `review_level`: Claude's in auto mode by
default, Codex's on its app server in its sandbox, where what either asks to run beyond what its
mode allows is declined at once, as their one-shot runs refuse it, since nobody answers there.
A session has no structured output, so Claude's prompt there has it write `findings.json` in the
run directory, as Devin's and Codex's do; its cost line is one per turn, from each turn's result,
and Codex's tokens and commands come from the app server's notifications. For
the session eevee gives `/workspace` to its agent's user, uid 10001; each step's copies go back to
that step's user as it starts, before its prompt, and once it ends, which stops every process of
that user, root takes `/workspace` back (Linux clears any setuid bit as a file's owner changes),
which walks every file there, about 5 s per 100,000 files, so root's commands there, such as git's
in a step's copy, which refuses a repository another user owns, run as they did when the agent ran
as root. A sandbox the provider
stops while the review runs, which CoreWeave does without a reason, most often when it ran out of
memory, ends the step that ran into it as not measured ("the provider's sandbox stopped during this
step"), and the agent beside it without findings; the review says so in its log and the agent's
activity, deletes it, opens a new one from the same snapshot, with the `start` command run there,
and starts the agent again there, once, with the step's file, and the steps after it run there too.
That happens once a review: a second stop during the agent fails the review saying "the provider's
sandbox stopped during the agent step" (or the step that ran into it), with `work_resources` to
raise, and one after it leaves the steps after it each an environment of its own. Once the sandbox
opens, Whooper runs `true` there before any step or the agent uses it, so one the provider stopped
as it opened is replaced the same way ("the provider's sandbox stopped as it opened; starting a new
one") rather than found only after test-gaps' minutes there; and a stop a step beside the prompt's
writing ran into, such as connections, is replaced before the agent starts. The steps share the
sandbox's CPUs, memory, and databases with the agent and each other, and the agent, which works
in `/workspace/head`, could reach the steps' copies of the checkouts, which it isn't told about.
The steps' commands run the PR's code beside the agent's login, so each step's commands run as a
user of its own, uid and gid 10002 for connections, 10003 for test gaps, 10004 for mutation, and 10005 for
examples (eevee's `user::as_user`), without the login's variable (`env -u`): the
agent, run once, and eevee's steps there run as root, a Devin agent's session as eevee's agent user,
uid 10001, and Linux keeps another user from reading their `/proc/<pid>/environ` and from root's
and that user's files, the agent's login file among them. Each step first
checks that in the sandbox (eevee's `user::apart_check_among`, run as root): when its user could
read root's, eevee's agent user's, or another step's user's variables, or a login file or another
step's user's file, the step runs nothing there and says why in the review's log. Once a step ends,
every process of its user is stopped (eevee's `user::stop_user`), such as a server the PR's tests
started and left running, and its copies and home go. Each step's user owns its copies of the checkouts
(`/workspace/.whooper-steps/<step>`), its scratch folder beside them, whose files it puts and
packs itself, so root never changes the owner of a file the step's user could have linked to one
of root's, and a home of its own, made afresh as the step starts,
`/tmp/whooper-step-<uid>-<sandbox>`, with Go's build cache, npm's and Bun's caches, and its temporary folder
(`HOME`, `XDG_CACHE_HOME`, `GOCACHE`, `npm_config_cache`, `BUN_INSTALL_CACHE_DIR`, `TMPDIR`, unless
the step sets them), which no other step shares; it reads the installed dependencies, which stay
root's (the folders a store's archives unpack to in `/var/tmp` included), and reaches the
databases the `start` command left running over their ports. Before a step's first copy, nothing
in `/workspace` down to three folders deep but the steps' copies stays writable by others, which
a provider may make `/workspace` itself, so the PR's code can't replace a folder the agent, as
root, uses, such as a cache's; the step fails when something there still is. So the
steps don't reuse a build cache the setup or the agent filled under `/workspace`, and a
`node_modules` folder's caches (`.vite`, `.vitest`, `.cache`) aren't linked into a copy. The
steps' output still comes back without eevee's redaction. A review at `full` already runs the
PR's code beside the login, through the agent.

Since they share its memory, the sandbox runs one heavy Go command at a time (`src/review/go_lock.rs`):
compiling one large generated package took 14 to 20 GB, so test-gaps' `go test` beside the agent's own
`go test -race` of a package that imports it ran a 32 GiB sandbox out of memory. As the sandbox opens,
root replaces the `go` on its `PATH` with Whooper's, which every caller reaches whatever its `PATH`:
the agent, each step's user, and a command run through the image's `flox activate -- CMD`, which runs
CMD with the image's tools. The `go` it replaced, such as the image's version picker, runs as before
from `/usr/local/libexec/whooper-go/go`. `go build`, `test`, `vet`, `install`, and `list -export`
each hold an exclusive `flock` on `/usr/local/libexec/whooper-go/lock` while they run, and one that
waits for it says `whooper: waiting for another go build in this sandbox` on stderr; a Go command
such a command starts, such as a test that builds a helper, doesn't wait, nor does `go run`, which
holds whatever it runs, such as a server left running. A wait counts against the waiting command's
own limits only: the agent's command takes longer. test-gaps goes first, since the agent reads its
`test_gaps.json`: with Go in the diff it takes the lock, as root, before it makes its copies, and
holds it from before its first Go command (`go list` included) until its `go test` ends, or it fails,
times out, or stops, its own Go commands passing through; the review starts the agent once the step
holds the lock or says it won't, or after 30 seconds. If the lock stays busy for a minute, the step's
Go commands wait for it in turn, and its time limit includes the wait. Every Go
command there gets `GOMEMLIMIT`, a quarter of `work_resources`' memory (8 GiB of 32 GiB), unless its
caller set one, the tests it runs included: at 8 GiB that package's compile peaked near 11 GB rather
than 18, in about twice the time. Every Go command there also sets its `oom_score_adj` to 1000, the
most, which needs no privilege and which the compilers, linkers, and test binaries it starts inherit,
so if the sandbox runs out of memory anyway the kernel's OOM killer takes a Go build or test rather
than the agent, the `start` command's databases, or the provider's own processes; nothing else's is
lowered. On CoreWeave that isn't enough: a sandbox is a Kata VM whose kernel has about 1.4 GiB
more memory than the sandbox's limit, and the host stops the whole VM, its container exiting 255 and
later commands failing with `Container does not exist`, once the VM uses more than the host allows,
with no OOM kill inside it. A heavy Go build fills the sandbox to its limit with page cache, of the
build cache and test binaries it writes, beside a 10 to 13 GB compile, and the guest's own memory,
which grows with the files it holds, likely tips it over: measured on 2026-12-22 on 32 GiB
sandboxes, two of three that built Go or made files while at their limit died 12 and 15 minutes in,
while two that only read or wrote big files there lived 20 minutes, and one with a million new files
and memory to spare failed every command with `Too many open files in system` instead. So as the sandbox
opens, root also starts a memory guard there (`GUARD` in `src/review/go_lock.rs`), which checks the
sandbox's cgroup every 2 seconds: above three quarters of its limit it drops the page cache of
every file of 64 KiB or more in `/tmp`, `/var/tmp`, `/root/.cache`, and `/workspace`, which the
kernel reads again from disk when wanted (at most once per GiB the sandbox grows since), and above
seven eighths after that it stops the Go process using the most memory, as the OOM killer would at
the limit, when that holds a sixteenth of the limit or more (2 GiB of 32), such as a large
package's compile, since stopping a small one frees little; the failed Go command it was part of,
the agent's or a step's, says `whooper: the sandbox's memory guard stopped compile of <package>
...` on stderr as it ends, and test-gaps leaves out the package whose build it stopped, saying so.
Held to it, a whole build of that monorepo's main service, which reached the limit unguarded, peaked
at 24.9 GiB. A sandbox
without `flock`, or whose commands don't run as root, keeps its `go`, with neither; the guard needs
only root and a cgroup memory limit.

The agent runs at the `review_level` its table says, as here (`full` on Devin when left out). At
`auto`, Claude Code's and Codex's default, it starts in
`/workspace/head` and may write there and in `/whooper/run`, where it writes its findings, and
nowhere else (Claude's `--add-dir`, Codex's writable roots). `full` stays your choice: the agent
then runs every command it asks for in the environment, which holds its model login, so a prompt
injection in the PR could send that login to a host `work_network` allows; a review or swarm
warns of that once as it starts there, not every command, so the page's status reads don't. [Whooper's deny list](#what-reviews-and-fixes-may-not-do), which guards this Mac,
doesn't apply there. A review that eevee can't run there as Whooper needs is refused before anything is
made, naming the CLI, the level, and what to set: `ask`, whose approvals nobody in an environment
can answer, and Devin at `auto`, which eevee gives no folder but the one it starts in, so it
couldn't write its findings (set `[agents.devin] review_level = "full"`).

The agent reads GitHub with `gh` and `ask-read`, which reach the review's broker on this Mac through
an eevee socket bridge, for the same allowlisted reads as here; `ask-read pr`, whose checkout is on
this Mac, is refused, and the prompt points the agent to `ask-read git` instead, for a stack's other
PRs and, in a review that carries drafts, for what changed since the previous review's head, which
the environment's repository, holding only the head and the merge base, lacks. The audit log
(`github-reads.jsonl`) keeps what each read asked for and what came of it, but none of what the
environment sent. A review fails when that bridge breaks (eevee's `Outcome.bridges_failed`). What
the agent writes in its run directory (`findings.json`, `overview.json`, `log.md`, `examples.json`,
`whooper_examples_test.go`) comes back once it ends.

The test-gaps, examples, and mutation steps, which run the PR's code, and the connections step,
whose language servers load it, run in the review's sandbox (`src/review/env_step.rs`), each in
copies of the checkouts of its own, `/workspace/.whooper-steps/<step>/head` and `base`: git
worktrees of the commits the checkouts have, so what the agent or another step changes isn't in
them, with what git didn't track there when the sandbox opened, but not what the agent left there
since: a virtualenv, and what is already a link, such as a dependency store's unpacked folder,
linked from the checkouts; a `node_modules` of the copy's own, with each package linked from the
checkout's, but for a workspace package's link, kept as it is so it leads to the copy's package;
the rest, such as assets the setup built, which Go's
`//go:embed` won't take through a link, copied. The copies go when the step ends.
The linked folders are the checkouts' own, so what the agent changes in them a step sees. Each reads the run
directory and the checkouts' committed files on this
Mac, which hold what the environment's checkouts hold, and runs each command, such as `go test`,
`gremlins`, or `node lib/ts-callers.mjs`, in its environment, with the paths of this Mac's
checkouts and of its scratch folder given as the environment's, and its scratch folder's files and
folders put there before each command and brought back after it. The test-gaps, examples, and
mutation steps' time limits (the test-gaps step's `[review] test_gaps_minutes`) start once their environment is ready, so restoring the snapshot and
the `start` command don't count against them. The mutation step runs gremlins there with a `git`
and a `go` first on `PATH` that answer two of its commands: the environment's repository holds the
head and the merge base without their history, where git finds no merge base, so `git diff
--merge-base <merge base>` runs as `git diff <merge base>`, the same diff, since Whooper already knows
the merge base; and `go mod download`, which needs the modules' zips that a setup may delete to keep
the snapshot small, and the network the environment lacks, does nothing, since the setup already
fetched the modules. gremlins also gets `GOROOT`, the Go that `go` runs in the folder it starts in:
it tests each change in a copy of the module in a temporary folder, where a `go` that picks its Go
by the nearest `.go-version`, as the review images' does, would find none and run its default Go.
gopls runs there for the whole step, spoken to
over its stdin, which the provider must keep open. The connections step makes its environment only
for a diff with Go, JavaScript, or TypeScript files, and doesn't wait, as a local review does, until
fewer than 2 reviews run gopls or TypeScript on this Mac; its name search, `git grep`, reads this Mac's
checkouts. The fetch, the
checkouts on this Mac, GitHub's reads, and posting stay on this Mac; the repo's own
setup and teardown scripts don't run, the environment file's commands taking their place; and the
review runs one session. The setup and the agent share the review's time limit,
`[review] timeout_minutes`: the agent's run gets what the setup left, eevee's `setup_timeout` for
its own setup at most of that. The setup environment, from its create to its snapshot, may take at
most 20 minutes of it, so a setup that hangs, as when the provider never answers a command, fails
the review then, saying what it was doing, rather than taking the whole limit. The watchdog sees nothing inside the environment, so an agent step
counts as active while it runs, and the review's time limit ends it.

Every environment carries the labels `owner` (a hash of Whooper's state folder's canonical path),
`product=whooper`, `run=<run-id>`, `phase` (`setup`, `sandbox`, `review`, `connections`,
`test-gaps`, `mutation`, or `examples`), and `job=review`. `run.json`'s `place` names the provider; the environments that may
still live, the agent's included while it runs, and the snapshot, each until its delete succeeded,
a failed delete being noted in the review's error output; and what ran where (`ran`, such as
`{"setup": "provider", "connections": "provider"}`; `connections` is "this Mac" for a diff with no Go,
JavaScript, or TypeScript file, whose name search makes no environment), which a section Whooper adds
to `log.md`, Where this review ran, says too. whooper-status and whooper-reviews give each review
`provider`, the provider `place` names, which a review writes as it starts there, else null; the page marks
such a review, of a PR or of local work, with a cloud and the provider's name at the start of its
row's details line, "☁ CoreWeave", as in its entry on the page of a cause that holds it back, and of
its header's, "☁ Ran on CoreWeave".

Reviews run all on this Mac or all on the provider, never mixed, so a round on a provider runs
`[review] provider_parallel` reviews at once (5 by default, at most 32), whatever this Mac's load:
size it to your team's quota there, as each review holds a setup environment, then the agent's
and one for each step that runs the PR's code, each at its environment file's `resources` (8 CPUs
and 16 GiB unless it says otherwise). A create the provider
answers `no_response`, as CoreWeave's provider does when neither a sandbox nor the second one it
starts beside it after 90 seconds reached running within 3 minutes, deleting both, or when its API
was briefly unavailable, is tried twice more, after 5 and then 15 seconds, with the same
idempotency key, so a provider that left the first create's environment starting hands it back and
waits on it, and CoreWeave's, which deleted it, starts over:
Whooper does this for the setup environment, within the setup's 20 minutes, and each step's,
within 10 minutes of its first try, and eevee for an agent step's (three retries). Reviews never move to this Mac when the provider fails. A provider that answers `quota`, to Whooper's create of the
setup environment or, after eevee's three retries, to an agent step's, has no room: the review
isn't a failure and counts none toward its 3 at a head. It writes `waiting.json` with the cause
`provider_full`, goes back on the recheck list, and whooper-review exits 75; the round starts none
of its remaining reviews, which wait for the next round with that cause, and each of their rows
says `held: the provider has no room`. The next round tries them again. Whooper asks the provider
nothing before a review to check for room, since another client could take it in between. A step
environment (connections, test-gaps, examples, mutation) the provider has no room for only leaves that step out,
as any failed step does. The review's end deletes what the provider still lists of the run's
environments, and its own setup snapshot, a near miss's or a miss's (a review that started from a
dependency store made none): a snapshot of 4 GB kept 14 days for each review filled CoreWeave's
room for snapshots (`CWSANDBOX_FSS_QUOTA_EXCEEDED`). When an ask or a swarm agent uses it as the
review ends, as `review-local-work --swarm` has its agents do, it stays until the last of
them ends, which deletes it. An ask or a swarm agent about the review later sets the review's
environment up again at its first message ([Asks on a provider](#asks-on-a-provider)), and keeps
that snapshot for the run's later asks, which `run.json`'s `place` records with the image's `PATH`
the setup saw (`snapshot_path`), when it was made (`snapshot_at`, Unix seconds), its size
(`snapshot_bytes`), and when an ask last started from it (`snapshot_used_at`). Remove deletes it,
and so do `whooper clean --run <run-id>`, eevee's `[stores] budget_gb` eviction
([Dependency stores](#dependency-stores)), and, once it is older than `[ask]
provider_snapshot_days` (14 days by default), `whooper clean --yes`.

A provider that answers a snapshot with no room for it (a `quota` error), a review's or an ask's,
has eevee delete the stores on that provider past their repo's newest that nothing uses, least
recently used first, then Whooper the setup snapshots runs keep for their asks, until they free the new one's size (when unknown, the largest snapshot it knows), and try the
snapshot once more; the log says what it deleted. It never deletes a store or a snapshot a running
review, swarm agent, or ask uses, a store used in the last 10 minutes, or a repo's newest store. A
second `quota` error ends the review as no room does, for a later round. A stop, a round's or Prompting Time's, gives the review 4 seconds before a SIGKILL ends
it with its provider, so the stop also starts `whooper clean --run <run-id>` in a session of its
own, which the SIGKILL doesn't reach: it deletes the run's environments, as the provider lists them,
and its snapshot, within 30 seconds, waiting up to 10 seconds for the review to end so what it made
as it stopped goes too, and logs to the run's `provider-cleanup.log`. `whooper clean` lists what
reviews, swarms, and asks that no longer run left on the provider, by `run.json` and by the
provider's list of Whooper's labels, with the setup snapshots older than `[ask]
provider_snapshot_days`, or that `run.json` records without `snapshot_at`, and says how many younger
ones it keeps; `whooper clean --yes` deletes them, keeping in `run.json` what it couldn't delete,
and leaves a run alone while a swarm agent or an ask uses its snapshot. A provider it can't reach
fails the command once the rest of its summary is printed.

#### Dependency stores

A repo whose environment file names a `store` gets dependency stores: snapshots on the provider of
its default branch's checkout after the store's setup installed its dependencies there. A review
whose PR fits one starts every environment from it, with no setup environment, setup command, or
snapshot of its own, which saves the minutes a full install takes.

eevee owns the stores for every product on this Mac (eevee's README, "Stores on a machine"): their
index, `~/.local/state/eevee/stores/index.json` (or under `$EEVEE_STATE`), the environment files,
the builds, and eviction, with its settings in eevee's config:

```toml
[stores]
build = "coreweave"                       # the provider stores are built on
budget_gb = 50                            # stores and products' kept snapshots, together
remote = "https://github.com/{repo}.git"  # where eevee clones each repo from, its own clone
```

Whooper finds the store each review starts from, checks the head and the merge base out over it,
says what each review found, and tells eevee what its runs use and which setup snapshots they keep
for their asks (`<eevee state>/stores/usage/whooper.json`).

- **Building.** `whooper run` runs `whooper store sync` as it starts and every 15 minutes, which
  tells eevee what Whooper's runs use and keep and runs eevee's sync (`eevee-env store sync`, run
  as `whooper eevee-env`, so no other program is needed). For each repo whose file names a `store`,
  eevee reads the default branch's newest commit on the remote, through its own clone, and the git
  blob IDs of the files `lockfiles` and `invalidate` match there, and, when no store of the same
  recipe (the image, the setup, the lockfile globs, and the archives) has those files, starts a
  build in a session of its own, which outlives `whooper run`'s restarts, one per repo at a time. A
  build makes a setup environment of the file's image, with `setup_secrets` and `setup_network`,
  checks out only the default branch's commit, at `/workspace/head`, with its `.git`, runs the
  store's setup in `/workspace` (steps install every project; a command gets `EEVEE_STORE=1`), so
  a setup it shares with reviews installs everything a typical review needs rather than what one
  PR changes, checks that no secret's value is left there, and snapshots
  `/workspace`. Stores are built only from merged code on the default branch, never from a PR's, so
  a PR can't put anything in a store another review starts from. A failed build of the same
  lockfiles is tried again after 6 hours. `whooper store rebuild <owner/name>` builds now;
  `<eevee state>/stores/repos/<owner>/<name>/build.log` keeps the last build's output.
- **Using.** A review takes the newest store of its recipe on its provider when, for each file the
  PR changes and each lockfile name, the lockfile of that name nearest above the file (in its
  folder, else the folder above, up to the top) is the same at the PR's head as in the store, and
  no file `invalidate` matches is one the PR changes or, in the project of such a lockfile, one
  that differs between the store's commit and the head, such as a migration the default branch
  added after the PR branched, which the store's setup applied (a file's project is that of the
  innermost lockfiles above it, so one at the top of the repo, such as for its lint tools, holds
  only the files no other's folder does); else it is a near miss (below). Since
  the PR changes none of those lockfiles, the merge base has the same ones, so the dependencies the
  store holds serve its checkout too; what a setup installs inside a checkout, such as
  `node_modules`, is in the head's alone, as with a review's own setup. Each environment of the
  review's, the agent's and each step's, and its asks' and swarm agents', is made from the store and
  first checks out the head over the store's checkout, keeping the files the setup added that git
  doesn't track, such as `node_modules`, and the merge base as a worktree at `/workspace/base`,
  from a pack of the objects they hold that the store's commit lacks, made on this Mac from the
  repo's clone. A PR whose pack would pass 48 MiB is a near miss. The review's log, `run.json`'s
  `place.store`, `setup.log`, and `log.md`'s "Where this review ran" say which it was, and why a
  store didn't fit, such as `store: near miss, frontends/app/bun.lock changed (topped up in 41 s)`;
  the prompt gets what the store's setup printed.
- **Near miss.** When a store of the recipe exists but none fits, the review's setup environment is
  made from the newest, rather than from the image: the head and the merge base are checked out
  over it, its archives unpacked, and the environment file's `setup` runs on top, with the store's
  commit in `WHOOPER_STORE_COMMIT`, so installs fetch only what changed and migrations apply only
  the new ones; then the archived folders become
  archives again and the review snapshots `/workspace`, as a review without a store does, and each
  of its environments, asks' and swarm agents' too, unpacks them first. The store itself is never
  written: only the setup environment's copy changes, so one PR can't change what another review
  starts from. So `setup` must work on top of what the store installed: package installs (npm,
  pnpm, yarn, bun, `go mod download`, `uv sync`, pip) already do, but a step that makes something
  from nothing, such as initializing a database's data folder, must check first whether it is
  there, and migrations must cope with a database a few migrations ahead of the merge base, such
  as by recreating it when `git -C head diff --name-status "$WHOOPER_STORE_COMMIT" <commit> --
  <migrations folder>` shows more than added files, where `<commit>` is the one whose migrations
  the setup applies: `HEAD` for the head's, which also catches the PR's own edits to them, or
  `"$(git -C base rev-parse HEAD)"` for the merge base's. A setup that doesn't, such as one
  whose migration tool skips versions it already applied, succeeds and leaves the store's copy of
  a migration the PR edits, so check an environment file's setup for this when it names `invalidate`. A setup that fails on top of the store runs
  again from the image, and the review's log says why (`store: the top-up failed, so the setup runs
  from the image: ...`) in what is left of the setup's 20 minutes, so such a setup costs the
  top-up's time but no review. A repo with no store of the recipe yet, as after you change the
  environment file's store setup or while that recipe's first build fails, tops up its newest store
  of an earlier recipe of the same image (`store: near miss, no store of the environment file's
  recipe is built yet, ...`); one with none sets up from the image, as before
  (`store: miss, none is built yet`).
- **Evicting.** After each sync and build, eevee deletes a repo's stores beyond `keep`, least
  recently used first, and those of an old recipe, or of a repo with no environment file or whose
  file reads without a `store`; then, while the stores and the snapshots products keep, such as
  the setup snapshots Whooper's runs keep for their asks, take more than `[stores] budget_gb` (50
  when left out), the least recently used stores across repos, and then it asks each product to
  delete its least recently used snapshots that nothing uses, which Whooper does at the end of
  its sync. The budget covers both, since a provider's room for snapshots is one: set it below
  that room. A snapshot whose size wasn't measured counts as the largest one known. A repo whose
  environment file doesn't read, as while you edit it, keeps its stores, which still count against
  the budget, until the file reads again. It never deletes a store a running review, swarm agent,
  or ask started from, one used in the last 10 minutes, or a repo's last good store: its newest,
  and, until a store of its recipe now is built and recorded, its newest of an earlier recipe, so
  a rebuild that fails leaves its reviews that store to top up. `whooper clean` and Remove never
  delete a store.
- `whooper store status` lists each repo's stores (commit, provider, size, when built and last
  used, snapshot) and its build, as `eevee-env store status` does, and how many of its reviews in
  the last 7 days started from a store and how many topped one up.

A provider restores a snapshot file by file: on CoreWeave a 4.5 GB store whose `node_modules` and
Go module cache held 540,000 files took 3.5 to 7 minutes to restore, where one file of the same
size took 32 seconds, and a review makes several environments from it. So the store's build keeps
the folders `archive` names as one tar, compressed with zstd when the image has it, as both review
images do, else with single-core gzip, which took twice as long to unpack and four times as long
to make; eevee-env does the same (a store built before eevee compressed them keeps one plain tar a folder until it is
rebuilt), and each environment unpacks them first, into a folder of
its own in `/dev/shm`, which is in memory, linked from where they were, when it has room for them
with a quarter to spare: 3.7 GB took 4 seconds there, and 192 seconds unpacked in place. Without
that room it unpacks them in place. git in the head's checkout ignores the links. The unpacked
folders take that much of the environment's memory, so size `resources` for a near miss's setup.
In a step's own environment and an ask's, of which no snapshot is taken, the merge base's worktree
goes in `/dev/shm` too, linked from `/workspace/base`, when what is left there holds it with a
quarter to spare: 30,000 files took 1.3 seconds there and 11.6 in `/workspace`, and take about
0.5 GB of the environment's memory. Those live minutes; the review's sandbox lives the whole review,
and the agent's and the steps' builds there can take most of its memory (a large Go package's
compile took 14 to 20 GB of 32 GiB; they run one at a time, each with GOMEMLIMIT a quarter of the
sandbox's memory). The test-gaps step and the agent start once the sandbox opens, which waits for
the unpack: a work repo's 4.7 GB of archives took 88 to 237 seconds on the sandbox's disk. So the
sandbox unpacks them, and the merge base, in memory too when the archives' folders, unpacked, take
at most a quarter of its `work_resources` memory (eevee-env notes their size beside a compressed
archive); larger ones unpack in a folder of their own in `/var/tmp`, on its disk,
linked from where they were (in place when `/var/tmp` isn't there), with the merge base in
`/workspace/base`: the sandbox opens more slowly, and its memory goes to the builds. The test-gaps
step's activity says how long the review waited for its sandbox, when a second or more. git in the head's repository compares only a file's size and modification
time with its index (`core.checkStat=minimal`, `core.trustctime=false`), since a restore gives every
file a new inode and change time and git would otherwise read all of them again to check out over
them (0.6 seconds against about 10). It would miss an edit made in the same second as the file's
last write that keeps its size, which a checkout written before anyone edits it doesn't meet.

<state>/stores/index.json records the stores. A store is a provider snapshot, so it needs nothing
but the `snapshots` capability every review on a provider needs already.

#### Swarms on a provider

With `[whooper] swarm = "<provider>"` in eevee's config, or its `default`, each swarm agent
([Try to break a PR](#try-to-break-a-pr-swarm-mode)) runs in an environment of its own on that
provider, as a review's agent step does, by the same rules: the repo's environment file is
required, and a swarm of a repo without one is refused before any agent starts, as is one whose AI
can't run there at its `review_level` (`ask`, or Devin at `auto`); the environment reaches only
`work_network`'s hosts, holds only the agent's login secret, and starts the repo's `start`
command before the agent; and the agent runs in `/workspace/head`, with the merge base at
`/workspace/base` and the review's record at `/whooper/run`, at its AI's `review_level` (`full` on
Devin, with the same warning a review on a provider gives). Its answer comes back only through
eevee's redaction, and nothing else of the environment does. Its environments carry the labels
`owner`, `product=whooper`, `run`, `job=swarm`, `angle`, `ask`, and `phase` (`setup` or `swarm`).

A swarm's agents start from one setup snapshot: the review's, when `review-local-work --swarm` with
reviews on the same provider has it left for them, a dependency store that fits the PR, or one an
earlier ask or agent of the run kept; any other swarm makes its own, as a review would now, in a
setup environment of the first agent's, topping up the repo's newest dependency store (falling back
to the image when that fails) or from the image, while its other agents wait for it, and `run.json`
keeps it for the run's later asks; what that setup prints goes to `swarm-setup.log`, beside the
review's `setup.log`, which the prompt names. When that setup fails, the agents that waited for it fail with its error rather than
run it again; a later swarm tries again. A snapshot `run.json` still records from a review that
was killed before Whooper recorded its image's `PATH` is deleted, and the swarm makes its own.
`run.json`'s `place` records the snapshot and the processes that use it, and `ran` records
`"swarm": "provider"` (and `"swarm setup"` when the swarm made its own); each agent takes itself
out as it ends, and the snapshot stays for the agents' follow-ups. The setup and the agent share
the agent's time limit. A stop of an agent's ask starts `whooper clean --run <run-id> --ask <n>` in
a session of its own, which deletes that agent's environments within 30 seconds. `whooper clean`
leaves a run alone while a process uses its snapshot, and deletes what a killed agent left once
none does.

A swarm's agents run all on the provider or all on this Mac, never some of each, as a review's
steps do: an agent the provider has no room for fails, saying so, and Retry asks again there. A
follow-up in a swarm agent's conversation is an ask, which runs there too, resuming the agent's
session with its changes to the checkouts ([Asks on a provider](#asks-on-a-provider)).

#### Asks on a provider

An ask runs where its review ran ([Ask about a review](#ask-about-a-review)): a new conversation
about a review whose agent ran on a provider (`run.json`'s `place.ran.agent`) is a chat that runs on
that provider, which `whooper show --asks` lists with `"provider"` and `"ask"`, the ask number its
environments' labels carry. A swarm agent's conversation runs where the swarm ran, each later message
where its first did, which that ask's record names as `place`, such as `"place": "coreweave"`. The fix
conversation ([Fix the comments](#fix-the-comments-fixes)) and a change capture's run on this Mac: the
fix agent pushes with your git login, which never goes into a provider's environment, and a capture's
frames are read from this Mac's checkout. `[whooper] ask` in eevee's config moves no ask; while it
names a provider, `whooper ask --fixes` is refused, saying the fix conversation runs on this Mac only.

A conversation runs as one agent session in an environment from the review's setup snapshot, as a
swarm agent does. A review deletes its own snapshot as it ends, so the first message about it
starts from a dependency store that fits the PR, as a hit's review did, or sets the review's
environment up again, from one kept for the run's asks, topping up the repo's newest store as a
near miss's review does, or from the image as a miss's does, and keeps that snapshot for the
run's later asks; the chat shows it as it goes ("Setting up the review's environment again, about 4
minutes: ..."), with the time the review's own setup took. Each runs after the repo's `start` command, reaching only `work_network`'s hosts and
holding only the agent's login secret, with the review's record at `/whooper/run` and the checkouts
at `/workspace/head`, where it starts, and `/workspace/base`. It runs at level `full` on every AI, the
environment being what bounds it, as a review at `full` there (Devin's ACP server in bypass mode; a
swarm agent's conversation at its AI's `review_level`, as the swarm agent ran). It reads GitHub with
`ask-read` through its reader's bridge; Whooper's own tools, which a chat on this Mac calls, don't
run there.

`whooper run`'s host holds a chat's session between messages, as it does a chat on this Mac. The
first message waits for the environment to start, about 30 to 60 seconds on CoreWeave, and the chat
says "Working in an environment on provider <name>, which stays while the conversation goes on."; a
follow-up goes to the live environment and takes a few seconds plus the agent's own time, and one
sent while a turn runs waits in the chat's queue. A swarm agent's conversation, which isn't a chat,
lives in a host process of its own, `whooper ask <run-id> --host <thread>`, which each of its
messages talks to over a socket in your temporary folder, named in `asks/<thread>.host.json`
(`<thread>` is the number of the conversation's first ask; the host writes what it says to
`<thread>.host.log`), and which exits a minute after the pause below.

After `[ask] provider_idle_minutes` (15 by default, at most 1440) without a message, or a Stop, the
conversation's session closes: the agent stops, and what it needs next time comes back to Whooper's
state before its environment is deleted, for a chat into its folder, `chats/<id>/provider/` (a swarm
agent's conversation's into the run's `asks/` folder, as `<thread>.state.tar.gz` and
`<thread>.workspace/`):

- `state.tar.gz`: the CLI's session, never with its login (eevee's README, Session carry).
- `workspace/`: what the agent changed in the checkouts, as `head.patch` and `base.patch`,
  binary `git diff`s of each checkout's files, untracked ones included and ignored ones, such as
  builds, left out, against the snapshot's, which a command run as the agent writes before each
  save and eevee reads back through its redaction.

The next message resumes the session in a new environment, which takes as long as the first
message's start: a command records each checkout's files as the snapshot has them and applies the
patches. eevee also saves both a second or so after each answer, so an environment lost mid-answer
costs only that answer. A message whose provider has no room for the new environment, or ran out of
time starting it, fails, saying so, and leaves the session for the next; a session that can't be
resumed for any other reason starts anew, without the earlier messages, and the chat says so. When
git can't record a checkout's edits, as with a git repository with no commit left in it, or the
patches pass 32 MiB, which leaves the rest of eevee's 64 MiB put for the next environment's other
files, nothing carries, and the chat says, as the session opens again, "The conversation's edits to
the checkouts from before its environment paused didn't carry, so this answer starts from the PR's
head:" and why; the agent is told too, before your message. When either patch no longer applies as
an environment starts, neither is applied; a save of that environment brings that back, so the chat,
and the agent, are told the next time the session opens: "The conversation's earlier edits no longer
applied to the review's checkouts when its environment last started again, so it went on from the
PR's head." Builds, running processes, databases, and what `start` runs don't carry: the new
environment runs `start` again.

`whooper restart`, and the end of `whooper run`, close every chat's session the same way, since
the chats live in `whooper run`'s host: each saves its session and edits, then deletes its
environment. The conversation is kept, with its messages, its agent's session, and its saved edits
to the checkouts, and its next message resumes it. What is lost is the live environment: running
builds, servers, and what `start` started, so the next message waits for a new environment, about
as long as the first message did, and for setting the review's environment up again when its
snapshot is gone. A turn that was running ends with a note, its queue held.

The environment carries the labels `owner`, `product=whooper`, `run`, `job=ask`, `ask` (the
conversation's number), and `phase=ask`. `whooper clean` leaves the run alone while a conversation
uses its snapshot: `whooper run`, for a chat whose session is open.

A message whose conversation can't go on there, as one whose provider eevee's config no longer
names, or whose repo has no environment file, runs on this Mac, in a checkout folder of its
conversation's, and the chat says why; a conversation about such a review runs so from its first
message.

Conversations on a provider from before they were chats become chats as `whooper run` starts, as
those on this Mac do: the host that may still hold one's session is stopped first, which saves it,
and its archive and patches move into the chat's folder, so its next message resumes the session.

#### The review's sandbox stays for its follow-ups

When a review on a provider ends, its sandbox, where its agent and its steps ran, stays for the
follow-ups that come next: the fix agent a review starts on its own (`[fixes] auto`), which starts
right after it, asks, and fixes generated again. It goes once `[review] sandbox_keep_minutes` (10
by default, at most 120; 0 keeps none) pass with no follow-up using it, or at once when you mark the
review done or remove it. A follow-up that starts there, a check that runs there, or an ask's
message counts as use; while a follow-up holds it, it stays. The review asks the provider for the
sandbox's lifetime plus 3 hours, at most the provider's longest, and a follow-up starts there only
while more than its own limit and 5 minutes of that is left.

- **An ask's agent** runs in it, in the review's checkouts, rather than in an environment of its
  own: no restore, no start. It runs as asks on a provider do, at `full`, holding only the agent's
  login, reaching only `work_network`'s hosts; the sandbox holds the login of the AI the review
  ran on, so an ask on another AI, a second conversation at once, or a conversation that resumes
  from its archive opens its own as before. Once its session closes, the conversation's next
  message opens an environment of its own. After the sandbox goes, asks open one from the store or the review's
  snapshot as before.
- **A fix agent** stays on this Mac, since it pushes with your git login, which never goes into a
  provider's environment. Its brief tells it to run builds and tests with `whooper sandbox run --pr
  <n> --repo <owner/name> -- <command>`, which runs them in the review's sandbox (below), and to run on
  this Mac only a check that needs it, such as one in a browser.
- **Before each follow-up** uses the sandbox, what the one before it left goes: the processes of
  its user (the review's agent and steps, an ask's agent, checks each run as users of their own),
  and, for an ask, what was added or changed in the checkouts; build caches, ignored files, and
  the store's dependencies stay. When the follow-up is another than the one before (the review
  itself, whose start command held its services until it ended, counts as one), the repo's
  `teardown` command runs, then its `start` command again, so its databases start as for the
  review. There is no hook to reset a database's data.

Each kept sandbox has a record in `sandboxes/<id>.json` in Whooper's state, and a keeper, `whooper
sandbox-keeper <id>`, a process of its own that runs the repo's `teardown` and deletes it once it is
due, logging to `sandboxes/keeper.log`. Its environment keeps its labels (`owner`,
`product=whooper`, `run`, `phase=sandbox`); `run.json` no longer lists it, and `whooper clean`
leaves it alone while its record holds it. A crash or a restart can't leave one: the provider ends
it at its lifetime, and `whooper run`, as it starts and before each round, starts `whooper
sandbox-keeper --sweep`, which deletes what is past its time, starts a keeper for each record whose
keeper is gone, and, as it starts, deletes the check sandboxes no record names.

#### Run builds and tests in a sandbox: whooper sandbox run

`whooper sandbox run [--fresh] [--pr <n>] [--repo <owner/name>] -- <command> [args...]`, from a checkout
of a repo with a dependency store ([Dependency stores](#dependency-stores)), runs the command on
the provider eevee's config names for `[whooper] review` rather than on this Mac, as a coding
agent's heavy builds and tests should, Devin's and Claude's sessions included. It:

1. makes a commit of the checkout's files as they are, committed or not (what git ignores left
   out), and sends a pack of the objects it holds that the sandbox's head checkout lacks (the
   store's commit, and a review's head and merge base), as a review's checkout from a store does;
2. checks it out in a copy of the head checkout of its own, as a user of its own, with the
   store's installed dependencies linked in, as a review's steps' copies are;
3. runs the command there, in the folder that matches the one you ran it from, with the store's
   tool settings (such as Go's offline module proxy), streams what it prints, with the copy's
   path shown as your checkout's, and exits with the command's exit code (124 past 60 minutes).

The copy and the user's home stay between checks, so what git ignores there, such as `target/`
or `node_modules/.cache`, and the home's caches (Go's build cache, npm's) make the second check
faster; what a check left running stops once it ends. A Cargo home the user can't write, as a
store's, is replaced by one in its home that links the store's downloads.

Where it runs:

- **The sandbox a review kept** for the PR (`--pr`, else the review whose head your checkout's
  HEAD contains), while it is alive. A check waits for a review of the PR that is still handing
  its sandbox over, up to 5 minutes, and for another check running in the same sandbox.
- **Else a check sandbox** of your checkout's own, opened from the repo's newest store with
  `[check] resources` (`{cpu = "8", memory = "16Gi"}` by default), which stays
  `[review] sandbox_keep_minutes` after its last check; `whooper sandbox delete [--repo
  <owner/name>]` deletes it at once.
  `--fresh` opens a new one in its place. Check sandboxes count against `[review]
  provider_parallel` with the reviews running: a check that would pass it waits, saying so, and a
  round's reviews wait for them ("held: 1 check sandbox hold provider slots"). They carry the labels
  `owner`, `product=whooper`, `job=check`, and `check` (a hash of the checkout's path).

Run on this Mac what only it can run, such as a test in a browser or one that needs macOS, and
what the sandbox's image lacks. `whooper check` only runs a review round now: given a command, it
refuses and names `whooper sandbox run`. Measured on CoreWeave from a Whooper checkout, `whooper
sandbox run -- cargo test --test blackbox gaps` took 96 s the first time (a check sandbox opened in 14 s, the build
and 37 tests in 77 s) and 37 s the second (ready in 4 s, tests in 30 s).

## Approvals

The poll's run gets the channel's posts in its prompt and no way to act: Claude gets no tools, and
Devin starts in an empty directory in accept-edits mode, where anything but writing its answer
needs an approval nobody gives. A poll run that passes `[poll] timeout_minutes` (10 by default) is
stopped with everything it started, or kept from starting when the limit passes before it starts,
and the cursor stays put, so the next poll reads the same posts.
slackdump only reads. Review runs hold no GitHub login, read GitHub only through Whooper, and have
every Slack tool denied.
An ask run works like your own Claude Code or Devin session
([Ask about a review](#ask-about-a-review)), but no call runs only because the ask asked for it.
Claude runs with `--permission-mode auto --permission-prompts none`: its classifier approves the calls
it judges safe and refuses the rest. It loads your settings, hooks, skills, and MCP servers as your own
session does; it starts in the workspace's `head`, with the run directory, its tools folder,
`~/.cache/whooper/ask-trees`, and the workspace added. Devin runs in smart mode, on its ACP server or
with `devin -p`: workspace edits run, a fast model runs any other call it judges safe, and whooper ask
rejects each permission request for the rest, with your Devin config as it is. Codex runs in the
workspace-write sandbox a review gets, with its workspace, the run directory, and the Go build cache
writable. Asks hold no GitHub login and read GitHub through Whooper, never with your gh login
or git credentials themselves, so neither can post to GitHub or push
([GitHub access of agents](#github-access-of-agents)), and both shells have `ask-read` and
`ask-setup` first on their PATH. An ask's agent can write to Slack when its mode lets the call run;
its prompt tells it not to unless you ask for it in the conversation, and to say exactly what it
posted when you do. Whooper adds no deny rule; your own settings' deny rules still apply. Only an ask's limit,
`[ask] timeout_minutes` (30 by default), bounds how long it runs. The fix agent alone runs at
`fixes_level` instead: by default `"full"` on Devin and Claude Code, as an eevee session in Devin's
bypass mode or Claude's `bypassPermissions` mode, refused only what [the deny
list](#what-reviews-and-fixes-may-not-do) names, and `"auto"` on Codex. At `"ask"` what its mode
wouldn't run waits for your answer, which Prompting Time confirms; it runs as an eevee session
(Devin's accept-edits mode on its ACP server, Claude's default mode, or Codex's app-server), and its
approvals wait in Whooper's state, `~/.local/state/whooper/approvals/<run-id>/`, as a review's do,
outside every folder the agent's file tools may write. An agent at `"full"`, which asks nothing, can
still write there with a shell command, so it could answer another review's waiting approval; keep
`"full"` off when you rely on approvals of other reviews.
whooper rewrite-places's and whooper explain's runs only read: Claude gets its Read, Grep, Glob, Skill, Bash, WebFetch, and
WebSearch tools in `dontAsk` mode, which denies any call that would wait for an approval, with only
`gh pr view`, `gh pr diff`, `gh pr list`, `gh pr checks`, `whooper ask-read`, and the web tools
allowed by name, git and every Slack tool denied, from an empty folder with `--setting-sources
project` and `--strict-mcp-config`; Devin starts in an empty directory in accept-edits mode with
your Devin config minus its allow rules, plus allow rules for the same commands and deny rules for
git and every Slack tool. `devin -p` would end such a run with no answer at the first call that waits
for an approval, so a `PermissionRequest` hook refuses each one, and a `PreToolUse` hook refuses git,
and the agent goes on without them; whooper request's lookup run on Devin gets the first hook too.
A Slack tool's call still ends the run.
Only Whooper's own commands write to GitHub, with the user's own login, each when the user chooses
to: whooper-submit posts the one review the user chose in a run's `drafts.json`, and an approval of a
run that is not safe to approve only after the user looked and passed `--approve-anyway`; editing the
posted message ([Edit the posted message](#edit-the-posted-message)) edits that review, and
changing its decision ([Change the decision](#change-the-decision)) approves the PR with a new review
or withdraws that approval, each after Prompting Time's confirmation.

## GitHub access of agents

Whooper's own commands use your gh login: sync, the fetches and clones, PR details, the conversation a
review reads (`github.json`), submit, editing the posted message, and changing its decision. No
agent gets it, or any other GitHub login. Every program an agent job runs, and everything that
program starts, holds no GitHub credential: reviews, asks, explain, explain code, rewrite places,
request lookups, and the poll, with `ask-read` and `ask-setup`, and also a review's setup and
teardown scripts and its steps, since those run the PR's code. Whooper sets this up for each of them
(`src/agent/github.rs`):

- `GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN`, and `GITHUB_ENTERPRISE_TOKEN` are removed. A
  Every other variable of Whooper's environment reaches the agent, with the review's own variables
  (`WHOOPER_RUN` and the rest, and what the setup script adds) and those below over it; a Codex
  poll, which eevee runs in a home of its own holding only Codex's login, gets all of it but `HOME`,
  `CODEX_HOME`, `DEVIN_SESSIONS_DIR`, `XDG_CONFIG_HOME`, and `XDG_DATA_HOME`.
- `GH_CONFIG_DIR` is an empty folder gh can't write in, `~/.local/state/whooper/agent-github/gh`, so
  gh finds no account and so not your keychain login.
- git reads Whooper's own config, `~/.local/state/whooper/agent-github/gitconfig`
  (`GIT_CONFIG_GLOBAL`), and not the system's (`GIT_CONFIG_NOSYSTEM=1`). It holds your git name and
  email, for a commit an ask makes in its checkout, and a credential helper that gives git no login
  and says to read with `ask-read pr` and `ask-read git` instead, so none of your credential helpers
  runs, such as `gh auth git-credential` or `osxkeychain`. Whooper's clones fetch over HTTPS.
- `SSH_AUTH_SOCK` is unset and `GIT_SSH_COMMAND=false`, so git over ssh fails, and
  `GIT_TERMINAL_PROMPT=0`.
- `WANDB_API_KEY`, the Forge key Prompting Time's cloud instance gives Whooper, is removed too. A
  review's step on a provider keeps it: the step makes its environment with eevee's CoreWeave
  provider and runs the PR's code there, not here.
- `gh` is Whooper's own, `~/.local/state/whooper/agent-github/bin/gh`, first on `PATH`, which runs
  `whooper ask-read github` with gh's arguments. An agent's shell is often your zsh, whose startup
  files can put the folder of the real gh, such as `/opt/homebrew/bin`, ahead of it, as Devin's shell
  did; so `ZDOTDIR` names zsh startup files of Whooper's own, in `agent-github/zsh/`, which read yours
  (from your `ZDOTDIR`, kept in `WHOOPER_USER_ZDOTDIR`, or `HOME`) and then put Whooper's gh first
  again. A bash login shell's startup files are not covered.

So a `gh pr comment`, `gh pr review --approve`, or `git push` that an agent runs, because it chose to,
because a PR's text told it to, or because the PR's tests do, fails. The agents' own logins, such as
Claude Code's and Devin's, stay as they are.

### How agents read GitHub

Whooper reads GitHub for its agents, with your gh login, and only reads (`src/agent/broker.rs`). Each
agent job but the poll, whose prompt holds Slack posts, gets a reader of its own: the job's whooper
process, which runs with your environment, listens on a Unix socket in `whooper-readers` in your
temporary folder (`getconf DARWIN_USER_TEMP_DIR`), a folder only you may open, while the agent runs, and stops, with every read it runs, when the agent
ends. The agent's programs get the socket and a random pass in `WHOOPER_GITHUB_READER`, and the reader
answers only requests that carry that job's pass. `ask-read`, and so the agents' `gh`, sends its
arguments there; the reader runs `whooper ask-read` with them, outside the agent's environment, and
sends back what it prints and its exit code as it runs. A read that runs over 10 minutes, prints over
64 MB, or whose caller is gone is stopped. Each read goes on a line of the job's audit log, with its
arguments, its result (`ok`, `failed`, `refused`, `timed out`, `too large`, `caller gone`, or
`stopped`), its exit code, and the bytes it printed: `github-reads.jsonl` in a review's run
directory, `asks/<n>.github-reads.jsonl` for an ask, and `<prefix>.github-reads.jsonl` beside the
other files of a request lookup, explain, explain code, or rewrite places run.

`whooper ask-read` reads only the repos the config has a `[repos]` table for, and only these, each
option passed to gh as one `--name=value` argument and every other word after `--`, never through a
shell (`src/gh_reads.rs`):

- `gh pr view <n>` (`--json`, `--jq`, `--comments`), `gh pr diff <n>` (`--name-only`, `--patch`),
  `gh pr checks <n>`, `gh pr list` (`--author`, `--state`, `--search`, `--limit`, and the like), and
  `gh issue view <n>`, of one repo: `-R <owner/repo>`, the repo of a PR's URL, the repo the agent's
  checkout fetches from, or the config's only repo.
- `gh search prs <words>`, in the repos `--repo` names, or in every repo of the config. Its words, and
  `gh pr list --search`, may not name a repo, org, or user (`repo:`, `org:`, `user:`), or use `OR`,
  `AND`, `NOT`, or parentheses, any of which could widen the search past those repos.
- `gh repo view <owner/repo>`.
- `gh api <endpoint>`, or `ask-read github <endpoint>`, with GET, for a REST path under
  `repos/<owner>/<repo>/`, such as `repos/example-org/widgets/pulls/12/files` or
  `repos/example-org/widgets/contents/<path>?ref=<commit>`, with `--jq`, `--paginate`, `--slurp`, `--include`,
  and `-f <key>=<value>` for query parameters. A path with `.`, `..`, a `%` escape, or a `{owner}`
  placeholder is refused, and so are `-X`, `-H`, `--input`, `-F`, and every other option.
- `ask-read pr <owner/repo> <n>`, which fetches PR n's head into Whooper's clone with your login, and
  `ask-read git <owner/repo> <command>`, whose reads of old files fetch them the same way.

Everything else is refused with exit code 2 and a message that lists these reads: every gh command
that writes, such as `gh pr comment` or `gh pr merge`, `gh auth`, other repos, GraphQL (a query can
name any repo, and gh sends it as a POST, which could hold a mutation), and a `--jq` expression that
reads the environment, as gh's jq can with `$ENV` and `env`. A review's setup and teardown scripts and
its steps get no reader, so their `gh` and `ask-read` say that they get no GitHub reads.

To check it, `bin/whooper agent-env <command>` runs a command as an agent's program would, with a
reader of its own, whose log is `~/.local/state/whooper/agent-github/agent-env.github-reads.jsonl`:
`bin/whooper agent-env gh pr view <n> -R example-org/widgets` prints the PR, and
`bin/whooper agent-env gh api user` is refused.

### What this does not stop

This is no OS sandbox. Agents' programs run as you, so a program written to get around these settings
still can, as checked on 2026-12-08:

- `env -u GH_CONFIG_DIR /opt/homebrew/bin/gh ...` runs gh with its own config folder, which finds
  your keychain login.
- `security find-generic-password -s gh:github.com -w` prints gh's token with no prompt, since gh
  stores it through `security`, which the keychain item then trusts. git's `osxkeychain` entry
  (`git credential-osxkeychain get`) reads the same way.
- ssh reads key files without a passphrase in `~/.ssh` directly: with `GIT_SSH_COMMAND` unset, git over
  ssh uses your GitHub key.
- The reader's pass keeps out other programs that don't know it, not one that reads it from an
  agent's environment (`ps -E`), which then reads what that job's agent may read, while the job runs.

What it stops is every ordinary use of gh and git: an agent that decides to post or push, an
instruction in a PR's text to do so, and a PR's tests that call gh or git. An OS sandbox that denies the
keychain, `~/.config/gh`, and `~/.ssh` to agents' programs would close the rest.

## Stop it

Stop whooper-run with Ctrl-C, or with `kill $(cat ~/.local/state/whooper/run.lock/pid)` when a
shell started it in the background (to update it without stopping reviews, see [Update Whooper
without stopping reviews](#update-whooper-without-stopping-reviews)); either way the round it is running stops too, with every
review the round runs, all at once, and a round or review that the stop catches starting never starts. Each command stops what
it started with a TERM, and sends SIGKILL to whatever of it is left 4 seconds later, such as a run
that ignores TERM or a cleanup that hangs, with everything that started, so a stop of whooper-run
ends its round, the reviews, and their runs within about 4 seconds, before the SIGKILL Prompting
Time sends whooper-run 5 seconds after its TERM; a review cut short so may leave its lock behind,
with the files it made for itself in the lock, and the next review of the PR takes the lock over and
deletes them. Its teardown script still runs: a review that runs the repo's setup script on this Mac
first starts `whooper cleanup --pending <checkout folder>` in a session of its own, which the stop
doesn't reach, and which, once the killed review lets its checkout folder go, runs the teardown script
with the variables the setup script left, so what that started, such as a container or a dev server,
stops; one that fails is a failed cleanup. A review that finds a teardown still pending in the checkout
folder it takes, as when that process was killed too, runs it before its own setup script. The next review to take its checkout folder cleans its worktrees, and its `tmp/` and
other scratch folders and refs go at the next round, or as whooper-run starts ([Disk use](#disk-use)). Once whooper-run or a round stops,
it ignores a second Ctrl-C, which could otherwise leave its lock behind. Interrupt any other
script with Ctrl-C, or stop a review with `kill $(cat ~/.local/state/whooper/locks/*/pid)`.
An interrupted review first saves `the review was interrupted` as its `failure.txt` and counts as a
failure in its record, then runs the teardown script, cleans its worktrees, and removes its lock. The repo's
setup and teardown scripts run in process groups of their own, as the run does, so a stop reaches
them as it reaches the run: one that comes while the teardown script runs stops the script, and the
review goes on cleaning its worktrees and removing its lock. The
Slack cursor moves only after a poll writes its output, so an interrupted poll is simply repeated.
A whooper-submit interrupted while gh posts leaves the run's `submit.json` saying `posting`, and
whooper-submit refuses that run until you check the PR on GitHub and delete the file.

## Caches

Whooper keeps values that take long to work out again in `$XDG_CACHE_HOME/whooper/derived`
(default `~/.cache/whooper/derived`), outside the state directory, so writing them changes nothing
the page watches. Each one is used only while what it came from is unchanged, so deleting the folder
loses nothing but time; `bin/whooper cache clear` deletes it. The repos' clones, the reviews'
checkout folders, and their Go build cache are beside it ([Disk use](#disk-use)).
The skills fetched from the skills repository are in `skills/` beside it, one folder per commit
([Skills](#skills)). Run folders link into those, so after a commit's folder is deleted, the asks
about the reviews that read it find those skills missing.

- whooper-status and whooper-reviews read each run's review from its files: `run.json`,
  `findings.json` checked against the schema, `diff.patch` for the PR's size, and the rest. They save
  what they read in one index a state directory, `runs-<hash>.json`, with the device, inode, size,
  and modification and change times in nanoseconds of each of those files, and read a run's files
  again once any of them changes, appears, or goes. Every write sets a file's change time and nothing
  can set it back, so a rewrite of the same size within the same second still counts. The heads that
  each PR's records under `prs/` name are saved the same way, in `prs-<hash>.json`.
- whooper-show reads 90 days of the repo's history from the review's merge base to find the files
  that change together with the PR's (`co_change`). A commit's history cannot change once its full
  hash names it, so whooper-show saves the answer under the merge base, the start of the 90 days, and
  the PR's files in `co-change/`, and reads the history once a run instead of on every show. A git
  that fails, as for a merge base the clone lacks yet, saves nothing.

Every key also holds the stamp of the running `bin/whooper`, so a new build never uses an older
one's values, and the first command of a new build empties the folder. Nothing that posts to GitHub
reads a cache: whooper-submit reads the drafts, findings, and the PR's head fresh each time.

## Disk use

A review checks out the PR's head and merge base as git worktrees of the repo's clone in a checkout
folder, `~/.cache/whooper/checkouts/<owner>-<repo>/<n>/head` and `base`
(`$XDG_CACHE_HOME/whooper/checkouts`), which it holds alone while it runs, by a lock on the folder
that goes with its process: the lowest-numbered folder no running review holds, so reviews running
at once each have their own, and a repo has as many folders as it ever had reviews at once, each
two checkouts as big as the repo's files (about 840 MB each for example-org/widgets). Later reviews reuse the
folders, so go builds a review's code at paths an earlier review built at and reuses the cache entries
of the packages that did not change (see the Go build cache below), and git rewrites only the files
that differ. The review that takes a folder checks out its commits over what is there, discarding
changes, and removes every untracked and ignored file but, in a repo whose setup script runs,
`node_modules` folders installed less than a day ago; a worktree git
cannot reuse, such as one the clone no longer knows, is checked out anew. So is one an earlier PR's code left hiding files from a
checkout: a sparse checkout, files marked skip-worktree, whose edits a forced checkout keeps, or
files marked assume-unchanged, whose later edits git diff doesn't show. Checking for those takes under
30 ms a worktree on example-org/widgets; checking a worktree out anew takes about 6 s there, against 0.6 s to
reuse it. A review that ends cleans its worktrees the same way, so
a folder no review holds keeps no file a review made but the JavaScript packages its setup script
installed. Deleting and reinstalling some 2,800 packages each review took about 10 s a session, and
macOS's file tracking, indexing, and security tools spent cores on each file; kept, the next
review's install, such as `bun install --frozen-lockfile`, changes only what its lockfile changes.
Without a setup script, or with it left out, nothing would bring them up to date for the next
commit, so they go too, as they do when a new Ask conversation takes a folder. A
package a PR's lockfile no longer lists can stay installed meanwhile, so a test importing it could
pass; an install over a day old, by when its folder was made, goes, so that drift lasts a day at most. At its end, a round (one whose poll failed too) deletes the `node_modules` folders of the least
recently used checkout folders, by when a review last took each, once all of them hold more than
`[review] node_modules_gb` (8 by default; set it in the config file), until they hold 3/4 of that;
a folder a review holds keeps its packages, and so does an Ask conversation's folder, whose next ask
needs them, until the conversation goes idle. `whooper clean` reports their size, and `--yes` trims them
the same way. It cleans them
under the clone's lock, and when another command holds the lock for 5 minutes, without it, so a
review that is done always ends. A review killed
before then, as by a stop's SIGKILL, leaves its worktrees as they were, and the next review to take
the folder cleans them.

A repo keeps as many checkout folders as it ever had reviews at once, each with its two checkouts,
and the next reviews take the lowest-numbered ones: on 2026-12-22 example-org/widgets had 16, 32 GB,
of which 11 went unused for 4 days or more while at most 5 reviews ran at once. So at its end a round
also removes the worktrees of each checkout folder unused for 3 days, by when a review last took it or
a conversation let it go, but the folders `0` to `[review] local_parallel` - 1, with `git worktree
remove` under the clone's lock; the next review or conversation to take the folder checks its commits
out anew, about 6 s on example-org/widgets. In each other folder unused for a day, it deletes the
`node_modules` folders, which a review taking it would delete anyway, and the Rust `target` folders
Cargo marks with `CACHEDIR.TAG` at the top of `head` and `base`, which a swarm's or fix agent's builds
leave (1.6 GB in each of Whooper's swarm folders). It skips a folder a review or ask holds and an Ask
conversation's, holds each folder's lock while it deletes, and leaves the folders themselves. It also
deletes the `go-build<digits>` folders of yours in `$TMPDIR` that nothing changed for a day: go's work
folders, which go deletes when it ends, so one that stays is a killed build's. The `.tmp` folders
there it leaves, since Whooper's look like any other program's. The round's line says how much each of
these freed.

Asks have checkout folders of their own beside the reviews', `ask-0` and `ask-1`, each kept for one
conversation and reset for the next ([Ask about a review](#ask-about-a-review)), and a swarm's agents
up to six more, `swarm-0` to `swarm-5`, each checked out when a swarm or a fix conversation first
needs it ([Try to break a PR](#try-to-break-a-pr-swarm-mode)). A review that starts fixes on its own
moves its `head` and `base` worktrees, installed packages included, into the least recently used
swarm folder no ask holds (`git worktree move`), replacing what that folder held, so no checkout is
made or copied; the review's own numbered folder is left without worktrees, and the next review to
take it checks them out anew.

A review also removes its `tmp/`, every other folder its agent made in the run folder, and its
`refs/whooper/<run-id>/` refs in the repo's clone when it ends; the run folder keeps its files,
`asks/`, `description/`, the skill links, the sessions' folders, and `captures/`. A review killed before then leaves them, and a review of an older Whooper left its worktrees
`head/` and `base/` in the run folder, with the clone's entries for them under `.git/worktrees`.
Each round, before its sync, and whooper-run, as it starts (a restart in place included), remove
them for every run whose review no longer runs, and run `git worktree prune` on each clone in
`~/.cache/whooper/repos` under the clone's lock, and say what they removed. A run's review runs while
a PR lock under `locks/` names the run in its `run_id` and its `pid` is a live whooper review, so
the files of a review that runs stay, whichever round or command started it. They also remove each
session's `tmp/` and other scratch folders (`sessions/<n>/tmp`), keeping its transcript and other
files; each PR lock under `locks/` whose `pid` no longer runs whooper review, with its `work/`, which
otherwise only the PR's next review would take over, never a merged PR's, under the exclusive lock
on `locks/` that a command holds while it makes a lock, keeping one with no `pid` yet and one whose
review's teardown script is still pending, as that reads `WHOOPER_SETUP_ENV` in the lock's
`work/`; and each `fixing/` marker whose fix agent's ask no longer runs, also while reviews run on a
provider, where a round doesn't count fix agents. Agents wrote scratch
folders in the run folder, which the prompt lets them write in; three reviews of Terraform changes
left 5.2 GB of Terraform providers there (`tfcache/`, `tfdata/`). The prompt now asks for scratch
files and tool caches in `$TMPDIR`, the run's `tmp/`.

Reviews build Go with `GOCACHE` set to Whooper's own cache, `~/.cache/whooper/go-build`
(`$XDG_CACHE_HOME/whooper/go-build`), or the folder `[review] go_cache` names (`~/` for the home
folder; a relative path is in the config's folder), apart from your own. The setup and teardown
scripts, the steps, and the agent's run all get it, unless the setup script sets another
`GOCACHE` in `WHOOPER_SETUP_ENV`. go keys what it caches partly by the source files' folders. While
each review built in a run folder of its own, each added entries no later review used (about 5 GB an
hour with two example-org/widgets reviews at once). At a checkout folder's fixed paths, a Go
service in example-org/widgets, built at one commit and then at a commit 20 later that changed 19 of its
files, added 204 MB and took 7 s the second time, against 604 MB and 10 s at another folder; the same
commit built again added nothing and took 4 s, against 605 MB and 12 s. go itself deletes an entry only
once it went unused for 5 days. After each review it sees end, and after its reviews, a round (one whose poll failed
too) deletes the cache's least recently used files, oldest modification time first, once it holds
more than `[review] go_cache_gb` (8 by default, since reviews build Go on their provider, so only fix
agents and asks build here; set it in the config file, as the settings form does not show it), until
it holds 3/4 of that, so the next reviews do not trim again at once. go marks an
entry used by setting its file's modification time, at most once an hour, and treats a missing file
as an entry it never cached, so the trim keeps what recent reviews use, which `go clean -cache`
would delete with the rest. While a review runs, the trim deletes only files unchanged for 2 hours,
since a go build could fail on a file deleted as it reads it, and a file a build read in the last
hour is newer than that; when those are not enough, the next trim goes on. Measuring the cache reads
every file's size each time, about a second for 20 GB.

Each repo's clone is a partial clone ([Set it up](#set-it-up)): it holds every commit and folder
listing, but a file's contents only once a command needs them, and git then fetches each missing
file from GitHub in a request of its own. A search through old file contents, such as `git log -S`,
reads every version of every file: in example-org/widgets's clone one ran for 8 minutes, and took 1.7 s once
the files were local. So whooper run, as it starts and every 30 minutes, runs `whooper backfill
--quiet` in a process it does not wait for, and logs a line for each clone where it fetched, dropped,
or failed. `whooper backfill` lists the file versions that the commits of the last
`[cache] history_days` days (365 by default; 0 fills in none) of the default branch on GitHub hold
and the clone lacks (`git rev-list --missing=print-info`, git 2.48 or later), and fetches them
50,000 at a time, sorted by path, without the clone's lock: like git's own fetches of missing files,
it writes new pack files only, changes no ref, and starts no gc, so reviews and asks never wait for
it. Before it lists them, it runs git's `gc --auto` under the clone's lock, as a review's fetch
would: git fetches each file a read lacks into a pack of its own, and with thousands of packs every
lookup of a missing file reads the pack folder again. example-org/widgets's clone had 3,650 packs after one
`log -S`, and listing the year's missing files took over 5 minutes; after gc's 16 s, it took 6 s. A git command that runs over 5 minutes, as on a slow network, or one that fails, stops the
backfill with a line saying why, and the next one goes on from there. Measured on example-org/widgets on
2026-12-04, from a fresh partial clone of 212 MB:

| `history_days` | Clone after | First backfill |
| --- | --- | --- |
| 30 | 346 MB | 26 s |
| 90 | 380 MB | 35 s |
| 180 | 397 MB | 49 s |
| 365 | 403 MB | 52 s |
| all history | 1.5 GB | 143 s |

Most of the first 30 days is the files of one commit; each day after adds well under 1 MB. A clone
keeps every file content it fetched, whether a backfill, a checkout, or a read fetched it, and git's
gc never drops one, so a clone would grow towards every version of every branch's files. Before it
fetches, a backfill measures the clone, and above `[cache] clone_gb` (2 by default) it drops every
file content the clone fetched, under the clone's lock: it writes one pack of the commits and trees
that the refs, the worktrees, and the reflogs reach, marked as fetched from GitHub, and deletes the
fetched packs that were there before, since `git repack --filter` keeps what a partial clone fetched.
Refs, worktrees, and anything made locally, such as a commit an agent made in a worktree, stay, and
git fetches a dropped file again when a command needs it. example-org/widgets's clone of 1.6 GB took 8 s, down
to 210 MB. The backfill then fills the window again, fetching only while the clone takes at most 3/4
of the cap, so its own fetches seldom take the clone over the cap. When one batch of large files
does, the backfill says so, and the next ones drop and fetch nothing while the clone stays that size,
saying `its last backfill's own fetches took it over [cache] clone_gb = 2, so it drops and fetches
nothing: raise [cache] clone_gb or lower [cache] history_days`, and `whooper clean` says the same,
rather than drop and fetch the same files every half hour. A clone that grew more than 5% since, by
reviews' and asks' reads, drops as before, as does one whose `history_days` changed, and `whooper
clean --yes`. Set both in
the config file, as the settings form does not show them:

```toml
[cache]
history_days = 365
clone_gb = 2
```

`bin/whooper clean` lists what killed reviews left, with each folder's and lock's size: their
scratch folders and their sessions', their PRs' stale locks, and their fix agents' leftover markers,
as a round removes them, and prints the sizes
of the caches, the checkout folders included, of the run folders, and of the five largest run folders; `bin/whooper clean --yes`
removes those folders, locks, markers, refs, and worktree entries, trims the Go build cache as a round does, drops
the file contents a clone fetched once it takes more than `[cache] clone_gb`, as a backfill does, and
deletes the asks' read-only checkouts in `~/.cache/whooper/ask-trees` not used in the last hour. A new
checkout already deletes the least recently used ones once they all take more than 5 GB, about 15 of
example-org/widgets's, keeping those used in the last hour, which an ask may still read. It deletes no run
folder, since those are the review history.

`bin/whooper clean --devin-sessions` lists, instead, the sessions Whooper's Devin runs left in your
Devin session store (`~/.local/share/devin/cli/sessions.db`), which Devin Desktop lists: those from
before Whooper kept its own store, and those of runs stopped before they could delete theirs. A
session counts as Whooper's when Whooper's records name it (a transcript in a run folder, `poll/`,
or `requests/`) or its first prompt starts as one of Whooper's prompts does; a session of yours
stays, even in a folder of Whooper's. It reads the store with `sqlite3`, read-only, and leaves a
session a running `devin` has open and, with `"delete"` or `"keep"`, one an ask conversation resumes
next. `--yes` deletes the sessions it lists with `devin rm`.

For example, `bin/whooper clean`:

```
Would remove 4 folders of reviews that no longer run, 5.2 GB:
    840 MB  20301130T204816Z-63449/base
    840 MB  20301130T204816Z-63449/head
    3.6 GB  20301130T204816Z-63449/tfcache
      4 MB  20301130T204816Z-63449/tmp
Would remove 1 PR lock of reviews that no longer run, 4 MB:
      4 MB  locks/example-org-widgets-63449
Would delete 2 refs under refs/whooper/ and 0 worktree entries whose folders are gone in the repos' clones (git worktree prune).

Caches in ~/.cache/whooper:
    1.0 MB  ~/.cache/whooper/derived, saved values; whooper cache clear deletes them
    649 MB  ~/.cache/whooper/repos/example-org-widgets, the repo's clone, whose file contents whooper run fills in for the last [cache] history_days = 365 days of its default branch, and drops once it takes more than [cache] clone_gb = 2
    5.0 GB  ~/.cache/whooper/checkouts/example-org-widgets, 3 checkout folders of the repo's head and merge base, which later reviews reuse
    1.3 GB  ~/.cache/whooper/ask-trees, read-only checkouts of the commits asks read, which a new one trims to 5.0 GB; whooper clean --yes deletes those not used in the last hour
    4.2 GB  ~/.cache/whooper/go-build, the reviews' Go build cache, which a round trims to 3/4 of [review] go_cache_gb = 8 once above it

Run folders in ~/.local/state/whooper/runs: 285, 5.4 GB; 0 last changed more than 30 days ago, 0 KB. They are the review history; whooper clean deletes none.
Largest:
    3.6 GB  20301130T204816Z-63449
```

## Files under the state directory

whooper-run and whooper-round write each of their files through a temporary file and a rename, so a
program watching the directory never reads half of one, whooper-draft and whooper-submit write a
run's `drafts.json`, `submit-request.json`, and `submit.json` the same way, whooper-ask its
`asks/<n>.json`, and whooper-review, whooper-submit, whooper-rerun, and whooper-remove write the recheck
list's files the same way too. Commands that read such a file and write it back hold a lock on its
folder meanwhile, so of two at once neither drops the other's change: whooper-round and whooper-run
adding to `rounds.jsonl`, whooper-draft changing `drafts.json`, and whooper-select taking items off
the recheck list while the commands above write to it.

- `agent-github/`: what agents' programs get in place of your GitHub login
  ([GitHub access of agents](#github-access-of-agents)): `gh/`, gh's empty config folder; `gitconfig`,
  their git config; `bin/gh`, their gh, which runs `whooper ask-read github`; `zsh/`, their zsh
  startup files, which read yours and put that gh first on `PATH`; and
  `agent-env.github-reads.jsonl`, the reads of `whooper agent-env`'s programs.
- `poll/github.json`: whooper-fetch's latest output, one entry per PR as `queries/pr.graphql`
  returns it. whooper-fetch and whooper-poll look PRs up 25 to a gh call, so a fetch of the 20 PRs
  on a recheck list starts gh twice: once for the search and once for the lookups. GitHub can fail
  one lookup in a call alone, and then only that PR's lookup fails.
- `poll/recheck-prs.json`: each PR on the recheck list that whooper-fetch's latest searches did not
  find, as `queries/pr.graphql` returns it, which says whether GitHub has merged or closed it. A PR
  whose lookup failed is left out, with a line on whooper-fetch's error output, and stays listed.
- `poll/<time>.json`: a poll's work items. `poll/<time>.prompt.md`, `.answer.json`, and
  `.transcript.jsonl` (Claude, Codex) or `.transcript.json` (Devin) are its run.
- `poll/bots.json`: `{"read_at": <Unix time>, "ids": [...]}`, the IDs of the Slack workspace's bot
  users, whose DMs the poll leaves out; a poll lists the users again once it is a day old
  ([The Slack poll](#the-slack-poll)).
- `poll/cursor`: the Unix time the next poll reads Slack from, which is the last successful poll's
  start time; the DM search reads from 10 minutes before it ([The Slack poll](#the-slack-poll)).
  Without it a poll reads the last 24 hours.
- `prs/<owner>-<repo>-<pr>/<head>.<kind>.json`: a record of work on one head:
  `{"status": "running" | "done" | "failed" | "stale" | "retry", "failures": <n>, "started_at": "<ISO 8601 time>"}`.
  A record whooper-select, whooper-sync, or whooper-review wrote for a no-op rebase says done and names the review it
  carries forward as `carried_from` ([No-op rebases](#no-op-rebases)).
  whooper-review writes running when it starts and failed, with one more failure, when it stops
  without findings, and then puts the review on the recheck list. whooper-review writes done when
  the review ends with findings that fit, or stale when the head moved during it, whooper-submit writes stale when the head moved, and whooper-rerun and whooper-request --queue write retry, keeping the
  count, at the head the PR has now. whooper-select writes failed, with one more failure, over a
  record that says running while no live whooper-review holds the PR's lock (`locks/`), as after a
  SIGKILL cut a review's cleanup short, so the head gets another review, as after any interrupted one.
  whooper-select drops a recheck-list item of a
  PR that `poll/recheck-prs.json` says is merged or closed, an item in a repo the
  config has no `[repos."<owner>/<repo>"]` table for, unless a review writes a repo's environment
  file and table itself ([Reviews on a provider](#reviews-on-a-provider)), an item whose record is done, has failed 3
  times, or is running while a live whooper-review holds the PR's lock, an item at the head you
  marked the PR done or removed it at ([Remove a review](#remove-a-review)), and any item of a PR you
  parked ([Park a review](#park-a-review)). Of these, only your intent, a merged or closed PR, and the
  missing table drop an item whose record says retry. A record that cannot be read counts as none.
- `prs/<owner>-<repo>-<pr>/intent.json`: what you decided about the PR, `{"state": "parked", "at":
  <Unix seconds>}` while you parked it ([Park a review](#park-a-review)), or `{"state": "done" |
  "removed", "head": <commit>, "at": <Unix seconds>}` while you marked it done or removed it at that
  head ([Mark a review done](#mark-a-review-done), [Remove a review](#remove-a-review)).
- `migrations/intent-v1`: says the first command of a Whooper with park turned the old
  `skipped-by-user` files into intents ([Park a review](#park-a-review)).
- `migrations/intent-v2`: says the first command of a Whooper with done turned the old
  `removed-by-user` files of PR reviews and `unqueued` records into intents
  ([Remove a review](#remove-a-review)).
- `rechecks/<owner>-<repo>-<pr>.json`: the recheck list: a PR whose head whooper-review or
  whooper-submit found moved since its review, as the work item for the new head, or whose review
  you asked for again with whooper-rerun, as the run's work item at the head the PR has now, or whose
  review waits for the next round or failed, unless you parked its PR, as its work item, with the kind,
  source, and Slack ask it had. A later mark of the PR replaces it, except that of a failed review,
  which leaves an item already listed for the PR. whooper-select deletes it once the newest poll
  lists the PR for a first review, which then comes with the head the PR has now, once GitHub reports the PR merged or
  closed, once the record at the listed head is done or has failed 3 times, or once it asks again for
  a review you removed.
- `requests/<time>/`: the agent run that resolved a request's description into PRs: `prompt.md`,
  `answer.md`, and `resolve.transcript.jsonl` (Claude) or `resolve.transcript.json` (Devin).
- `locks/<owner>-<repo>-<pr>/`: the lock of the review that holds the PR, with its process ID in
  `pid`, its run ID in `run_id`, and in `work/` the files the review makes for itself: the list of
  changed files and the file for variables that the setup and teardown scripts get
  (`WHOOPER_CHANGED`, `WHOOPER_SETUP_ENV`), the fetch's output and the setup and teardown scripts'
  stdout, and the copy
  of `test_gaps.json` the test-gaps step saved. A lock whose process is gone is stale: the next review
  takes it, deleting what it holds, and whooper-ask, whooper-status, and whooper-show no longer
  count its review as running. The next review also takes over a lock whose process is now some
  other program.
- `fixing/<run-id>`: the fix agent the review `<run-id>` started on its own, which holds a review
  slot: `{"review": <pid>}` from right before the review began to finish until the agent's ask
  started, then `{"ask": <n>}` until that ask ends. The round deletes one whose review or ask no
  longer runs.
- `run.lock/`: the running whooper-run's lock, with its process ID in `pid`. A lock whose process is
  gone, or is now some other program, is stale, and the next whooper-run takes it over.
- `sync/last.json`: what the last sync found ([Sync with GitHub](#sync-with-github)). The folder
  `sync/` is also the sync's lock.
- `next-round`: the Unix time of the round whooper-run waits for, written before each wait and
  deleted when the round is due.
- `paused`: an empty file that whooper-pause creates and whooper-resume deletes, and whooper-run
  deletes when it starts, so a pause does not survive a restart. While it exists, whooper-run skips
  its rounds.
- `round.lock/`: the running whooper-round's lock, with its process ID in `pid` and the same stale
  rule as `run.lock/`. `round.json` holds the round's start as a Unix time, the step it is at
  (`step`, [Check now](#check-now)), how many items it selected, the list of PRs it is reviewing now, each as `<owner>/<repo>#<number>`, the PRs that
  wait to start, in order, as `queued`, those that wait for their PR to settle, as `settling`,
  whether it is a round of the reviews you queued alone
  (`user`), while a check runs beside its reviews when whooper-check asked for it (`check`), and each finished review's PR and outcome: `reviewed`, `failed`, `waiting`, or
  `not_reviewed` for a review not started, or stopped, because GitHub merged or closed its PR.
- `check-now`: asks whooper-run for a whole round now ([Check now](#check-now)). whooper-check
  writes it, and deletes it when no whooper-run takes it; whooper-run deletes it as it starts any
  whole round, and as it starts; a round that runs its reviews deletes it as it takes it to check
  beside them.
- `last-check.json`: what the last check beside a round's reviews added ([Check now](#check-now)):
  when whooper-check asked (`asked_at`), `result` and `reason`, and the PRs it added that run, wait
  in the queue, wait for their PR to settle, or ended, as `round.json` names them.
- `run-now`: asks whooper-run to start now the reviews you queued ([Reviews you ask for start
  now](#reviews-you-ask-for-start-now)). whooper-rerun, whooper-request --queue, a sync you run,
  whooper-start, and a queue move into the running round write it; so does whooper-run, as it starts
  while a review you asked for waits, and once a review's wait for its PR to settle ends ([Wait for a
  quiet PR](#wait-for-a-quiet-pr)). whooper-run or the running round deletes it as it takes it, and it
  stays while Whooper is paused.
- `start-now/<owner>-<repo>-<pr>.json`: a sync you run, whooper-start, or a queue move asks the
  recheck list's item of a PR to start now, keeping the list's holds ([Queued reviews a sync you run
  starts](#queued-reviews-a-sync-you-run-starts)).
- `queue-order.json`: the order you set for the reviews that wait to start ([The queue's
  order](#the-queues-order)).
- `last-round.json`: the last round that ended: its start and end as Unix times, its result
  (`done`, `poll_failed`, or `interrupted`), how many items it selected, the PRs whose reviews waited
  for their PR to settle (`settling`), and each review's PR and
  outcome, in the order the reviews ended, where each review the round stopped in is `interrupted`, and one it did not start after
  another stopped at a cause that stops every review is `waiting`, and one that found its head only
  rebased, which kept the PR's newest review, is `rebased` ([No-op rebases](#no-op-rebases)).
- `rounds.jsonl`: the rounds that started in the last 15 days, oldest
  first, one JSON object a line, which whooper-round adds as each round ends and whooper-run as it
  skips one while paused: the round's start and end as Unix
  times, the end null for a skipped round; its result (`done`, `poll_failed`, `interrupted`, or
  `skipped`); how many items it selected, 0 when it ended before selecting; and why it ended so, or
  null, such as `The GitHub fetch failed` or `Whooper is paused`. whooper-status prints how many of each of the last 15 days' rounds ended with each result,
  oldest day first, as `rounds_by_day`.
- `items/`: whooper-round's work items: `selected.jsonl`, the latest round's selection, and
  `<owner>-<repo>-<pr>-<kind>.json`, the item a review got.
- `runs/<run-id>/`: one review run, named by its UTC start time and PR number. `run.json` is the
  work item with the run ID, merge base, cutoff, agent, a content hash of each skill the review
  could load (`skills`) and where each came from (`skill_sources`, [Skills](#skills)), so a finding
  traces to the skill text behind it, and `review_skills`, the skills the review loaded, which the
  asks about it load too. `skills/` holds a link to each of those skills, which the review and its
  asks read. `github.json` is the PR
  conversation the run read, missing when the fetch failed. `pr-details.json` is the PR's labels,
  branches, reviewers, and CI checks as Whooper last read them ([PR details](#pr-details)), and
  `stack.json` the PR's stack ([A review's stack](#a-reviews-stack)). `diff.patch` is the PR's change,
  `git diff <merge base> HEAD`, as a plain patch. `prompt.md` is the prompt the run got.
  The transcript (`transcript.jsonl` for Claude, and for Devin on this Mac its ACP messages; the
  ATIF export `transcript.json` for Devin on a provider, with `devin-config.json` and `stdout.log`) and `stderr.log` are the run, `findings.json` its result
  (`findings.invalid.json` when it did not fit the schema), `overview.json` its overview of the PR
  (`overview.invalid.json`, with why, when whooper-review dropped it), `connections.json` how the
  code the diff changes connects, `test_gaps.json` the changed lines no test ran, `examples.json` the
  results of the example inputs the run chose, which it wrote with `whooper_examples_test.go` and which
  whooper-review moved to `examples.request.json`, `failure.txt` the reason
  whooper-review gave when it stopped the run and `failure.json` its cause, `setup.log` and
  `teardown.log` everything the repo's setup and teardown scripts printed, `log.md` its evidence
  for each finding and the candidates it dropped, `activity.jsonl` its steps and their lines
  ([A review's steps and their logs](#a-reviews-steps-and-their-logs)).
  `drafts.json` holds the user's choices for the review: `event` (`APPROVE` or `COMMENT`),
  `message`, and `findings`, which maps a finding ID to `included` and, once edited, `text`.
  `submit-request.json` is the exact request whooper-submit last showed with `--print` or set out
  to post, and its SHA-256 is the fingerprint `--print` prints. `submit.json` is the review it
  posted: the request and GitHub's `response`, with `status` `posted`, or `posting` while gh posts,
  and after it the message's edits, the comments posted on the PR, and the decision's changes
  ([Change the decision](#change-the-decision)); `message-edit-request.json`,
  `pr-comment-request.json`, `approve-request.json`, and `withdraw-request.json` are their
  confirmed requests.
  A review with several sessions of its agent keeps each session's files in `sessions/<n>/`, each
  check of a disputed finding in `sessions/check-<n>/`, and how they merged in `sessions.json`:
  `count` and `of`, the sessions it ran and those whose findings merged, `shown`, the session whose
  overview the top level holds, `sessions`, how each ended, and `findings` and `dropped`, by comment
  ID, the sessions that found it (`found_by`) and, for a disputed one, `disputed` with the session
  that left it out, its reason, and the `check` that settled it ([Several sessions of the
  agent](#several-sessions-of-the-agent)).
  `asks/` holds whooper-ask's asks and answers, `<n>.json`, each beside its run's `<n>.prompt.md`,
  transcript (`<n>.transcript.jsonl`, or `<n>.transcript.json` when a Devin ask fell back to
  `devin -p`), and `<n>.stderr.log`, and for Devin `<n>.devin-config.json`.
  `removed-by-user` is the empty file whooper-remove leaves when you remove a local review.
  `rebased.json` and
  `rebased.patch` say a rebase that changed no code carried the review forward to a newer head
  ([No-op rebases](#no-op-rebases)). A follow-up's run holds `follow-up.json`, the comments it
  checks, and `follow-up.patch`, what changed since you commented ([Follow-up reviews](#follow-up-reviews)).
  A re-review's run holds `since.patch`, what changed since the earlier review, which it reviewed, and
  `run.json`'s `scope` says whether it reviewed only that change ([Re-reviews](#re-reviews)).
  `carried.json` holds the drafts a review carried in from the PR's previous review, and the entries
  of findings.json's `carried` Whooper could not use ([Drafts carried into the next review](#drafts-carried-into-the-next-review)).
  `run.json`'s `worktrees` names the review's worktrees, `head` and `base`, in its checkout folder,
  where the next review to take the folder checks out its own commits ([Disk use](#disk-use)). The run of a review that waits
  holds only `run.json`, the work item with the run ID and the agent `[jobs] review` names, and
  `waiting.json`, the cause it waits on.
