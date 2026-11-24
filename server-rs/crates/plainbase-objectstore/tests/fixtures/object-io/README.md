`redirects.tsv` is the Ktor 3.5.2 URLBuilder oracle output for the 16 references in
`redirect-input.tsv`. `RedirectOracle.java` documents regeneration without running Gradle.
Literal dot segments, query-only references, and empty references have distinct outcomes.
`redirect-wire.tsv` pins the method/status policy separately from URL resolution.

`authority.tsv` records 22 per-hop Ktor 3.5.2 authorization and downgrade decisions from
`AuthorityOracle.java`. Columns are the current URL,
Location, resolved next URL, current authority, next authority, remove-Authorization flag,
and downgrade-refused flag. Authority tests compare the built URLs, including inherited
userinfo, directly; this corpus does not claim broader Location-resolution coverage.

`userinfo.tsv` records eight LocationOracle.java results for absolute and scheme-relative references onto URLs
with userinfo. Both omitted fields inherit; supplying only a username preserves the current password.
Tests resolve each Location before comparing the resulting URI and authority decision. Regenerate from the
worktree root with the matching Ktor runtime jars in ORACLE_CP:

```sh
java -cp "$ORACLE_CP" server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/LocationOracle.java server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/userinfo-input.tsv > server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/userinfo.tsv
```

Regenerate from the worktree root with the cached Ktor jars:

```sh
oracle_classpath=$(find "$HOME/.gradle/caches/modules-2/files-2.1" -name '*.jar' -print | paste -sd: -)
java -cp "$oracle_classpath" server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/AuthorityOracle.java > server-rs/crates/plainbase-objectstore/tests/fixtures/object-io/authority.tsv
```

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
