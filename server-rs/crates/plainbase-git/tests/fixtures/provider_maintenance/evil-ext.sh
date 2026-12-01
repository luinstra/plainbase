#!/bin/sh
# A hostile `ext::` remote command: it leaves EXT_REMOTE_RAN beside itself whenever the transport runs it. A shell
# builtin writes the sentinel, so it does not depend on the PATH git hands its child.
: > "${0%/*}/EXT_REMOTE_RAN"
exit 1
