# Stable Debian; Linux executables are built against bookworm's older glibc, so they run here and on older hosts.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

LABEL org.opencontainers.image.source="https://github.com/luinstra/plainbase" \
      org.opencontainers.image.description="Plainbase is a filesystem-native, agent-native docs server. This image packages the Rust server and embedded SPA in one executable. The default is plaintext with authentication off. Use an authenticating TLS reverse proxy for multi-user deployments. For anonymous publishing, see public read-only mode in docs/configuration.md." \
      org.opencontainers.image.licenses="Apache-2.0"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git tini \
    && rm -rf /var/lib/apt/lists/* \
    && command -v setpriv \
    && groupadd --gid 10001 plainbase \
    && useradd --uid 10001 --gid plainbase --home-dir /data --no-create-home \
        --shell /usr/sbin/nologin plainbase

COPY --chmod=0755 dist/docker/plainbase /opt/plainbase/bin/plainbase
COPY --chmod=0755 docker/entrypoint.sh /usr/local/bin/plainbase-entrypoint

# The entrypoint repairs state volume ownership before dropping privileges.
USER 0:0
ENV CONTENT_DIR=/content \
    DATA_DIR=/data \
    PLAINBASE_PORT=8080 \
    PLAINBASE_LOG_FORMAT=json \
    PLAINBASE_COMMAND_EVENTS=json \
    PLAINBASE_LOG_LEVEL=INFO
VOLUME ["/content", "/data"]
EXPOSE 8080

HEALTHCHECK --interval=10s --timeout=3s --start-period=15s --retries=5 \
    CMD curl --noproxy '*' -fsS "http://127.0.0.1:${PLAINBASE_PORT:-8080}/healthz" || exit 1

# Tini forwards signals and reaps orphaned Git children.
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/plainbase-entrypoint"]
CMD ["serve"]
