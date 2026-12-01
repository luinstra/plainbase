#!/usr/bin/env bash
# Run as a non-root Linux host user with a local, rootful Docker daemon and no UID/GID remapping.
set -euo pipefail

if [[ $# != 1 ]]; then
    printf 'Usage: %s <new-image>\n' "$0" >&2
    exit 2
fi

new_image=$1
old_image=ghcr.io/luinstra/plainbase:0.7.0
step='prepare disposable Docker fixtures'
tmp=''
container=''
volumes=()
cleanup() {
    local status=$? volume
    if (( status != 0 )); then
        printf 'FAIL [%s] (exit %s)\n' "$step" "$status" >&2
        if [[ -n $container ]]; then docker logs "$container" >&2 || true; fi
    fi
    if [[ -n $container ]]; then docker rm -fv "$container" >/dev/null 2>&1 || true; fi
    for volume in "${volumes[@]}"; do
        docker volume rm "$volume" >/dev/null 2>&1 || true
    done
    if [[ -n $tmp ]]; then rm -rf -- "$tmp" || true; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

begin() { step=$1; printf '%s\n' "$step"; }
fail() { printf '%s\n' "$*" >&2; exit 1; }
expect() { [[ $1 == "$2" ]] || fail "$3: expected '$2', got '$1'"; }

begin "$step"
command -v docker >/dev/null || fail 'Missing docker'
command -v jq >/dev/null || fail 'Missing jq'
host_uid=$(id -u)
[[ $host_uid != 0 ]] || fail 'Run this smoke as a non-root host user'
tmp=$(mktemp -d)
suffix=${tmp##*/}
container=plainbase-upgrade-$suffix
state=$container-state
override_state=$container-override
user_state=$container-user
root_state=$container-root-state
root_content=$container-root-content
volumes=("$state" "$override_state" "$user_state" "$root_state" "$root_content")
content=$tmp/content
mkdir -m 755 "$content"
for page in legacy upgrade; do
    if [[ $page == legacy ]]; then tail=1; else tail=2; fi
    printf -- '---\nid: 11111111-1111-4111-8111-11111111111%s\ntitle: %s\n---\n\nOriginal %s.\n' \
        "$tail" "$page" "$page" > "$content/$page.md"
done
printf '# Persistent identity\n\nThis page has no frontmatter ID.\n' > "$content/persistent.md"
chmod 644 "$content/"*.md
content_owner=$(stat -c '%u:%g' "$content")
expect "${content_owner%:*}" "$host_uid" 'host content UID'
page_owner=$(stat -c '%u:%g' "$content/upgrade.md")
expect "${page_owner%:*}" "$host_uid" 'host page UID before editing'
docker pull "$old_image" >/dev/null

start() {
    local image=$1 volume=$2 content_mount=$3
    shift 3
    docker run -d --name "$container" -v "$volume:/data" -v "$content_mount:/content" \
        -e PLAINBASE_AUTH_MODE=off "$@" "$image" >/dev/null
}

request() {
    local path=$1
    shift
    docker exec -i "$container" curl -q -fsS --noproxy '*' --max-time 10 "$@" "http://127.0.0.1:8080$path"
}

wait_healthy() {
    local attempt
    for (( attempt=0; attempt<60; attempt++ )); do
        if request /healthz --max-time 2 >/dev/null 2>&1; then return; fi
        expect "$(docker inspect -f '{{.State.Running}}' "$container")" true 'container running before readiness'
        sleep 1
    done
    fail 'Timed out waiting for /healthz'
}

expect_start_failure() {
    local attempt
    for (( attempt=0; attempt<10; attempt++ )); do
        if [[ $(docker inspect -f '{{.State.Running}}' "$container") == false ]]; then break; fi
        sleep 1
    done
    expect "$(docker inspect -f '{{.State.Running}}' "$container")" false 'failed start exited promptly'
    expect "$(docker inspect -f '{{.State.ExitCode}}' "$container")" 1 'failed start exit code'
}

remove_container() { docker rm -v "$container" >/dev/null; }
stop() { docker stop --signal SIGTERM --time 30 "$container" >/dev/null; }

read_page() { request "/api/v1/pages/by-path/docs/$1"; }
assert_page_contains() {
    read_page "$1" | jq -e --arg marker "$2" '.markdown | contains($marker)' >/dev/null \
        || fail "Page $1 did not contain '$2'"
}
edit_page() {
    local page=$1 marker=$2 json id hash
    json=$(read_page "$page")
    id=$(jq -er '.id' <<< "$json")
    hash=$(jq -er '.content_hash' <<< "$json")
    jq -rj --arg marker "$marker" '.markdown + "\n\n" + $marker + "\n"' <<< "$json" \
        | request "/api/v1/pages/$id" -X PUT -H 'Content-Type: text/markdown' -H "If-Match: \"$hash\"" \
            --data-binary @- >/dev/null
    assert_page_contains "$page" "$marker"
}
page_id() { read_page "$1" | jq -er '.id'; }

state_owners() {
    local volume=$1
    shift
    docker run --rm --user 0:0 -v "$volume:/data" --entrypoint stat "$new_image" -c '%u:%g' /data "$@"
}

server_identity() {
    docker exec -i "$container" sh -s <<'SH'
for pid in $(cat /proc/1/task/1/children); do
    if [ "$(cat "/proc/$pid/comm" 2>/dev/null)" = plainbase ]; then
        awk '/^Uid:/ { uid = $3 } /^Gid:/ { print uid ":" $3 }' "/proc/$pid/status"
        exit
    fi
done
exit 1
SH
}

begin '1. Run 0.7.0 and confirm root-owned state'
start "$old_image" "$state" "$content"
wait_healthy
persistent_id=$(page_id persistent)
legacy_edit='Edited by 0.7.0 before the upgrade.'
edit_page legacy "$legacy_edit"
# The old root server can replace this host fixture with a root-owned mode-0600 file.
docker exec "$container" chmod a+r /content/legacy.md
grep -Fq "$legacy_edit" "$content/legacy.md" || fail '0.7.0 API edit was missing from the host file'
expect "$(state_owners "$state" /data/plainbase.db)" $'0:0\n0:0' '0.7.0 state directory and database ownership'
readonly_state="type=volume,source=$state,target=/data,readonly"
cli_version=$(docker run --rm --mount "$readonly_state" -e PLAINBASE_COMMAND_EVENTS=invalid "$new_image" --version)
cli_help=$(docker run --rm --user "$content_owner" --mount "$readonly_state" "$new_image" --help)
[[ $cli_help == *'Usage: plainbase'* && $cli_help == *'--version'* ]] || fail 'New image did not print general CLI help'
expect "$(state_owners "$state" /data/plainbase.db)" $'0:0\n0:0' 'state ownership after new image CLI checks'
stop
remove_container

begin '2. Upgrade the volume, edit bind-mounted content and stop with SIGTERM'
start "$new_image" "$state" "$content"
wait_healthy
expect "$cli_version" "plainbase $(request /healthz | jq -er .version)" 'new image CLI version matches healthz'
expect "$(server_identity)" "$content_owner" '0.8 server UID:GID'
expect "$(docker exec "$container" stat -c '%u:%g' /data /data/plainbase.db)" \
    "$content_owner"$'\n'"$content_owner" 'migrated state directory and database ownership'
expect "$(page_id persistent)" "$persistent_id" 'persistent page ID after upgrade'
assert_page_contains legacy "$legacy_edit"
upgrade_edit='Edited by the non-root server after the upgrade.'
edit_page upgrade "$upgrade_edit"
grep -Fq "$upgrade_edit" "$content/upgrade.md" || fail '0.8 API edit was missing from the host file'
expect "$(stat -c '%u:%g' "$content/upgrade.md")" "$page_owner" 'host page ownership after editing'
stop
expect "$(docker inspect -f '{{.State.ExitCode}}' "$container")" 143 'new server exit after SIGTERM'
remove_container

begin '3. Roll back to 0.7.0 on the same state and content'
start "$old_image" "$state" "$content"
wait_healthy
expect "$(page_id persistent)" "$persistent_id" 'persistent page ID after rollback'
assert_page_contains upgrade "$upgrade_edit"
stop
remove_container

begin '4a. Reject a zero GID before changing state ownership'
override_uid=24681
override_gid=24682
docker run --rm --user 0:0 -v "$root_content:/content" --entrypoint sh "$new_image" -eu -c '
    printf "# Root-owned content\n\nReadable without write access.\n" > /content/root-owned.md
    chmod 755 /content
    chmod 644 /content/root-owned.md
'
docker run --rm --user 0:0 -v "$override_state:/data" --entrypoint sh "$new_image" -eu -c '
    touch /data/sentinel
    ln -s /content/root-owned.md /data/content-link
'
start "$new_image" "$override_state" "$root_content" -e PLAINBASE_UID="$override_uid" -e PLAINBASE_GID=0
expect_start_failure
docker logs "$container" 2>&1 | grep -F 'PLAINBASE_GID must be a nonzero numeric ID' >/dev/null
remove_container
expect "$(state_owners "$override_state" /data/sentinel)" $'0:0\n0:0' 'state ownership after invalid override'

begin '4b. Keep the old volume owner when a descendant cannot be changed'
touch "$tmp/read-only-sentinel"
start "$new_image" "$override_state" "$root_content" -e PLAINBASE_UID="$override_uid" -e PLAINBASE_GID="$override_gid" \
    --mount "type=bind,source=$tmp/read-only-sentinel,target=/data/sentinel,readonly"
expect_start_failure
docker logs "$container" 2>&1 | grep -F 'Read-only file system' >/dev/null
remove_container
expect "$(state_owners "$override_state" /data/sentinel)" $'0:0\n0:0' 'state ownership after failed migration'

begin '4c. Start with a valid PLAINBASE_UID and PLAINBASE_GID override'
start "$new_image" "$override_state" "$root_content" -e PLAINBASE_UID="$override_uid" -e PLAINBASE_GID="$override_gid"
wait_healthy
expect "$(server_identity)" "$override_uid:$override_gid" 'server UID:GID with override'
expect "$(docker exec "$container" stat -c '%u:%g' /data/sentinel)" \
    "$override_uid:$override_gid" 'migrated sentinel ownership after retry'
assert_page_contains root-owned 'Readable without write access.'
stop
remove_container

begin '4d. Reject an explicit non-root --user with unprepared state'
explicit_user=24683:24684
start "$new_image" "$user_state" "$root_content" --user "$explicit_user"
expect_start_failure
docker logs "$container" 2>&1 | grep -F 'Chown the volume or start once without user:' >/dev/null
remove_container

begin '4e. Start directly with an explicit non-root --user and prepared state'
docker run --rm --user 0:0 -v "$user_state:/data" --entrypoint chown "$new_image" "$explicit_user" /data
start "$new_image" "$user_state" "$root_content" --user "$explicit_user"
wait_healthy
expect "$(server_identity)" "$explicit_user" 'server UID:GID with --user'
assert_page_contains root-owned 'Readable without write access.'
stop
remove_container

begin '5. Serve reads from root-owned content with the fallback UID:GID'
start "$new_image" "$root_state" "$root_content"
wait_healthy
expect "$(server_identity)" 10001:10001 'server UID:GID with root-owned content'
docker logs "$container" 2>&1 | grep -F '/content is not writable by 10001:10001' >/dev/null
assert_page_contains root-owned 'Readable without write access.'
expect "$(docker exec "$container" stat -c '%u:%g:%a' /content /content/root-owned.md)" \
    $'0:0:755\n0:0:644' 'root-owned content metadata'
stop
remove_container

printf 'Docker upgrade smoke passed.\n'
