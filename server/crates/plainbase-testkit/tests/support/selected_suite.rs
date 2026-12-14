//! Named test cases and execution accounting for selected suites.

use std::collections::BTreeSet;
use std::panic;

use super::rest::BoxError;

/// Point at the same case functions used by standalone tests.
#[derive(Clone, Copy, Debug)]
pub struct SelectedTest {
    pub name: &'static str,
    pub run: fn() -> Result<(), BoxError>,
}

#[derive(Debug)]
pub struct SelectedSuite {
    succeeded: usize,
    failures: Vec<(&'static str, String)>,
}

impl SelectedSuite {
    pub fn run(cases: &[SelectedTest]) -> Self {
        let mut seen = BTreeSet::new();
        let mut summary = Self {
            succeeded: 0,
            failures: Vec::new(),
        };
        for case in cases {
            if !seen.insert(case.name) {
                summary
                    .failures
                    .push((case.name, "duplicate selected test name".to_owned()));
            }
            match panic::catch_unwind(case.run) {
                Ok(Ok(())) => summary.succeeded += 1,
                Ok(Err(error)) => summary.failures.push((case.name, format!("{error:#}"))),
                Err(payload) => {
                    let message = payload
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| payload.downcast_ref::<&str>().copied())
                        .unwrap_or("non-string panic");
                    summary.failures.push((case.name, message.to_owned()));
                }
            }
        }
        summary
    }

    pub fn should_have_passed(&self, selection: &str, at_least_tests: usize) {
        assert!(
            self.failures.is_empty(),
            "{selection} failed inside the suite:\n{}",
            self.failures
                .iter()
                .map(|(name, error)| format!("  {name}: {error}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        assert!(
            self.succeeded >= at_least_tests,
            "{selection} executed {} test(s), below the floor of {at_least_tests}; an empty selection must fail",
            self.succeeded,
        );
    }
}
