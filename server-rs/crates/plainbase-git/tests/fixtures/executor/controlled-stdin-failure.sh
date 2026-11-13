#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
while [ ! -f "$HOME/release-parent" ]; do sleep 0.01; done
if [ "${PARENT_EXIT:-0}" != 0 ]; then
    printf 'distinctive helper failure\n' >&2
fi
exit "${PARENT_EXIT:-0}"
