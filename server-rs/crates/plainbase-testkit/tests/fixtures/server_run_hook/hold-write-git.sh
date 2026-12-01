#!/bin/sh
base=${0%/*}/..
for argument do
    if [ "$argument" = commit-tree ] && [ -f "$base/git-arm" ] && /bin/mkdir "$base/git-entered" 2>/dev/null; then
        remaining=500
        while [ ! -f "$base/git-release" ] && [ "$remaining" -gt 0 ]; do
            /bin/sleep 0.02
            remaining=$((remaining - 1))
        done
        if [ ! -f "$base/git-release" ]; then
            printf '%s\n' 'held git commit did not receive release' >&2
            exit 1
        fi
        break
    fi
done
exec "$base/real/git" "$@"
