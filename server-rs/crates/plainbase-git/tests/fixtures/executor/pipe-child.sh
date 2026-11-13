#!/bin/sh
echo $$ > "$HOME/group.pid"
sleep 60 &
wait
