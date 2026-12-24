#!/usr/bin/env bash
# Shows a macOS notification when a review finishes or fails, and keeps a copy in a log. Name it as
# [schedule] notify in config.toml; whooper run's round runs it as notify.sh <title> <message>.
set -uo pipefail

log="${XDG_STATE_HOME:-$HOME/.local/state}/whooper/notifications.log"
printf '%s  %s: %s\n' "$(date '+%F %T')" "$1" "$2" >> "$log"
osascript - "$1" "$2" <<'APPLESCRIPT'
on run argv
  display notification (item 2 of argv) with title (item 1 of argv) sound name "Glass"
end run
APPLESCRIPT
