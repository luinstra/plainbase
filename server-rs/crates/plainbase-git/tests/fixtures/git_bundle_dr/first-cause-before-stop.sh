#!/bin/sh
# Publishes its group, then starts a pipe holder outside that group through a re-executed test. In `wait` mode it runs
# until its deadline kills it; otherwise, once started, it overflows the stream its mode names.
printf '%s\n' "$$" > "$HOME/group.pid"
PLAINBASE_TEST_ESCAPED_PIPE_OWNER=1 ESCAPED_PIPE_SCRIPT="$HOME/escaped-pipe.sh" \
    "$(cat "$HOME/test-executable")" --exact "$(cat "$HOME/test-name")" --nocapture
mode=$(cat "$HOME/mode")
if [ "$mode" = wait ]; then
    while :; do sleep 0.01; done
fi
while [ ! -f "$HOME/start" ]; do sleep 0.01; done
if [ "$mode" = stderr ]; then
    exec yes overflow >&2
fi
exec yes overflow
