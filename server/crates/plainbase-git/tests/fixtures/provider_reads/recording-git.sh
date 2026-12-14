# Appends each invocation's arguments to $calls, one line per call, then runs the real git.
printf '%s\n' "$*" >> "$calls"
exec git "$@"
