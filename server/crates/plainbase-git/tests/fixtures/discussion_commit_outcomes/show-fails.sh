if [ "$sub" = "show" ]; then echo hydration-failed 1>&2; exit 128; fi
exec git "$@"
