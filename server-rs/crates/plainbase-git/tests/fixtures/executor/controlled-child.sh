#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/release-child" ]; do sleep 0.01; done
) &
printf '%s\n' "$!" > "$HOME/child.pid"
printf 'ready\n' > "$HOME/ready"
while [ ! -f "$HOME/release-parent" ]; do sleep 0.01; done
exit "${PARENT_EXIT:-0}"
