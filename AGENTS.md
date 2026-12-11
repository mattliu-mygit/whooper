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
