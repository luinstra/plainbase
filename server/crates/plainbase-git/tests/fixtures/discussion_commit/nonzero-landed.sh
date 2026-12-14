if [ "$sub" = "update-ref" ]; then
    git "$@"
    exit 1
fi
if [ "$sub" = "merge-base" ]; then echo checked >> "$tally"; fi
exec git "$@"
