# Fails the first `--show-object-format` probe (it leaves $failed_probe behind), then runs every call through the real
# git in $root.
show=0
for a in "$@"; do if [ "$a" = --show-object-format ]; then show=1; fi; done
if [ "$show" -eq 1 ]; then
  if [ ! -f "$failed_probe" ]; then touch "$failed_probe"; echo transient-probe-failure 1>&2; exit 128; fi
fi
exec git -C "$root" "$@"
