if [ "$sub" = "show" ]; then
    echo "hydration unavailable" 1>&2
    exit 1
fi
exec git "$@"
