#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
(
    while [ ! -f "$HOME/release-child" ]; do sleep 0.01; done
) &
printf '%s\n' "$!" > "$HOME/child.pid"
while [ ! -f "$HOME/start" ]; do sleep 0.01; done
if [ "$OUTPUT_STREAM" = stderr ]; then
    exec yes overflow >&2
else
    exec yes overflow
fi
