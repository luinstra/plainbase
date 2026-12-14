if [ "$sub" = "update-ref" ]; then
    git -C "$repo" "$@" || exit $?
    touch "$updated"
    sleep 60
fi
exec git -C "$repo" "$@"
