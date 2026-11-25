#!/bin/sh
# A hostile `gpg.program`: it leaves GPG_RAN beside itself whenever git runs it. A shell builtin writes the sentinel, so
# it does not depend on the PATH git hands its child.
: > "${0%/*}/GPG_RAN"
exit 0
