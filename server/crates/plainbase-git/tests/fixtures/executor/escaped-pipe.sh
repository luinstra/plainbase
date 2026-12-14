#!/bin/sh
printf '%s\n' "$$" > "$HOME/escaped.pid"
while [ ! -f "$HOME/release-escaped" ]; do sleep 0.01; done
