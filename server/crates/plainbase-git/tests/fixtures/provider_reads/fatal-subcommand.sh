# Finds the subcommand past the executor's leading `-C <dir>` and `-c <name=value>` pairs and other options. The
# subcommand named $subcommand prints $stderr and exits 128; every other call runs the real git.
sub=""
skip=0
for a in "$@"; do
  if [ $skip -eq 1 ]; then skip=0; continue; fi
  case "$a" in -C|-c) skip=1;; -*) ;; *) sub="$a"; break;; esac
done
if [ "$sub" = "$subcommand" ]; then echo "$stderr" 1>&2; exit 128; fi
exec git "$@"
