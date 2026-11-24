#!/bin/sh
# Stands in for git: the primary auto-maintenance command fails, the gc fallback runs the installed git with a trace2
# event log, and every other call passes straight through. Each maintenance call is recorded in $HOME, the executor's
# git-home. The executor clears PATH, so the installed git is named by the absolute path written in at install time.
# A call counts only when its arguments directly follow the executor's last pin, `-c core.fsmonitor=`, so a call that
# adds its own `-c` (which could undo a pin) is not recorded.
installed_git='@INSTALLED_GIT@'
case " $* " in
*" -c core.fsmonitor= maintenance run --auto --quiet ")
    printf 'maintenance run --auto --quiet\n' >> "$HOME/maintenance-calls"
    printf 'forced primary failure' >&2
    exit 17
    ;;
*" -c core.fsmonitor= gc --auto ")
    printf 'gc --auto\n' >> "$HOME/maintenance-calls"
    GIT_TRACE2_EVENT="$HOME/fallback-trace.json"
    export GIT_TRACE2_EVENT
    ;;
esac
exec "$installed_git" "$@"
