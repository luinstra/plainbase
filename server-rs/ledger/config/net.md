# Ledger: config/net

Table rows retain the exact Kotlin input and expected value. Rust test identifiers keep every word of the Kotlin name, Arabic-Indic digit words included, with a `case_` prefix when a name starts with a digit and a numeric suffix to distinguish punctuation-only differences.

Rust-only tests pin mapped-family prefix bounds, zero-extended IPv6 words, scope stripping, Kotlin whitespace and case folding, signed/Unicode/overflowing prefixes, partial-byte containment, the no-resolver source boundary, and 924 JVM-oracle classifications.

The corpus and Rust include_str loader already use `crates/plainbase-config/tests/fixtures/net/remote_address_oracle.tsv`.
No production-directory corpus remains. The adjacent README and RemoteAddressOracle.java describe regeneration at
this location; executing that oracle against the compiled Kotlin helper reproduced all 924 rows byte for byte.
`classifications_match_jvm_oracle` asserts the corpus count explicitly.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| AddressParsingTest.kt | '127.0.0.1' loopback == true | `net::remote_address::tests::case_127_0_0_1_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.2' loopback == true | `net::remote_address::tests::case_127_0_0_2_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.255.255.255' loopback == true | `net::remote_address::tests::case_127_255_255_255_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '::1' loopback == true | `net::remote_address::tests::case_1_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:127.0.0.1' loopback == true | `net::remote_address::tests::ffff_127_0_0_1_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | 'localhost' loopback == true | `net::remote_address::tests::localhost_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | 'ip6-localhost' loopback == true | `net::remote_address::tests::ip6_localhost_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:8080' loopback == true | `net::remote_address::tests::case_127_0_0_1_8080_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:8080' loopback == true | `net::remote_address::tests::case_1_8080_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:0' loopback == true | `net::remote_address::tests::case_127_0_0_1_0_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:65535' loopback == true | `net::remote_address::tests::case_127_0_0_1_65535_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | ' [::1]:8080 ' loopback == true | `net::remote_address::tests::case_1_8080_loopback_true_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:65535' loopback == true | `net::remote_address::tests::case_1_65535_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::ffff:127.0.0.1]:8080' loopback == true | `net::remote_address::tests::ffff_127_0_0_1_8080_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.5' loopback == false | `net::remote_address::tests::case_10_0_0_5_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '203.0.113.7' loopback == false | `net::remote_address::tests::case_203_0_113_7_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '2001:db8::1' loopback == false | `net::remote_address::tests::case_2001_db8_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '0.0.0.0' loopback == false | `net::remote_address::tests::case_0_0_0_0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '::' loopback == false | `net::remote_address::tests::loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'example.com' loopback == false | `net::remote_address::tests::example_com_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'localhost.example.com' loopback == false | `net::remote_address::tests::localhost_example_com_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'localhost.localdomain' loopback == false | `net::remote_address::tests::localhost_localdomain_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1' loopback == false | `net::remote_address::tests::case_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]junk' loopback == false | `net::remote_address::tests::case_1_junk_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '::1%lo0' loopback == true | `net::remote_address::tests::case_1_lo0_loopback_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1%lo0' loopback == false | `net::remote_address::tests::case_127_0_0_1_lo0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'fe80::1%eth0' loopback == false | `net::remote_address::tests::fe80_1_eth0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '%eth0' loopback == false | `net::remote_address::tests::eth0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'garbage%eth0' loopback == false | `net::remote_address::tests::garbage_eth0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'dead.beef' loopback == false | `net::remote_address::tests::dead_beef_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.1' loopback == false | `net::remote_address::tests::case_127_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '010.0.0.1' loopback == false | `net::remote_address::tests::case_010_0_0_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.000.0.1' loopback == false | `net::remote_address::tests::case_127_000_0_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.+0.0.1' loopback == false | `net::remote_address::tests::case_127_0_0_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.-0.0.1' loopback == false | `net::remote_address::tests::case_127_0_0_1_loopback_false_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '١٢٧.0.0.1' loopback == false | `net::remote_address::tests::case_١٢٧_0_0_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:abc' loopback == false | `net::remote_address::tests::case_127_0_0_1_abc_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:٨٠' loopback == false | `net::remote_address::tests::case_1_٨٠_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:' loopback == false | `net::remote_address::tests::case_127_0_0_1_loopback_false_3` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:٨٠' loopback == false | `net::remote_address::tests::case_127_0_0_1_٨٠_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:+80' loopback == false | `net::remote_address::tests::case_127_0_0_1_80_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:-1' loopback == false | `net::remote_address::tests::case_127_0_0_1_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:8 0' loopback == false | `net::remote_address::tests::case_127_0_0_1_8_0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:65536' loopback == false | `net::remote_address::tests::case_127_0_0_1_65536_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:999999999999999999999999' loopback == false | `net::remote_address::tests::case_127_0_0_1_999999999999999999999999_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:' loopback == false | `net::remote_address::tests::case_1_loopback_false_3` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:abc' loopback == false | `net::remote_address::tests::case_1_abc_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:+80' loopback == false | `net::remote_address::tests::case_1_80_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:-1' loopback == false | `net::remote_address::tests::case_1_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:8 0' loopback == false | `net::remote_address::tests::case_1_8_0_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:65536' loopback == false | `net::remote_address::tests::case_1_65536_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]:999999999999999999999999' loopback == false | `net::remote_address::tests::case_1_999999999999999999999999_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[localhost]' loopback == false | `net::remote_address::tests::localhost_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[127.0.0.1%:zone]' loopback == false | `net::remote_address::tests::case_127_0_0_1_zone_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '.::1' loopback == false | `net::remote_address::tests::case_1_loopback_false_4` | ported, same table input and expected value |
| AddressParsingTest.kt | ':::1' loopback == false | `net::remote_address::tests::case_1_loopback_false_5` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:127.1' loopback == false | `net::remote_address::tests::ffff_127_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::ffff:١٢٧.0.0.1]' loopback == false | `net::remote_address::tests::ffff_١٢٧_0_0_1_loopback_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '' loopback == false | `net::remote_address::tests::loopback_false_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '0.0.0.0' nonLoopbackBind == true | `net::remote_address::tests::case_0_0_0_0_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '::' nonLoopbackBind == true | `net::remote_address::tests::non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::]' nonLoopbackBind == true | `net::remote_address::tests::non_loopback_bind_true_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.5' nonLoopbackBind == true | `net::remote_address::tests::case_10_0_0_5_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '203.0.113.7' nonLoopbackBind == true | `net::remote_address::tests::case_203_0_113_7_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '2001:db8::1' nonLoopbackBind == true | `net::remote_address::tests::case_2001_db8_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1' nonLoopbackBind == false | `net::remote_address::tests::case_127_0_0_1_non_loopback_bind_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '::1' nonLoopbackBind == false | `net::remote_address::tests::case_1_non_loopback_bind_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]' nonLoopbackBind == false | `net::remote_address::tests::case_1_non_loopback_bind_false_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:127.0.0.1' nonLoopbackBind == false | `net::remote_address::tests::ffff_127_0_0_1_non_loopback_bind_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'localhost' nonLoopbackBind == false | `net::remote_address::tests::localhost_non_loopback_bind_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'ip6-localhost' nonLoopbackBind == false | `net::remote_address::tests::ip6_localhost_non_loopback_bind_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'example.com' nonLoopbackBind == true | `net::remote_address::tests::example_com_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | 'localhost.localdomain' nonLoopbackBind == true | `net::remote_address::tests::localhost_localdomain_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | 'dead.beef' nonLoopbackBind == true | `net::remote_address::tests::dead_beef_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '١٢٧.0.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_١٢٧_0_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[localhost]' nonLoopbackBind == true | `net::remote_address::tests::localhost_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[127.0.0.1]' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[127.0.0.1%:zone]' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_zone_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '.::1' nonLoopbackBind == true | `net::remote_address::tests::case_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | ':::1' nonLoopbackBind == true | `net::remote_address::tests::case_1_non_loopback_bind_true_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:127.1' nonLoopbackBind == true | `net::remote_address::tests::ffff_127_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::ffff:١٢٧.0.0.1]' nonLoopbackBind == true | `net::remote_address::tests::ffff_١٢٧_0_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1%lo0' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_lo0_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127..0.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_1_non_loopback_bind_true_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '2130706433' nonLoopbackBind == true | `net::remote_address::tests::case_2130706433_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '010.0.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_010_0_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.000.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_000_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '256.0.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_256_0_0_1_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.+0.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_non_loopback_bind_true_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.-0.0.1' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_non_loopback_bind_true_3` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.1:abc' nonLoopbackBind == true | `net::remote_address::tests::case_127_0_0_1_abc_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1' nonLoopbackBind == true | `net::remote_address::tests::case_1_non_loopback_bind_true_3` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::1]junk' nonLoopbackBind == true | `net::remote_address::tests::case_1_junk_non_loopback_bind_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '' nonLoopbackBind == true | `net::remote_address::tests::non_loopback_bind_true_3` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.0/8' parseableCidr == true | `net::remote_address::tests::case_10_0_0_0_8_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '192.168.0.0/16' parseableCidr == true | `net::remote_address::tests::case_192_168_0_0_16_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.1.2.3/32' parseableCidr == true | `net::remote_address::tests::case_10_1_2_3_32_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '2001:db8::/32' parseableCidr == true | `net::remote_address::tests::case_2001_db8_32_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '::/0' parseableCidr == true | `net::remote_address::tests::case_0_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '2001:db8::/128' parseableCidr == true | `net::remote_address::tests::case_2001_db8_128_parseable_cidr_true` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.0' parseableCidr == false | `net::remote_address::tests::case_10_0_0_0_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'not-a-cidr' parseableCidr == false | `net::remote_address::tests::not_a_cidr_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.0/33' parseableCidr == false | `net::remote_address::tests::case_10_0_0_0_33_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0/8' parseableCidr == false | `net::remote_address::tests::case_10_0_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '192.168.1/24' parseableCidr == false | `net::remote_address::tests::case_192_168_1_24_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10/8' parseableCidr == false | `net::remote_address::tests::case_10_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '010.0.0.0/8' parseableCidr == false | `net::remote_address::tests::case_010_0_0_0_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.256/8' parseableCidr == false | `net::remote_address::tests::case_10_0_0_256_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '2001:db8::/129' parseableCidr == false | `net::remote_address::tests::case_2001_db8_129_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.0/-1' parseableCidr == false | `net::remote_address::tests::case_10_0_0_0_1_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '10.0.0.0/abc' parseableCidr == false | `net::remote_address::tests::case_10_0_0_0_abc_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | 'dead.beef/8' parseableCidr == false | `net::remote_address::tests::dead_beef_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '١٢٧.0.0.0/8' parseableCidr == false | `net::remote_address::tests::case_١٢٧_0_0_0_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:010.0.0.0/8' parseableCidr == false | `net::remote_address::tests::ffff_010_0_0_0_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '::ffff:127.1/8' parseableCidr == false | `net::remote_address::tests::ffff_127_1_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '.::1/128' parseableCidr == false | `net::remote_address::tests::case_1_128_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | ':::1/128' parseableCidr == false | `net::remote_address::tests::case_1_128_parseable_cidr_false_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '[::ffff:١٢٧.0.0.1]/128' parseableCidr == false | `net::remote_address::tests::ffff_١٢٧_0_0_1_128_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '[127.0.0.1%:zone]/8' parseableCidr == false | `net::remote_address::tests::case_127_0_0_1_zone_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.0.0%lo0/8' parseableCidr == false | `net::remote_address::tests::case_127_0_0_0_lo0_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.0.1/8' parseableCidr == false | `net::remote_address::tests::case_127_0_1_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127..0.1/8' parseableCidr == false | `net::remote_address::tests::case_127_0_1_8_parseable_cidr_false_2` | ported, same table input and expected value |
| AddressParsingTest.kt | '2130706433/8' parseableCidr == false | `net::remote_address::tests::case_2130706433_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '256.0.0.1/8' parseableCidr == false | `net::remote_address::tests::case_256_0_0_1_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '127.000.0.1/8' parseableCidr == false | `net::remote_address::tests::case_127_000_0_1_8_parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | '' parseableCidr == false | `net::remote_address::tests::parseable_cidr_false` | ported, same table input and expected value |
| AddressParsingTest.kt | [https] → https == true | `net::remote_address::tests::https_https_true` | ported, same header list and expected value |
| AddressParsingTest.kt | [https, https] → https == true | `net::remote_address::tests::https_https_https_true` | ported, same header list and expected value |
| AddressParsingTest.kt | [HTTPS] → https == true | `net::remote_address::tests::https_https_true_2` | ported, same header list and expected value |
| AddressParsingTest.kt | [https,https] → https == true | `net::remote_address::tests::https_https_https_true_2` | ported, same header list and expected value |
| AddressParsingTest.kt | [] → https == false | `net::remote_address::tests::https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | [http] → https == false | `net::remote_address::tests::http_https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | [https, http] → https == false | `net::remote_address::tests::https_http_https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | [https,http] → https == false | `net::remote_address::tests::https_http_https_false_2` | ported, same header list and expected value |
| AddressParsingTest.kt | [http,https] → https == false | `net::remote_address::tests::http_https_https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | [] → https == false | `net::remote_address::tests::https_false_2` | ported, same header list and expected value |
| AddressParsingTest.kt | [https,] → https == false | `net::remote_address::tests::https_https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | [https, ] → https == false | `net::remote_address::tests::https_https_false_2` | ported, same header list and expected value |
| AddressParsingTest.kt | [,https] → https == false | `net::remote_address::tests::https_https_false_3` | ported, same header list and expected value |
| AddressParsingTest.kt | [https,,https] → https == false | `net::remote_address::tests::https_https_https_false` | ported, same header list and expected value |
| AddressParsingTest.kt | an IPv4 remote inside a /24 matches; outside does not | `net::remote_address::tests::an_ipv4_remote_inside_a_24_matches_outside_does_not` | ported, same inputs and expected values |
| AddressParsingTest.kt | an IPv6 remote inside a /64 matches; outside does not | `net::remote_address::tests::an_ipv6_remote_inside_a_64_matches_outside_does_not` | ported, same inputs and expected values |
| AddressParsingTest.kt | families never cross: an IPv4 remote is never inside an IPv6 CIDR | `net::remote_address::tests::families_never_cross_an_ipv4_remote_is_never_inside_an_ipv6_cidr` | ported, same inputs and expected values |
| AddressParsingTest.kt | any-of: a remote inside one of several CIDRs matches | `net::remote_address::tests::any_of_a_remote_inside_one_of_several_cidrs_matches` | ported, same inputs and expected values |
| AddressParsingTest.kt | a malformed CIDR contributes no match (fail-closed) | `net::remote_address::tests::a_malformed_cidr_contributes_no_match_fail_closed` | ported, same inputs and expected values |
| AddressParsingTest.kt | an empty allowlist never matches | `net::remote_address::tests::an_empty_allowlist_never_matches` | ported, same inputs and expected values |
| AddressParsingTest.kt | a /32 host match is exact | `net::remote_address::tests::a_32_host_match_is_exact` | ported, same inputs and expected values |
| AddressParsingTest.kt | a remote bearing a %zone classifies the same as its zoneless form (the zone is stripped) | `net::remote_address::tests::a_remote_bearing_a_zone_classifies_the_same_as_its_zoneless_form_the_zone_is_stripped` | ported, same inputs and expected values |
| AddressParsingTest.kt | strict IPv4 parsing applies to runtime CIDR matching, including embedded IPv4 | `net::remote_address::tests::strict_ipv4_parsing_applies_to_runtime_cidr_matching_including_embedded_ipv4` | ported, same inputs and expected values |
| AddressParsingTest.kt | a mapped IPv4 literal still matches an IPv4 CIDR | `net::remote_address::tests::a_mapped_ipv4_literal_still_matches_an_ipv4_cidr` | ported, same inputs and expected values |
| AddressParsingTest.kt | a spoofed X-Forwarded-For is never consulted: there is no XFF input to flip a verdict | `net::remote_address::tests::a_spoofed_x_forwarded_for_is_never_consulted_there_is_no_xff_input_to_flip_a_verdict` | ported, same inputs and expected values |
| RemoteAddressNativeTest.kt | literal parsing preserves canonical mapped and zoned addresses | `net::remote_address::tests::literal_parsing_preserves_canonical_mapped_and_zoned_addresses` | ported, same inputs and expected values |
| RemoteAddressNativeTest.kt | literal parsing rejects abbreviated unicode and mapped malformed IPv4 | `net::remote_address::tests::literal_parsing_rejects_abbreviated_unicode_and_mapped_malformed_ipv4` | ported, same inputs and expected values |
| RemoteAddressNativeTest.kt | literal parsing validates ports and preserves aliases | `net::remote_address::tests::literal_parsing_validates_ports_and_preserves_aliases` | ported, same inputs and expected values |
| RemoteAddressNativeTest.kt | config CIDR validation uses explicit data and content directories | plainbase-testkit `config_boot::config_cidr_validation_uses_explicit_data_and_content_directories` | Same explicit DATA_DIR and CONTENT_DIR through `ConfigLoader::from_env`. `10.0.0.0/8` loads, and the Arabic-Indic and zoned networks refuse as `DecoderInputError::InvalidTrustedProxyCidr` (Kotlin's `IllegalArgumentException`) naming PLAINBASE_TRUSTED_PROXY. Accepting every trusted-proxy value turned it red (`evidence-ci-boot/red-accept-unparseable-trusted-proxy.log`) |
| RemoteAddressNoDnsTest.kt | the production helper has one literal parser and no resolver operations | not applicable | scans the Kotlin source for `InetAddress.ofLiteral` and resolver tokens; the Rust-only `numeric_parsing_has_no_dns_or_async_operations` guards the Rust source instead |
| RemoteAddressNoDnsTest.kt | six isolated JVM lanes reject hostname resolution and preserve address policy | plainbase-testkit `config_boot::six_isolated_jvm_lanes_reject_hostname_resolution_and_preserve_address_policy` | All 242 lane cases, copied in order to `tests/fixtures/config_boot/no-dns-lanes.tsv`, with the same lane counts and verdicts: the 220 bind, remote, remote-CIDR, network-CIDR and parse-CIDR cases over `RemoteAddress`, and the 22 config cases through `ConfigLoader::from_env` with explicit DATA_DIR and CONTENT_DIR. The lanes run in process. The resolver-attempt counter, its positive control and the per-lane child JVM have no Rust counterpart, because Rust has no process-wide resolver hook. The no-lookup property rests on structure instead: `config_decoder.rs` checks trusted-proxy values only through `RemoteAddress::is_parseable_cidr`, and `net::remote_address::tests::numeric_parsing_has_no_dns_or_async_operations` scans `remote_address.rs` for resolver and socket operations, so the address handling behind both the 220 address cases and the 22 config cases is that scanned code. Accepting every trusted-proxy value turned the config lane red (`evidence-ci-boot/red-accept-unparseable-trusted-proxy.log`) |
| RemoteAddressNoDnsTest.kt | the bounded runner reaps an intentional stall | not applicable | Tests the deadline, forced cleanup and stream-drain threads of the child-JVM runner, which exists only to give each lane a fresh JVM with an installed resolver provider. The Rust lanes run in process, so there is no runner to reap |
| RemoteAddressNoDnsTest.kt | retains output overflow when timeout is the primary failure | not applicable | Tests the bounded output capture of the child-JVM runner, which exists only to give each lane a fresh JVM with an installed resolver provider. The Rust lanes run in process, so there is no child output to capture |
| RemoteAddressNoDnsTest.kt | interrupting an owned wait completes cleanup and restores interruption | not applicable | Its only input is a JVM thread interrupt of the child-JVM runner. Nothing in the Rust server interrupts threads, and the Rust lanes run in process without a runner |
| SecureContextTest.kt | loopback is secure regardless of proto headers | `plainbase-http::secure_context::tests::loopback_is_secure_regardless_of_proto_headers` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | non-loopback https from an allowlisted source is secure | `plainbase-http::secure_context::tests::non_loopback_https_from_an_allowlisted_source_is_secure` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | non-loopback https from a NON-allowlisted source is not secure (the spoof case) | `plainbase-http::secure_context::tests::non_loopback_https_from_a_non_allowlisted_source_is_not_secure_the_spoof_case` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | allowlisted source presenting http is not secure | `plainbase-http::secure_context::tests::allowlisted_source_presenting_http_is_not_secure` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | allowlisted source with a duplicate proto containing http is not secure | `plainbase-http::secure_context::tests::allowlisted_source_with_a_duplicate_proto_containing_http_is_not_secure` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | allowlisted source with a trailing/blank empty proto token is not secure (spoofer-appended blank) | `plainbase-http::secure_context::tests::allowlisted_source_with_a_trailing_blank_empty_proto_token_is_not_secure_spoofer_appended_blank` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | plain HTTP with no proxy config is not secure | `plainbase-http::secure_context::tests::plain_http_with_no_proxy_config_is_not_secure` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | WI-9 body-credential gate verdicts: a routable plaintext peer refuses; loopback + allowlisted-https admit | `plainbase-http::secure_context::tests::wi_9_body_credential_gate_verdicts_a_routable_plaintext_peer_refuses_loopback_allowlisted_https_admit` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| SecureContextTest.kt | insecureHttp permits bind only; it does not enter or relax the secure-context predicate | `plainbase-http::secure_context::tests::insecure_http_permits_bind_only_it_does_not_enter_or_relax_the_secure_context_predicate` | implemented in the HTTP crate; its ledger owns the execution evidence. Source traces the address, CIDR and forwarded-proto predicates; this task's gates do not execute HTTP tests |
| ConfigSeparationArchitectureTest.kt | config and net scans are nonempty and the address/policy homes are unique | `config_separation_architecture::config_and_net_scans_are_nonempty_and_the_address_policy_homes_are_unique` | Both production areas are present. The scan counts one declaration of RemoteAddress, TransportSecurityPolicy and TransportSecurityValues in each designated file. |
| ConfigSeparationArchitectureTest.kt | config and net production code do not depend on Ktor or HTTP | `config_separation_architecture::config_and_net_production_code_do_not_depend_on_ktor_or_http` | The shared scan checks both production areas for Rust transport dependencies, including plainbase-http, axum and hyper. |
| ConfigSeparationArchitectureTest.kt | net production code does not depend on config | `config_separation_architecture::net_production_code_does_not_depend_on_config` | Scans the net module for paths crossing into the rest of the shared config crate, including sibling imports, grouped imports and globs. |
| ConfigSeparationArchitectureTest.kt | the landed policy and address files stay free of effectful operations | `config_separation_architecture::the_landed_policy_and_address_files_stay_free_of_effectful_operations` | Applies the common effect guard to both production owners, including filesystem, network and DNS, database, logging and environment access. |
