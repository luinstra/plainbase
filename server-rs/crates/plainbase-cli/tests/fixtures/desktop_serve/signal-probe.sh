trap '' TERM
printf 'READY\n'
IFS= read -r marker || exit 2
printf '%s\n' "$marker"
