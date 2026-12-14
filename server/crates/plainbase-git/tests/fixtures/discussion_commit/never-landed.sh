if [ "$sub" = "update-ref" ]; then
    sleep 3
    exec git "$@"
fi
exec git "$@"
