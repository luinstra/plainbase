#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/fork" ]; do sleep 0.01; done
    (
        while [ ! -f "$HOME/release-grandchild" ]; do sleep 0.01; done
    ) </dev/null >/dev/null 2>&1 &
    printf '%s\n' "$!" > "$HOME/grandchild.pid"
    while [ ! -f "$HOME/release-child" ]; do sleep 0.01; done
) </dev/null >/dev/null 2>&1 &
printf '%s\n' "$!" > "$HOME/child.pid"
while [ ! -f "$HOME/release-parent" ]; do sleep 0.01; done
exit 0
