if [ "$sub" = "update-ref" ]; then echo refused 1>&2; exit 1; fi
if [ "$sub" = "merge-base" ]; then echo uncertain 1>&2; exit 2; fi
exec git "$@"
