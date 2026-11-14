#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/release-zombie" ]; do sleep 0.01; done
) >/dev/null 2>&1 &
printf '%s\n' "$!" > "$HOME/child.pid"
while [ ! -f "$HOME/release-parent" ]; do sleep 0.01; done
exit 0
