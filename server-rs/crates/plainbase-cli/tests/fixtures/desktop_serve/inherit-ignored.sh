trap '' "$1" || exit
shift
exec "$@"
