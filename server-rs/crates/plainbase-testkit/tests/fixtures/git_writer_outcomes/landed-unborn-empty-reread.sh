if [ "$sub" = "update-ref" ]; then
    git -C "$repo" "$@" || exit $?
    touch "$repo/update-ref-landed"
    exit 1
fi
if [ "$sub" = "rev-parse" ] && [ -f "$repo/update-ref-landed" ]; then
    verify=0
    for arg in "$@"; do if [ "$arg" = "--verify" ]; then verify=1; fi; done
    if [ "$verify" -eq 1 ]; then exit 1; fi
fi
exec git -C "$repo" "$@"
