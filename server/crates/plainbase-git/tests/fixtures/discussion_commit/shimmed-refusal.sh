if [ "$sub" = "update-ref" ]; then exit 1; fi
if [ "$sub" = "merge-base" ]; then echo checked >> "$tally"; fi
exec git "$@"
