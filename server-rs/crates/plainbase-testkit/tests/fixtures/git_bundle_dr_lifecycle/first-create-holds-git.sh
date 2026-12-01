# Appends each invocation's process group and arguments to $groups, then runs the real git. The executor starts every
# git as the leader of its own process group, so the group id is this shell's pid. With $hold naming a directory that
# does not exist yet, the first `bundle create` creates it, writes the bundle through the real git, creates
# $hold/written and stays in the same group until $release is written or the group is killed. With $commit_hold set,
# mark the first `update-ref` before executing it and wait for $commit_release.
await_release() {
    attempts=0
    until [ -f "$1" ]; do
        [ "$attempts" -lt 2000 ] || return 1
        attempts=$((attempts + 1))
        sleep 0.01
    done
}

printf '%s %s\n' "$$" "$*" >> "$groups"
previous=
for argument; do
    if [ -n "$commit_hold" ] && [ "$argument" = update-ref ] && mkdir "$commit_hold" 2>/dev/null; then
        : > "$commit_hold/entered"
        await_release "$commit_release" || exit
        exec git "$@"
    fi
    if [ -n "$hold" ] && [ "$previous" = bundle ] && [ "$argument" = create ] && mkdir "$hold" 2>/dev/null; then
        git "$@" || exit
        : > "$hold/written"
        if [ -n "$release" ]; then
            await_release "$release"
            exit "$?"
        fi
        exec sleep 120
    fi
    previous=$argument
done
exec git "$@"
