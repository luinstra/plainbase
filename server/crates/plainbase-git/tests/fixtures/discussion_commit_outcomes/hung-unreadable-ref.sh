if [ "$sub" = "update-ref" ]; then
    git -C "$repo" "$@" || exit $?
    touch "$updated"
    sleep 60
fi
if [ "$sub" = "rev-parse" ] && [ -f "$updated" ]; then
    for arg in "$@"; do
        if [ "$arg" = "--verify" ]; then echo interrupted-ref-read 1>&2; exit 2; fi
    done
fi
exec git -C "$repo" "$@"
