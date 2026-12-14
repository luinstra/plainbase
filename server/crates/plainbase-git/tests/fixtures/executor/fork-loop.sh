#!/bin/sh
sleep 60 &
printf '%s\n' "$$" > "$HOME/group.pid"
while :; do sleep 60 & done
