#!/bin/sh
# Stands in for git in the maintenance tests. It skips the executor's leading options, appends the
# subcommand and its arguments to $HOME/calls, fails `maintenance` and passes `gc`. With
# $HOME/hold-fallback present, `gc` marks fallback-entered, waits up to 5 s for release-fallback and then
# marks fallback-completed.
while [ "$#" -gt 0 ]; do
    case "$1" in
        maintenance | gc) break ;;
    esac
    shift
done
printf '%s\n' "$*" >> "$HOME/calls"
[ "$1" = gc ] || exit 1
if [ -e "$HOME/hold-fallback" ]; then
    : > "$HOME/fallback-entered"
    waited=0
    until [ -e "$HOME/release-fallback" ]; do
        [ "$waited" -lt 100 ] || exit 2
        waited=$((waited + 1))
        sleep 0.05
    done
    : > "$HOME/fallback-completed"
fi
