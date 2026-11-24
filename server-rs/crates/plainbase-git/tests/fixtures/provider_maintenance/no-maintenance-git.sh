#!/bin/sh
# Stands in for a git that predates `git maintenance`. It skips the executor's leading `-C <dir>` and
# `-c <name=value>` pairs and other options, appends the subcommand and its arguments to $HOME/calls, and fails
# `maintenance` as such a git does. Every other call runs the real git named in $HOME/real-git with the original
# arguments; the executor clears PATH, so the stand-in cannot look git up itself.
read -r real < "$HOME/real-git"
skip=0
start=0
for arg in "$@"; do
    start=$((start + 1))
    if [ "$skip" -eq 1 ]; then
        skip=0
        continue
    fi
    case "$arg" in
        -C | -c) skip=1 ;;
        -*) ;;
        *) break ;;
    esac
done
position=0
call=
for arg in "$@"; do
    position=$((position + 1))
    if [ "$position" -eq "$start" ]; then
        subcommand=$arg
    fi
    if [ "$position" -ge "$start" ]; then
        call="$call${call:+ }$arg"
    fi
done
printf '%s\n' "$call" >> "$HOME/calls"
if [ "$subcommand" = maintenance ]; then
    printf '%s\n' "git: 'maintenance' is not a git command" >&2
    exit 1
fi
exec "$real" "$@"
