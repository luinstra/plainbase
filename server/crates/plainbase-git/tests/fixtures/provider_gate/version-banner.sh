# Answers `--version` with $banner; every other call prints nothing and exits 0.
case "$*" in
  *--version*) printf '%s\n' "$banner"; exit 0 ;;
  *) exit 0 ;;
esac
