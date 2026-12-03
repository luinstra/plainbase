use std::any::Any;
use std::fmt::Display;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) fn panic_text<'a>(payload: &'a (dyn Any + Send), fallback: &'a str) -> &'a str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or(fallback)
}

pub(crate) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[track_caller]
pub(crate) fn missing_key(key: impl Display) -> ! {
    // The absence and folder passes look up keys from the same lists used to build their maps.
    // The reparse executor checks the task or recovery slot before running it and never removes it.
    panic!("no entry for {key} in a map built from the same keys")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_key_panics_naming_the_key() {
        let payload = std::panic::catch_unwind(|| missing_key("gone")).unwrap_err();
        assert_eq!(
            panic_text(&*payload, "non-text payload"),
            "no entry for gone in a map built from the same keys"
        );
    }
}
