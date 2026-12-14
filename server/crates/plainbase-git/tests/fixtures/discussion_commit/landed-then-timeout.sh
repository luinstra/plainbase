if [ "$sub" = "update-ref" ]; then
    git "$@" || exit $?
    sleep 3
    exit 1
fi
exec git "$@"
