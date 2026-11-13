#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/release-child" ]; do sleep 0.01; done
) &
printf '%s\n' "$!" > "$HOME/child.pid"
while [ ! -f "$HOME/start" ]; do sleep 0.01; done
if [ "$OUTPUT_STREAM" = stderr ]; then
    while :; do printf 'overflow\n' >&2; done
else
    while :; do printf 'overflow\n'; done
fi
