#!/bin/sh
# Stands in for git: every call runs the real binary, except that the first call of one target subcommand pauses,
# before or after the real call, until the test has acted out of band and released it. The executor clears the
# environment, so there is no PATH: the real git, the target and the mode come from files beside this script.
control=${0%/*}
IFS= read -r git < "$control/real-git"
IFS= read -r target < "$control/target"
IFS= read -r mode < "$control/mode"

# The executor puts `-C <work tree>` and its `-c` pins before the caller's arguments, and some reads add their own
# `-c`, so the subcommand is the first argument after those pairs.
subcommand=
skip=
for arg in "$@"; do
    if [ -n "$skip" ]; then
        skip=
        continue
    fi
    case $arg in
        -C | -c) skip=1 ;;
        *)
            subcommand=$arg
            break
            ;;
    esac
done

# mkdir is atomic, so exactly one call claims the pause. Every other call is the real git, stdin and stdout untouched.
if [ "$subcommand" != "$target" ] || ! /bin/mkdir "$control/claimed" 2>/dev/null; then
    exec "$git" "$@"
fi

pause() {
    : > "$control/reached"
    while [ ! -e "$control/released" ]; do
        /bin/sleep 0.01
    done
}

if [ "$mode" = before ]; then
    pause
    exec "$git" "$@"
fi
"$git" "$@"
status=$?
pause
exit "$status"
