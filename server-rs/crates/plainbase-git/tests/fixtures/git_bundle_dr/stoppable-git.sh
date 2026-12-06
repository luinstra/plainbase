#!/bin/sh
# The last argument is the operation: `status` is the concurrent plain run, held until released; any other operation
# is the stopped run, a parent waiting on a background child as Plainbase 0.7's test fake git did.
for operation; do :; done
if [ "$operation" = status ]; then
    printf '%s\n' "$$" > "$HOME/plain.pid"
    while [ ! -f "$HOME/release-plain" ]; do sleep 0.01; done
    printf 'plain-done\n'
    exit 0
fi
printf '%s\n' "$$" > "$HOME/parent.pid"
sleep 60 &
printf '%s\n' "$!" > "$HOME/child.pid"
wait
