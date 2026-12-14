if [ "$sub" = "update-ref" ]; then
    echo "refused" 1>&2
    exit 1
fi
exec git "$@"
