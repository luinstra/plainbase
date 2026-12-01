# Finds the subcommand past the executor's leading `-C <dir>` and `-c <name=value>` pairs and other options, appends one
# `log` line to $tally for each `log` call, then runs the real git so the read still works.
sub=""
skip=0
for a in "$@"; do
  if [ $skip -eq 1 ]; then skip=0; continue; fi
  case "$a" in -C|-c) skip=1;; -*) ;; *) sub="$a"; break;; esac
done
[ "$sub" = log ] && echo log >> "$tally"
exec git "$@"
