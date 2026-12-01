#!/bin/sh
base=${0%/*}/..
exec 3>"$base/git-lifetime"
/bin/mkdir "$base/git-started" || exit 1
exec /bin/sleep 12 >&3
