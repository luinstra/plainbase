updateRefTally="$repo/unexpected-update-ref"
if [ "$sub" = "rev-parse" ]; then
    verify=0
    quiet=0
    combined=0
    for arg in "$@"; do
        [ "$arg" = "--verify" ] && verify=1
        [ "$arg" = "--quiet" ] && quiet=1
        [ "$arg" = "--symbolic-full-name" ] && combined=1
    done
    if [ "$combined" -eq 1 ] || { [ "$verify" -eq 1 ] && [ "$quiet" -eq 1 ]; }; then exit 1; fi
fi
if [ "$sub" = "update-ref" ]; then
    echo called >> "$updateRefTally"
    exec git -C "$repo" "$@"
fi
exec git -C "$repo" "$@"
