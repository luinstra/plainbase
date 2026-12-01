#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != rev-parse ]; do shift; done
[ "$#" -gt 0 ] || exit 99
shift
case "$*" in
    --show-toplevel) check=2 ;;
    --show-superproject-working-tree) check=3 ;;
    '--git-dir --git-common-dir') check=4 ;;
    *) exit 99 ;;
esac
printf '%s\n' "$check" >> "$HOME/calls"
cat "$HOME/$check.stdout"
cat "$HOME/$check.stderr" >&2
exit "$(cat "$HOME/$check.exit")"
