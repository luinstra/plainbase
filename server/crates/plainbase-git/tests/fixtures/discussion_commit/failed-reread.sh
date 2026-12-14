if [ "$sub" = "update-ref" ]; then
    git -C "$repo" "$@" || exit $?
    touch "$repo/update-ref-landed"
    exit 1
fi
if [ "$sub" = "rev-parse" ] && [ -f "$repo/update-ref-landed" ]; then
    for arg in "$@"; do
        if [ "$arg" = "--verify" ]; then echo unreadable 1>&2; exit 128; fi
    done
fi
exec git -C "$repo" "$@"
