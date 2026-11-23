# Ledger for testkit/object

The census assigns no Kotlin test declaration or assertion gap to the object absence fixture. The Kotlin consumer tests keep their existing ledger rows.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | durable LIST boundary | `object_world::trusted_list_retires_a_binding_present_when_the_list_began` | A real rebuild binds and checkpoints the page. A complete LIST of the trusted bucket after deletion removes the binding and checkpoint and leaves a tombstone. Omitting the rows-at-start provider left the live binding in the real repository and failed the membership assertion. |
| none (Rust-only) | boot lifetime and mirror refetch | `object_world::boot_recreates_the_generation_and_refetches_equal_etags_after_a_rebind` | After the mirror is restored, reindex observes the previous builder's unavailable mark and a fresh builder sees the page. A boot without hydration keeps the rows, checkpoint and mirror bytes and starts with no manifest. A trusted reboot with hydration issues no GETs. A changed binding refetches from an independent bucket with the same ETag and stamps the generation with the retained rows and epoch. Close removes the mirror. |
| none (Rust-only) | absence builder default topology | `object_world::absence_builder_defaults_to_no_object_absence_authority` | A trusted topology row and a complete manifest cannot remove a live binding under the default builder. The opt-in builder can apply the same evidence against the same app database. |
