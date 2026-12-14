#!/bin/sh
sleep 60 &
# Publish only after the fork: a group kill racing a fork in progress can miss the new child on macOS.
echo $$ > "$HOME/group.pid"
wait
