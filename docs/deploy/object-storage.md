# Object-storage backend (`storage.backend=object`)

Plainbase can serve an S3-compatible **bucket** as its authoritative content store instead of a local
directory. The bucket is the canonical tree (a plain set of objects any S3 tool can read). The server
hydrates the mirrored content in `DATA_DIR/mirror` at boot and keeps it current with a background poll.
On filesystems that keep NFC and NFD names apart, a folder the bucket respells while the server runs
needs a restart for as long as its old mirror folder survives (see
[Respelled folders](../operating-plainbase.md#respelled-folders-on-linux)).
With Git enabled, stop Plainbase and preserve `DATA_DIR/mirror/.git` or verify that the remote bundle
contains its current tip before discarding the mirror. **Cloudflare R2 is the primary target.** AWS S3
and other S3-compatible stores are intended compatibility targets. See also
[ADR-0010](../decisions/0010-object-storage-backend.md) for the design record and
[operating-plainbase.md](../operating-plainbase.md#backups) for backups and disaster-recovery drills.

## R2 walkthrough (the primary path)

Use this walkthrough for a new object-backed service. When switching an existing local service,
stop it and [copy its content to the bucket](#migrating-a-local-tree-into-a-bucket). Verify the
intended bucket and prefix contain the tree before starting in object mode.

1. Create an R2 bucket in the Cloudflare dashboard.
2. Mint an **R2 API token** scoped to that one bucket, with **Object Read & Write** permission (why
   write, not just read, is [Least-privilege IAM](#least-privilege-iam-stated-honestly) below).
3. For a new service, select a dedicated absolute `DATA_DIR` under a directory owned by the
   service user, on a case-sensitive volume
   ([case-only clashes](../operating-plainbase.md#case-only-clashes) are unsupported elsewhere).
   Replace the sample path and create the private state directory as that user:

   ```sh
   export DATA_DIR=/absolute/service-state/plainbase-r2
   mkdir -m 700 "$DATA_DIR"
   ```

   Continue after the directory has been created.
4. Point Plainbase at the bucket. Supply the access credentials via **env only**. Other storage
   settings can also go in `DATA_DIR/plainbase.toml`.

   ```sh
   export PLAINBASE_STORAGE_BACKEND=object
   export PLAINBASE_S3_ENDPOINT='https://<account-id>.r2.cloudflarestorage.com'
   export PLAINBASE_S3_BUCKET='<your-bucket>'
   export PLAINBASE_S3_ACCESS_KEY_ID='<r2-access-key-id>'
   export PLAINBASE_S3_SECRET_ACCESS_KEY='<r2-secret-access-key>'
   # Defaults already orient to R2: PLAINBASE_S3_REGION=auto, PLAINBASE_S3_PATH_STYLE=true.
   # Optional: PLAINBASE_S3_PREFIX=docs   (serve a subtree; empty = bucket root)
   ./plainbase serve
   ```

The first boot LISTs the bucket, hydrates the mirror, then serves. `CONTENT_DIR` is ignored in object
mode (an explicitly set `CONTENT_DIR` warns). The full key reference is in
[configuration.md](../configuration.md#reference-table) (the `PLAINBASE_S3_*` rows).

## S3 compatibility variant

Use the same configuration keys for compatible providers. For AWS S3, set the endpoint, region and
addressing style as follows.

```sh
export PLAINBASE_S3_ENDPOINT='https://s3.<region>.amazonaws.com'
export PLAINBASE_S3_REGION='<region>'          # a real AWS region, not `auto`
export PLAINBASE_S3_PATH_STYLE=false         # AWS uses virtual-hosted-style addressing
```

The adapter handles provider differences in conditional-write status codes, LIST key encoding and ETag
forms. Credentialed 0.8 results are pending. For AWS S3 and any other provider you plan to deploy,
verify conditional creates and replacements, LIST key encoding and GET of a decoded key with
`plainbase s3-smoke` on a scratch bucket. Set the five required `PLAINBASE_SMOKE_*` variables
separately from the service's `PLAINBASE_S3_*` settings. The
[pre-release checklist](../DEVELOPMENT.md#pre-release-checklist) lists them and the AWS addressing
option. See the provider-semantics table in [ADR-0010](../decisions/0010-object-storage-backend.md).

## One instance per bucket (the v1 rule)

**Run exactly one Plainbase instance against a bucket.** The single-writer posture is enforced locally
by the `DataDirLock` on `DATA_DIR`, and by this deployment rule at the bucket. Concretely, if a second
instance writes to the same bucket:

- **Content stays lost-update-safe** - writes use conditional PUTs, so a racing write is refused, never
  silently clobbered.
- **But the loser's local mirror/etag map goes incoherent** until it re-hydrates, and both instances
  race the single `.plainbase/history.bundle` key, so out-of-order bundle PUTs can regress the DR
  artifact. The blast radius is instance-local staleness, never content loss.

Use the local state lock and the one-instance deployment rule together. Plainbase has no bucket lease.

**Scale-to-zero / serverless is a configuration trap.** A native binary makes it easy to fan out N
serverless instances against one bucket; serverless concurrency greater than 1 against a single bucket
is a **configuration error**. One-instance-per-bucket binds every deploy shape, including scale-to-zero
and serverless-fanout.

## Least-privilege IAM, stated honestly

The object-mode boot's first bucket LIST checks TLS, SigV4 credentials and list permission.
Verify object-read permission by fetching a known in-prefix object directly from the bucket with
the service credentials. A warm mirror can serve page reads without sending a GET to the bucket.
Grant PUT alongside GET and LIST. Boot has no PUT probe, and a save whose PUT is denied with 403
returns a retryable 503 until the grant is corrected.

Concrete grants:

- **R2:** an API token with **Object Read & Write**, scoped to the one bucket.
- **AWS S3:** `s3:GetObject`, `s3:PutObject`, `s3:ListBucket` on the bucket/prefix.

`s3:DeleteObject` is **not** needed on the content bucket - the server never deletes bucket objects on
the serving path (its only delete is a local mirror file). Bucket DELETE is exercised only by
`plainbase s3-smoke`'s scratch-bucket cleanup, so grant `s3:DeleteObject` only on a throwaway smoke
bucket, never on the content bucket.

## Migrating a local tree into a bucket

1. Copy the existing tree into the bucket with any S3 tool:
   `rclone copy ./content <remote>:<bucket>/<prefix>` or
   `aws s3 sync ./content s3://<bucket>/<prefix>/ --endpoint-url <endpoint>`.
   A tree that spells one path two ways for different files (Unicode NFC and NFD, such as a
   composed `é` and `e` plus a combining accent, possible on filesystems that keep NFC and NFD names
   apart) makes every object-mode start
   refuse until one spelling is renamed in the bucket. See
   [the spelling refusals](../operating-plainbase.md#unicode-spelling-refusals).
2. To **carry Git history**, set `PLAINBASE_GIT_ENABLED=true` and seed `DATA_DIR/mirror/.git`
   from the old repo before the first object-mode boot. A complete pre-seeded repo without a
   `restore-pending` file takes the warm startup path and skips bundle restore. To begin fresh
   history, enable Git and start with an empty mirror and a bucket prefix without a history bundle.

**Efficiency caveat:** seeding `.git` gets you the warm git path, but a fresh/empty `mirror-state` means
the first boot's `hydrate()` still re-fetches EVERY bucket key once (correctness is fine - the bucket is
authoritative and the overwrite is byte-identical). A large corpus therefore sees a full first-boot
re-download; every subsequent boot is etag-diff cheap.

<a id="native-binary-base-image-requirements"></a>

## Container trust and memory

The Docker server runs as a non-root user and keeps its object mirror in `/data`. Ensure the
selected UID and GID can write that volume. If you set Compose `user:` or Docker `--user`, prepare
the volume ownership first. See [Docker run identity](../operating-plainbase.md#docker-run-identity)
for the default IDs, environment overrides, and migration of a 0.7 volume.

Plainbase uses the OS certificate store to validate the bucket endpoint. The shipped Debian
trixie-slim image includes `ca-certificates`. For a private CA, mount a complete trusted PEM bundle
into the container and set `SSL_CERT_FILE` to its path, or extend the image's system store by adding
the CA under `/usr/local/share/ca-certificates/` and running `update-ca-certificates`. Include the
public roots required by your deployment. An untrusted certificate makes the startup LIST fail
and prevents the service from starting. Repair the CA chain or trust store before retrying.

Measure memory with a representative bucket and deployment limit. Cold hydration holds multiple
response bodies in memory, so size for startup as well as serving. The fetch loop uses a 64 MiB
chunk budget, and large or concurrently fetched objects can exceed that budget. Measure the startup
peak with the largest objects you expect to serve.

<a id="platform-support-honestly"></a>

## Platform support

The release executables include object mode. On each platform the first startup checks the bucket
using the OS trust store. The table records credentialed smoke results separately.

| Platform | 0.8 release artifact | Recorded credentialed 0.8 `s3-smoke` |
|---|---|---|
| Linux x86-64 | `plainbase-linux-x64`, amd64 image | Pending |
| Linux arm64 | `plainbase-linux-arm64`, arm64 image | Pending |
| macOS arm64 | `plainbase-macos-arm64` | Pending |

The previous recorded R2 smoke ran on macOS arm64 with Plainbase 0.3.0 on 2026-09-19.

The first LIST checks network access, TLS and signed list permission. See
[Least-privilege IAM](#least-privilege-iam-stated-honestly) for the object-read check and write grant.

A WSL2 deployment uses the Linux executable and keeps `DATA_DIR` inside the distribution's Linux
filesystem. See the [operating guidance](../operating-plainbase.md#platform-note---the-5-second-promise-binds-linux).

## TLS posture

This page is about **outbound** bucket TLS (Plainbase to the S3 endpoint). **Inbound** serving TLS is
unchanged: Plainbase serves plain HTTP behind a reverse proxy that terminates TLS, per
[ADR-0008](../decisions/0008-tls-terminates-at-an-external-reverse-proxy.md).

## See also

- [Configuration](../configuration.md#reference-table) - the `PLAINBASE_S3_*` keys and defaults.
- [Operating Plainbase: backups](../operating-plainbase.md#backups) - per-backend backups and DR drills.
- [ADR-0010](../decisions/0010-object-storage-backend.md) - the design decision and frozen contract.
- [Development: pre-release checklist](../DEVELOPMENT.md#pre-release-checklist) - the credentialed
  smoke, budget drill, and DR-drill obligations before a release.
