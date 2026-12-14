`remote_address_oracle.tsv` holds 924 hex-encoded input rows and the boolean classifications Plainbase 0.7 gave
them. The classifications were recorded from the pre-0.8 server; the generating program was removed after commit
4e295244.
The Rust loader is `net::remote_address::tests::classifications_match_recorded_oracle`.

The corpus belongs here with the test fixtures. Production parsing performs no fixture I/O.
