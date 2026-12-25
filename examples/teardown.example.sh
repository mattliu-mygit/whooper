#!/usr/bin/env bash
# Removes what setup.example.sh started. bin/wooper review runs it when the review ends, finished
# or not, with the same WOOPER_* variables, so it must succeed when setup did nothing.
docker rm --force "wooper-$WOOPER_RUN_ID-postgres" >/dev/null 2>&1 || true
