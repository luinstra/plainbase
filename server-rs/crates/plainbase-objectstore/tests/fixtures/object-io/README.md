The `redirects.tsv`, `authority.tsv`, `userinfo.tsv` and `malformed-locations.tsv` values were recorded by
standalone probes of the HTTP client library the pre-0.8 server used: its URL builder, and its per-hop redirect
rules (authority comparison, HTTPS downgrade check, Host header and connect port). The probes were removed after
commit 4e295244.

`redirects.tsv` holds 16 references, each with the URL it resolves to. Literal dot segments, query-only
references, and empty references have distinct outcomes. `redirect-wire.tsv` pins the method/status policy
separately from URL resolution.

`authority.tsv` holds the 22 per-hop authorization and downgrade decisions. Its columns are the current URL,
Location, resolved next URL, current authority, next authority, remove-Authorization flag, and downgrade-refused
flag. The tests use the fixture's resolved URLs directly when comparing authorities.

`userinfo.tsv` records eight absolute and scheme-relative references onto URLs with userinfo. Omitted fields
inherit, so an explicit username alone preserves the current password. `malformed-locations.tsv` records 19
redirects with invalid ports. The probe chose the inputs and which port failures are not numbers and which
are out of range. The diagnostic column holds this server's own messages.

The localhost certificate and key are public test-only material. Regenerate both from the
worktree root with OpenSSL:

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/localhost-key.pem -out server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/localhost-cert.pem -days 36500 -subj /CN=localhost -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE
```

The valid HTTPS redirect tests explicitly trust this certificate. The untrusted-TLS tests
`cache_hit_cas_attempts_readback_after_an_untrusted_tls_handshake` and
`hydrate_reports_the_tls_refusal_for_an_untrusted_certificate` serve it through the Tokio
TLS acceptor and configure empty client trust roots so the rejection is independent of the
host. The production constructor always uses platform roots and normal certificate validation.

`empty-trust-store.pem` holds no certificate. The empty-trust-store tests rerun themselves in a
child process with `SSL_CERT_FILE` pointing at it, so the production constructor loads an empty
platform store without affecting any other test.
