if [ "$sub" = "update-ref" ]; then echo unborn-refused 1>&2; exit 1; fi
if [ "$sub" = "rev-parse" ]; then
    verify=0
    quiet=0
    for arg in "$@"; do
        [ "$arg" = "--verify" ] && verify=1
        [ "$arg" = "--quiet" ] && quiet=1
    done
    if [ "$verify" -eq 1 ]; then
        if [ "$quiet" -ne 1 ]; then echo expected-quiet-verify 1>&2; exit 128; fi
        touch "$quietVerify"
    fi
fi
exec git -C "$repo" "$@"
