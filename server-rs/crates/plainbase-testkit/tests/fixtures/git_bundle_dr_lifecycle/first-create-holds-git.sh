# Appends each invocation's process group and arguments to $groups, then runs the real git. The executor starts every
# git as the leader of its own process group, so the group id is this shell's pid. With $hold naming a directory that
# does not exist yet, the first `bundle create` creates it, writes the bundle through the real git, creates
# $hold/written and then sleeps in the same group, so the invocation stays open until something kills that group.
printf '%s %s\n' "$$" "$*" >> "$groups"
previous=
for argument; do
    if [ -n "$hold" ] && [ "$previous" = bundle ] && [ "$argument" = create ] && mkdir "$hold" 2>/dev/null; then
        git "$@" || exit
        : > "$hold/written"
        exec sleep 120
    fi
    previous=$argument
done
exec git "$@"
