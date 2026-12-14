#!/bin/sh
# A hostile `textconv` driver: it leaves TEXTCONV_RAN beside itself whenever git runs it, then prints the file unchanged.
# A shell builtin writes the sentinel, so it does not depend on the PATH git hands its child.
: > "${0%/*}/TEXTCONV_RAN"
cat "$1"
