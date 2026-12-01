#!/bin/sh
set -eu

# Messages use fixed text and numeric identities so they can be emitted directly as JSON.
log() {
    if [ "${PLAINBASE_LOG_FORMAT:-}" = json ]; then
        printf '{"level":"%s","target":"plainbase-entrypoint","fields":{"message":"%s"}}\n' "$1" "$2" >&2
    else
        printf '%s plainbase-entrypoint: %s\n' "$1" "$2" >&2
    fi
}

numeric_id() {
    case $2 in
        ''|*[!0123456789]*) ;;
        *)
            value=${2#"${2%%[!0]*}"}
            if [ -n "$value" ] && [ "${#value}" -le 10 ] && [ "$value" -le 4294967294 ]; then
                printf '%s\n' "$value"
                return
            fi
            ;;
    esac
    log ERROR "$1 must be a nonzero numeric ID from 1 to 4294967294."
    return 1
}

# Standalone CLI information needs neither volume setup nor service identity overrides.
case "$#:${1-}" in
    1:--version|1:-V|1:--help|1:-h|1:help)
        if [ "$(id -u)" = 0 ]; then
            exec setpriv --reuid=10001 --regid=10001 --clear-groups /opt/plainbase/bin/plainbase "$@"
        fi
        exec /opt/plainbase/bin/plainbase "$@"
        ;;
esac

export HOME=/data
if [ "$(id -u)" != 0 ]; then
    if [ ! -d /data ] || [ ! -w /data ] || [ ! -x /data ]; then
        log ERROR '/data is not writable. Chown the volume or start once without user: or --user so the image can fix ownership.'
        exit 1
    fi
    exec /opt/plainbase/bin/plainbase "$@"
fi

owner=10001:10001
if [ -d /content ]; then
    content_owner=$(stat -Lc '%u:%g' /content)
    if [ "${content_owner%:*}" != 0 ]; then
        owner=$content_owner
    fi
fi
run_uid=${owner%:*}
run_gid=${owner#*:}
if [ "${PLAINBASE_UID+x}" = x ]; then
    run_uid=$(numeric_id PLAINBASE_UID "$PLAINBASE_UID")
fi
if [ "${PLAINBASE_GID+x}" = x ]; then
    run_gid=$(numeric_id PLAINBASE_GID "$PLAINBASE_GID")
fi

data_owner=$(stat -c '%u:%g' /data)
if [ "$data_owner" != "$run_uid:$run_gid" ]; then
    log INFO "Changing ownership of /data from $data_owner to $run_uid:$run_gid."
    # Change the top-level owner last so a failed migration can be retried.
    find /data -mindepth 1 -maxdepth 1 -exec chown -hR -- "+$run_uid:+$run_gid" {} +
    chown -h -- "+$run_uid:+$run_gid" /data
fi

if ! setpriv --reuid="$run_uid" --regid="$run_gid" --clear-groups \
    /bin/sh -c '[ -d /data ] && [ -w /data ] && [ -x /data ]'; then
    log ERROR "/data is not writable by $run_uid:$run_gid. Check the state volume permissions."
    exit 1
fi

# Probe with a real write: Docker Desktop reports bind mounts as root-owned yet lets any uid write them.
if ! setpriv --reuid="$run_uid" --regid="$run_gid" --clear-groups \
    /bin/sh -c 'probe=$(mktemp /content/.plainbase-write-probe.XXXXXX 2>/dev/null) && rm -f "$probe"'; then
    log WARN "/content is not writable by $run_uid:$run_gid. Match PLAINBASE_UID and PLAINBASE_GID to the owner or mount /content read-only on purpose."
fi

exec setpriv --reuid="$run_uid" --regid="$run_gid" --clear-groups /opt/plainbase/bin/plainbase "$@"
