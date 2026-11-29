#!/bin/sh
set -eu
umask 077

if [ "$#" -ne 2 ]; then
    printf 'Usage: %s <kotlin-launcher> <rust-binary>\n' "$0" >&2
    exit 2
fi
case $1 in /*) kotlin=$1 ;; *) kotlin=$PWD/$1 ;; esac
case $2 in /*) rust=$2 ;; *) rust=$PWD/$2 ;; esac

step='prepare disposable fixture'
tmp=''
server_pid=''
cleanup() {
    if [ -n "$server_pid" ]; then
        kill -KILL "$server_pid" 2>/dev/null || :
        wait "$server_pid" 2>/dev/null || :
    fi
    if [ "$1" -ne 0 ]; then
        printf 'FAIL [%s] (exit %s)\n' "$step" "$1" >&2
        if [ -n "$tmp" ] && [ -f "$tmp/server.log" ]; then
            cat "$tmp/server.log" >&2
        fi
    fi
    if [ -n "$tmp" ]; then rm -rf "$tmp"; fi
}
trap 'cleanup "$?"' 0
trap 'exit 130' INT
trap 'exit 143' TERM

fail() { printf '%s\n' "$*" >&2; exit 1; }
begin() { step=$1; printf '%s\n' "$step"; }
for executable in "$kotlin" "$rust"; do
    [ -f "$executable" ] && [ -x "$executable" ] || fail "Expected an executable file at $executable"
done
for tool in curl sqlite3; do
    command -v "$tool" >/dev/null || fail "Missing $tool"
done

tmp=$(mktemp -d "${TMPDIR:-/tmp}/plainbase-rollback.XXXXXXXX")
cd "$tmp"
tmp=$(pwd -P)
state=$tmp/state
mkdir "$state" content
cat > "$state/plainbase.conf" <<'EOF'
contentDir = "content"
host = "127.0.0.1"
port = 0
auth { mode = "builtin" }
git { enabled = false }
EOF
cat > "$state/plainbase.toml" <<'EOF'
contentDir = "content"
host = "127.0.0.1"
port = 0
[auth]
mode = "builtin"
[git]
enabled = false
EOF

plainbase() {
    exec env -i PATH="$PATH" HOME="${HOME:-$tmp}" JAVA_HOME="${JAVA_HOME:-}" DATA_DIR="$state" "$@"
}

start_server() {
    (plainbase "$1" serve) > "$tmp/server.log" 2>&1 &
    server_pid=$!
    remaining=60
    while [ "$remaining" -gt 0 ]; do
        kill -0 "$server_pid" 2>/dev/null || fail 'Server exited before readiness'
        port=$(sed -n 's/.*Responding at http:\/\/127\.0\.0\.1:\([1-9][0-9]*\).*/\1/p' "$tmp/server.log")
        if [ -n "$port" ]; then
            base=http://127.0.0.1:$port
            if curl -q -fsS --noproxy '*' --max-time 1 "$base/healthz" >/dev/null 2>&1; then
                return
            fi
        fi
        remaining=$((remaining - 1))
        sleep 1
    done
    fail 'Server did not become healthy'
}

stop_server() {
    kill -TERM "$server_pid"
    remaining=30
    while kill -0 "$server_pid" 2>/dev/null; do
        [ "$remaining" -gt 0 ] || fail 'Server did not exit after SIGTERM'
        remaining=$((remaining - 1))
        sleep 1
    done
    status=0
    wait "$server_pid" || status=$?
    server_pid=''
    [ "$status" -eq 143 ] || fail "Expected SIGTERM exit 143, got $status"
    grep -Fq 'shutdown complete in ' "$tmp/server.log" || fail 'Server did not report shutdown completion'
}

request() {
    expected=$1 path=$2
    shift 2
    code=$(curl -q -sS --noproxy '*' --max-time 20 -o "$tmp/response" -D "$tmp/headers" \
        -w '%{http_code}' "$@" "$base/api/v1$path")
    [ "$code" = "$expected" ] || fail "$path returned HTTP $code, expected $expected"
}

# These DTO fields contain only generated UUIDs or base64url credentials.
json_value() {
    sed -n 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*"\([A-Za-z0-9_-][A-Za-z0-9_-]*\)".*/\1/p' "$tmp/response"
}

write_as_admin() {
    write_status=$1 write_path=$2
    shift 2
    request "$write_status" "$write_path" -b "$tmp/session" -H "X-CSRF-Token: $csrf" "$@"
}

edit_page() {
    request 200 "/pages/$1" -b "$tmp/session"
    etag=$(awk 'tolower($1) == "etag:" { sub(/\r$/, "", $2); print $2 }' "$tmp/headers")
    [ -n "$etag" ] || fail "Missing ETag for $1"
    request 200 "/pages/$1" -b "$tmp/session" -H 'Accept: text/markdown'
    cp "$tmp/response" "$tmp/edit.md"
    printf '\n%s\n' "$2" >> "$tmp/edit.md"
    write_as_admin 200 "/pages/$1" -X PUT -H "If-Match: $etag" -H 'Content-Type: text/markdown' \
        --data-binary "@$tmp/edit.md"
}

find_both_pages() {
    request 200 '/search?q=handoffrehearsal' -H "Authorization: Bearer $rust_token"
    for page in "$first_page" "$second_page"; do
        grep -Eq '"page_id"[[:space:]]*:[[:space:]]*"'"$page"'"' "$tmp/response" || fail "Search missed page $page"
    done
}

read_sqlite() { sqlite3 -init /dev/null -batch -bail -noheader -readonly "$@"; }

search_schema() (
    cd "$state" || exit
    # A closed WAL database may need its sidecars recreated. Open the existing
    # database without CREATE and forbid SQL writes.
    sqlite3 -init /dev/null -batch -bail -noheader 'file:search.db?mode=rw' \
        "PRAGMA query_only=ON; SELECT value FROM search_meta WHERE key = 'schema_version';"
)

begin '1. Kotlin creates an admin and creates and edits the first page'
(plainbase "$kotlin" admin setup-token) > "$tmp/setup-cli"
setup_token=$(awk '/^store this now/ { print previous; exit } NF { previous = $0 }' "$tmp/setup-cli")
case $setup_token in ''|*[!A-Za-z0-9_-]*) fail 'Could not read Kotlin setup token' ;; esac
start_server "$kotlin"
request 201 /setup/consume -c "$tmp/session" -H 'Content-Type: application/json' \
    --data-binary '{"token":"'"$setup_token"'","username":"rollback-admin","password":"rollback-fixture-password"}'
csrf=$(json_value csrf_token)
[ -n "$csrf" ] || fail 'Kotlin setup returned no CSRF token'
write_as_admin 201 /pages -H 'Content-Type: application/json' \
    --data-binary '{"root":"docs","title":"Kotlin original","body":"handoffrehearsal\n"}'
first_page=$(json_value id)
[ -n "$first_page" ] || fail 'Kotlin create returned no page ID'
edit_page "$first_page" 'Edited by Kotlin.'
stop_server
[ "$(read_sqlite "$state/plainbase.db" 'PRAGMA user_version;')" = 18 ] || fail 'Expected Kotlin to start at schema 18'

begin '2. Rust reads and writes, mints a token, reindexes offline, and searches after restart'
start_server "$rust"
request 200 /login -c "$tmp/session" -H 'Content-Type: application/json' \
    --data-binary '{"username":"rollback-admin","password":"rollback-fixture-password"}'
csrf=$(json_value csrf_token)
[ -n "$csrf" ] || fail 'Rust login returned no CSRF token'
request 200 "/pages/$first_page" -b "$tmp/session" -H 'Accept: text/markdown'
grep -Fxq 'Edited by Kotlin.' "$tmp/response" || fail 'Rust read missed the Kotlin edit'
edit_page "$first_page" 'Edited by Rust.'
request 200 "/pages/$first_page" -b "$tmp/session" -H 'Accept: text/markdown'
grep -Fxq 'Edited by Rust.' "$tmp/response" || fail 'Rust read missed the Rust edit'
cp "$tmp/response" "$tmp/first.md"
write_as_admin 201 /pages -H 'Content-Type: application/json' \
    --data-binary '{"root":"docs","title":"Rust addition","body":"handoffrehearsal\nCreated by Rust.\n"}'
second_page=$(json_value id)
[ -n "$second_page" ] && [ "$first_page" != "$second_page" ] || fail 'Rust create returned no distinct page ID'
request 200 "/pages/$second_page" -b "$tmp/session" -H 'Accept: text/markdown'
grep -Fxq 'Created by Rust.' "$tmp/response" || fail 'Rust read missed the Rust-created content'
cp "$tmp/response" "$tmp/second.md"
write_as_admin 201 /admin/tokens -H 'Content-Type: application/json' \
    --data-binary '{"label":"rollback-rehearsal","mode":"read-only"}'
rust_token=$(json_value plaintext)
case $rust_token in pb_?*) ;; *) fail 'Rust mint returned no bearer token' ;; esac
stop_server
(plainbase "$rust" reindex)
start_server "$rust"
find_both_pages
stop_server
rust_search_schema=$(search_schema)
[ -n "$rust_search_schema" ] || fail 'Missing Rust search schema version'

begin '3. The shared application database is intact at schema 18'
db_check=$(read_sqlite "$state/plainbase.db" 'PRAGMA user_version; PRAGMA integrity_check;')
printf '%s\n' "$db_check"
[ "$db_check" = "$(printf '18\nok')" ] || fail 'Expected schema 18 and integrity check ok'

begin '4. Kotlin rolls back on the same state, accepts the Rust token, and rebuilds search'
start_server "$kotlin"
request 401 "/pages/$first_page"
request 200 "/pages/$first_page" -H "Authorization: Bearer $rust_token" -H 'Accept: text/markdown'
cmp -s "$tmp/first.md" "$tmp/response" || fail 'Kotlin read changed the Rust-edited page'
request 200 "/pages/$second_page" -H "Authorization: Bearer $rust_token" -H 'Accept: text/markdown'
cmp -s "$tmp/second.md" "$tmp/response" || fail 'Kotlin read changed the Rust-created page'
find_both_pages
stop_server
kotlin_search_schema=$(search_schema)
[ -n "$kotlin_search_schema" ] && [ "$kotlin_search_schema" != "$rust_search_schema" ] \
    || fail 'Kotlin did not replace the Rust search schema'

begin '5. Kotlin serves with a stale Rust history-bundle lock'
mkdir -p "$state/tmp"
: > "$state/tmp/history.bundle.lock"
start_server "$kotlin"
request 200 "/pages/$first_page" -H "Authorization: Bearer $rust_token" -H 'Accept: text/markdown'
cmp -s "$tmp/first.md" "$tmp/response" || fail 'Kotlin read with stale bundle lock changed the page'
stop_server
printf '%s\n' 'WARNING: tmp/history.bundle.lock must be removed when no server runs.' >&2
printf '%s\n' 'Rollback rehearsal passed.'
