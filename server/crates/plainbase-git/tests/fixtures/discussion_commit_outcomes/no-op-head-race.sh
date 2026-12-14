if [ "$sub" = "write-tree" ] && [ ! -f "$writeTreeSeen" ]; then
    old_head=$(git -C "$repo" rev-parse HEAD) || exit $?
    tree=$(git -C "$repo" rev-parse "$old_head^{tree}") || exit $?
    branch=$(git -C "$repo" symbolic-ref HEAD) || exit $?
    external=$(printf "external no-op race\\n" | GIT_AUTHOR_NAME=External GIT_AUTHOR_EMAIL=external@example.test GIT_COMMITTER_NAME=External GIT_COMMITTER_EMAIL=external@example.test git -C "$repo" commit-tree "$tree" -p "$old_head") || exit $?
    git -C "$repo" update-ref "$branch" "$external" "$old_head" || exit $?
    touch "$writeTreeSeen"
fi
if [ "$sub" = "rev-parse" ] && [ -f "$writeTreeSeen" ]; then
    verify=0
    quiet=0
    for arg in "$@"; do
        [ "$arg" = "--verify" ] && verify=1
        [ "$arg" = "--quiet" ] && quiet=1
    done
    if [ "$verify" -eq 1 ] && [ "$quiet" -eq 1 ]; then
        if [ "$readOutcome" = "absent" ]; then exit 1; fi
        if [ "$readOutcome" = "failed" ]; then echo head-read-failed 1>&2; exit 128; fi
    fi
fi
if [ "$sub" = "update-ref" ]; then echo called >> "$updateRefTally"; fi
exec git -C "$repo" "$@"
