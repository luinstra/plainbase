if [ "$sub" = "update-ref" ]; then
    git "$@" || exit $?
    landed=$(git -C "$repo" rev-parse HEAD) || exit $?
    tree=$(git -C "$repo" rev-parse "$landed^{tree}") || exit $?
    branch=$(git -C "$repo" symbolic-ref HEAD) || exit $?
    external=$(printf "external descendant\\n" |
        GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.test \
        GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.test \
        git -C "$repo" commit-tree "$tree" -p "$landed") || exit $?
    git -C "$repo" update-ref "$branch" "$external" "$landed" || exit $?
    exit 1
fi
exec git "$@"
