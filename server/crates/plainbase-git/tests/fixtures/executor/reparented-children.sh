#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/release-zombie" ]; do sleep 0.01; done
) </dev/null >/dev/null 2>&1 &
printf '%s\n' "$!" > "$HOME/zombie.pid"
(
    while [ ! -f "$HOME/release-live" ]; do sleep 0.01; done
) </dev/null >/dev/null 2>&1 &
printf '%s\n' "$!" > "$HOME/live.pid"
IFS= read -r stdin_line
printf '%s\n' "$stdin_line" > "$HOME/stdin.receipt"
printf 'g3z-stdout\n'
printf 'g3z-stderr\n' >&2
printf 'ready\n' > "$HOME/ready"
while [ ! -f "$HOME/release-parent" ]; do sleep 0.01; done
exit 0
