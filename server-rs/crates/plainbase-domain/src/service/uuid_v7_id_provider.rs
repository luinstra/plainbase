//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UuidV7IdProvider.kt`.

use std::sync::Mutex;

use time::OffsetDateTime;
use uuid::{Timestamp, Uuid, timestamp::context::ContextV7};

use crate::page::PageId;
use crate::service::IdProvider;

/// The production [`IdProvider`]: monotonic, time-ordered UUIDv7 ids (RFC 9562) from the uuid crate.
/// Time-ordered ids sort by creation instant (the right-edge-insert property the BLOB primary key wants),
/// and the generator is monotonic within a millisecond, keeping bulk `adopt` mints locally ordered.
/// The owner ratified UUIDv7 over ULID before the id contracts froze.
///
/// A recorded deviation from Kotlin: the crate's 42-bit counter spans rand_a and part of rand_b where Kotlin's
/// 12-bit counter is rand_a alone, so the within-millisecond bit layout differs and the timestamp advances on
/// 42-bit rather than 12-bit counter overflow. Pre-epoch clocks are clamped to zero for the crate's unsigned Unix
/// timestamp; unlike Kotlin's fresh pre-epoch state, every generated id still has version 7 and the RFC variant.
///
/// Test determinism comes from injecting a fake [`IdProvider`]; the shared generator also accepts a
/// clock for its invariant tests without changing the production provider's interface.
// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart; `uuid::Uuid` is stable API.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidV7IdProvider;

impl IdProvider for UuidV7IdProvider {
    // hazard 9: Kotlin calls the `PageId.of(uuid: Uuid)` overload, which wraps the value and parses no text, as
    // `of_uuid` does.
    fn next(&self) -> PageId {
        PageId::of_uuid(uuid_generate_v7())
    }
}

// All id kinds share one context, preserving process-wide ordering as Kotlin's stdlib generator does.
static CONTEXT: Mutex<(ContextV7, u64)> = Mutex::new((ContextV7::new(), 0));

pub(crate) fn uuid_generate_v7() -> Uuid {
    generate_v7(&CONTEXT, unix_millis_now)
}

fn generate_v7(context: &Mutex<(ContextV7, u64)>, mut now_millis: impl FnMut() -> i64) -> Uuid {
    let mut state = context
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (context, last_millis) = &mut *state;
    // The crate's step-back handling can stamp ahead across a second boundary.
    let millis = (now_millis().max(0) as u64).max(*last_millis);
    *last_millis = millis;
    Uuid::new_v7(Timestamp::from_unix(
        &*context,
        millis / 1000,
        (millis % 1000) as u32 * 1_000_000,
    ))
}

/// Kotlin `Clock.System.now().toEpochMilliseconds()`: the wall clock in Unix milliseconds, floored, so an
/// instant before 1970 is negative.
fn unix_millis_now() -> i64 {
    // The time crate's range (years -9999 to 9999) fits in i64 milliseconds.
    OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kt;
    use std::cmp::Ordering as TextOrdering;
    use std::collections::HashSet;
    use std::sync::Arc;
    use uuid::Variant;

    #[test]
    fn mints_canonical_shape_version_7_ids_variant_10() {
        let value: Vec<char> = UuidV7IdProvider.next().value().chars().collect();
        assert_eq!(value[14], '7'); // version nibble: first hex digit of the third group
        assert!(['8', '9', 'a', 'b'].contains(&value[19])); // variant 10xx: first hex digit of the fourth group
    }

    #[test]
    fn successive_mints_are_distinct_and_time_ordered() {
        let first = UuidV7IdProvider.next();
        let second = UuidV7IdProvider.next();
        assert_ne!(first, second);
        // The 48-bit millisecond prefix is non-decreasing, so the canonical text sorts by time.
        assert_ne!(
            kt::cmp_utf16(&first.value(), &second.value()),
            TextOrdering::Greater
        );
    }

    const T0: i64 = 1_731_312_000_123;

    #[test]
    fn injected_clock_mints_ordered_v7_ids_with_matching_timestamp_prefix() {
        let context = Mutex::new((ContextV7::new(), 0));
        let mut previous = None;
        for millis in [0, T0, T0 + 1] {
            for _ in 0..10_000 {
                let id = generate_v7(&context, || millis);
                assert_eq!(id.get_version_num(), 7);
                assert_eq!(id.get_variant(), Variant::RFC4122);
                assert_eq!(id.as_u64_pair().0 >> 16, millis as u64);
                if let Some(previous) = previous {
                    assert!(previous < id);
                }
                previous = Some(id);
            }
        }
    }

    #[test]
    fn a_clock_step_back_keeps_ids_strictly_increasing() {
        let context = Mutex::new((ContextV7::new(), 0));
        let first = generate_v7(&context, || T0);
        let second = generate_v7(&context, || T0 - 5);
        assert!(first < second);
        assert_eq!(second.as_u64_pair().0 >> 16, T0 as u64);
    }

    #[test]
    fn a_clock_step_back_across_a_second_keeps_ids_strictly_increasing() {
        let context = Mutex::new((ContextV7::new(), 0));
        let ids = [10_005, 9_999, 10_006].map(|millis| generate_v7(&context, || millis));
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_clock_step_back_across_a_second_keeps_the_timestamp_prefix() {
        let context = Mutex::new((ContextV7::new(), 0));
        let ids = [10_005, 9_999, 10_006].map(|millis| generate_v7(&context, || millis));
        assert_eq!(ids[1].as_u64_pair().0 >> 16, ids[0].as_u64_pair().0 >> 16);
    }

    #[test]
    fn a_clock_before_1970_still_mints_valid_ordered_v7_ids() {
        let context = Mutex::new((ContextV7::new(), 0));
        let mut previous = None;
        for _ in 0..100 {
            let id = generate_v7(&context, || -1000);
            assert_eq!(id.get_version_num(), 7);
            assert_eq!(id.get_variant(), Variant::RFC4122);
            assert_eq!(id.as_u64_pair().0 >> 16, 0);
            if let Some(previous) = previous {
                assert!(previous < id);
            }
            previous = Some(id);
        }
    }

    #[test]
    fn concurrent_mints_from_one_state_never_repeat() {
        let context = Arc::new(Mutex::new((ContextV7::new(), 0)));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let context = Arc::clone(&context);
                std::thread::spawn(move || {
                    (0..1000)
                        .map(|_| generate_v7(&context, || T0))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut seen = HashSet::new();
        for worker in workers {
            let ids = worker.join().expect("worker finished");
            assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
            for id in ids {
                assert_eq!(id.get_version_num(), 7);
                assert_eq!(id.get_variant(), Variant::RFC4122);
                assert!(seen.insert(id), "repeated {id}");
            }
        }
        assert_eq!(seen.len(), 8000);
    }

    #[test]
    fn the_production_generator_stamps_the_wall_clock() {
        let before = unix_millis_now();
        let (most_significant, _) = uuid_generate_v7().as_u64_pair();
        let after = unix_millis_now();
        let stamped = (most_significant >> 16) as i64;
        assert!(
            (before..=after).contains(&stamped),
            "{before} <= {stamped} <= {after}"
        );
    }
}
