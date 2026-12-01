#!/bin/sh
# A hostile `diff.external` driver: it leaves EXT_RAN beside itself whenever git runs it. A shell builtin writes the
# sentinel, so it does not depend on the PATH git hands its child.
: > "${0%/*}/EXT_RAN"
exit 0
