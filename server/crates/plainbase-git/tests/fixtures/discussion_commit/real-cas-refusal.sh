if [ "$sub" = "update-ref" ]; then
    old_head=$(git -C "$repo" rev-parse HEAD) || exit $?
    old_tree=$(git -C "$repo" rev-parse HEAD^{tree}) || exit $?
    branch=$(git -C "$repo" symbolic-ref HEAD) || exit $?
    external=$(printf "external commit\\n" |
        GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.test \
        GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.test \
        git -C "$repo" commit-tree "$old_tree" -p "$old_head") || exit $?
    git -C "$repo" update-ref "$branch" "$external" "$old_head" || exit $?
    moved=$(git -C "$repo" rev-parse HEAD) || exit $?
    [ "$moved" = "$external" ] || exit 1
    exec git "$@"
fi
if [ "$sub" = "merge-base" ]; then echo checked >> "$mergeBaseTally"; fi
exec git "$@"
