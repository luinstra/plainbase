if [ "$sub" = "show" ] && [ ! -f "$repo/external-before-hydration" ]; then
    landed=$(git -C "$repo" rev-parse HEAD) || exit $?
    tree=$(git -C "$repo" rev-parse "$landed^{tree}") || exit $?
    branch=$(git -C "$repo" symbolic-ref HEAD) || exit $?
    external=$(printf "external before hydration\\n" | GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.test GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.test git -C "$repo" commit-tree "$tree" -p "$landed") || exit $?
    git -C "$repo" update-ref "$branch" "$external" "$landed" || exit $?
    touch "$repo/external-before-hydration"
fi
exec git -C "$repo" "$@"
