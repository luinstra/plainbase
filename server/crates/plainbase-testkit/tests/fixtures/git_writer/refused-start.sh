if [ "$sub" = "commit-tree" ] || [ "$sub" = "update-ref" ]; then
    echo commit-refused 1>&2
    exit 2
fi
exec git -C "$repo" "$@"
