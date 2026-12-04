`remote_address_oracle.tsv` holds 924 hex-encoded input rows and the boolean classifications Plainbase 0.7 gave
them. `RemoteAddressOracle.java` is the historical source of those values.
The Rust loader is `net::remote_address::tests::classifications_match_recorded_oracle`.

To regenerate the final column without changing the inputs, run from the worktree root with JDK 25
and the compiled matching Kotlin server and runtime jars in `ORACLE_CP`:

```sh
java -cp "$ORACLE_CP" server-rs/crates/plainbase-config/tests/fixtures/net/RemoteAddressOracle.java server-rs/crates/plainbase-config/tests/fixtures/net/remote_address_oracle.tsv > server-rs/target/remote-address-regenerated.tsv
cp server-rs/target/remote-address-regenerated.tsv server-rs/crates/plainbase-config/tests/fixtures/net/remote_address_oracle.tsv
```

The corpus belongs here with the test fixtures. Production parsing performs no fixture I/O.
