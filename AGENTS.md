# Whooper

## Update the copy Prompting Time runs on Matt's Mac

Prompting Time runs Whooper in place from the worktree `~/whooper-public-contract` (branch
`whooper-contract`), as recorded in
`~/Library/Application Support/com.promptingtime.desktop/plugins/whooper.json`. Keep that worktree
clean and fast-forward it to `origin/master`; state lives in `~/.local/state/whooper`, not the folder.

```sh
cd ~/whooper-public-contract
git fetch origin && git merge --ff-only origin/master
(cd page && npm ci --no-audit --no-fund && npm run build)
cargo build --release && install target/release/whooper bin/.whooper.new && mv bin/.whooper.new bin/whooper
bin/whooper restart   # whooper-run re-execs the new bin/whooper; running reviews go on
```

A changed `prompting-time-plugin.json` (actions, groups) is read again when Prompting Time restarts.

## Why `ask` has no confirmation

Prompting Time shows its own dialog before an action marked `confirm: true` in
`prompting-time-plugin.json`, such as `submit`, and runs only the request the user saw. `ask` starts
an agent but is not marked: every message in an Ask conversation goes through it (each question
and follow-up, Stop, Resume, and saving queued messages), so a dialog on each would make the
conversation unusable. What keeps a request the user did not make from running anything, such as
one sent by a page that a compromised npm package took over, or an instruction in a PR's text, is
the ask's mode instead: Claude's auto mode, Devin's smart mode, or Codex's workspace-write sandbox
(`src/agent/`). Keep asks out of `bypassPermissions`, `dangerous` mode, and
`--dangerously-bypass-approvals-and-sandbox`.
