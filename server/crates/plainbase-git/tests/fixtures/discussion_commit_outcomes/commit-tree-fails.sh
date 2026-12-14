if [ "$sub" = "commit-tree" ]; then echo commit-tree-failed 1>&2; exit 2; fi
exec git "$@"
