if [ "$sub" = "commit-tree" ]; then echo commit-tree-refused 1>&2; exit 2; fi
exec git -C "$repo" "$@"
