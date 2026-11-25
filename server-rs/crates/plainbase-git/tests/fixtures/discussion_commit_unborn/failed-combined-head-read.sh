if [ "$sub" = "rev-parse" ] && [ ! -f "$failedHead" ]; then
    for arg in "$@"; do
        if [ "$arg" = "--symbolic-full-name" ]; then
            touch "$failedHead"
            echo transient-head-failure 1>&2
            exit 128
        fi
    done
fi
if [ "$sub" = "update-ref" ]; then echo called >> "$updateRefTally"; fi
exec git -C "$repo" "$@"
