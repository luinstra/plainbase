//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/CompanionEligibility.kt`.

use std::fmt;

use crate::{ConfigInputProvenance, Setting};

/// An intentional empty candidate never falls back to disk.
// hazard 13: Kotlin's `Candidate` is a plain class compared by identity, so no `PartialEq` is derived.
pub enum RootsInput {
    ManagedOnDisk,
    Candidate(Option<String>),
}

// Kotlin's `Candidate.toString` is the bare class name: the candidate text is operator configuration.
impl fmt::Debug for RootsInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ManagedOnDisk => "ManagedOnDisk",
            Self::Candidate(_) => "Candidate",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EligibilitySource {
    StatePaths,
    OperatorFile,
    ManagedFile,
    CandidateRoots,
    Configuration,
}

impl EligibilitySource {
    pub const ENTRIES: [Self; 5] = [
        Self::StatePaths,
        Self::OperatorFile,
        Self::ManagedFile,
        Self::CandidateRoots,
        Self::Configuration,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::StatePaths => "STATE_PATHS",
            Self::OperatorFile => "OPERATOR_FILE",
            Self::ManagedFile => "MANAGED_FILE",
            Self::CandidateRoots => "CANDIDATE_ROOTS",
            Self::Configuration => "CONFIGURATION",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EligibilityRefusal {
    NormalizationRequired,
    NotOptedIn,
    InvalidConfig,
    LegacyState,
    InvalidStatePath,
    UnreadableInput,
}

impl EligibilityRefusal {
    pub const ENTRIES: [Self; 6] = [
        Self::NormalizationRequired,
        Self::NotOptedIn,
        Self::InvalidConfig,
        Self::LegacyState,
        Self::InvalidStatePath,
        Self::UnreadableInput,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::NormalizationRequired => "NORMALIZATION_REQUIRED",
            Self::NotOptedIn => "NOT_OPTED_IN",
            Self::InvalidConfig => "INVALID_CONFIG",
            Self::LegacyState => "LEGACY_STATE",
            Self::InvalidStatePath => "INVALID_STATE_PATH",
            Self::UnreadableInput => "UNREADABLE_INPUT",
        }
    }

    /// Fixed text: a refusal never echoes a path or a configuration value.
    pub const fn message(self) -> &'static str {
        match self {
            Self::NormalizationRequired => {
                "Companion inputs require literal configuration, explicit secret environment keys and a plain service origin."
            }
            Self::NotOptedIn => {
                "Companion use requires literal local.enabled=true in the operator configuration."
            }
            Self::InvalidConfig => "Companion configuration is invalid.",
            Self::LegacyState => {
                "Legacy launch-directory state requires an explicit DATA_DIR; see the offline migration guide."
            }
            Self::InvalidStatePath => {
                "HOME/DATA_DIR is invalid; set a valid absolute HOME or an explicit nonblank DATA_DIR."
            }
            Self::UnreadableInput => "Companion configuration input cannot be read.",
        }
    }
}

// hazard 13: Kotlin's `Eligible` compares its provenance, a plain class, by identity, so no `PartialEq` is derived.
#[derive(Debug)]
pub enum CompanionEligibility {
    Eligible(ConfigInputProvenance),
    Refused(Refused),
}

/// Kotlin defaults `input` to null.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Refused {
    pub reason: EligibilityRefusal,
    pub source: EligibilitySource,
    pub input: Option<Setting>,
}

impl Refused {
    pub const fn message(&self) -> &'static str {
        self.reason.message()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_value_policy::fixture::rows;

    #[test]
    fn refusal_names_messages_and_enum_order_match_the_jvm_dump() {
        let refusals = rows("refusal");
        assert_eq!(refusals.len(), EligibilityRefusal::ENTRIES.len());
        for (reason, (name, message)) in EligibilityRefusal::ENTRIES.into_iter().zip(refusals) {
            assert_eq!(reason.name(), name);
            assert_eq!(Some(reason.message()), message.as_deref(), "{name}");
        }
        let dumped = rows("enum");
        let order = |enum_name: &str| {
            dumped
                .iter()
                .find(|(label, _)| label == enum_name)
                .unwrap()
                .1
                .clone()
        };
        let source_names = EligibilitySource::ENTRIES.map(EligibilitySource::name);
        assert_eq!(order("EligibilitySource"), Some(source_names.join(",")));
        let refusal_names = EligibilityRefusal::ENTRIES.map(EligibilityRefusal::name);
        assert_eq!(order("EligibilityRefusal"), Some(refusal_names.join(",")));
    }

    #[test]
    fn a_refusal_message_is_its_reasons_fixed_text_whatever_the_source_and_input() {
        for reason in EligibilityRefusal::ENTRIES {
            for source in EligibilitySource::ENTRIES {
                for input in [None, Some(Setting::LocalEnabled), Some(Setting::S3Endpoint)] {
                    let refused = Refused {
                        reason,
                        source,
                        input,
                    };
                    assert_eq!(refused.message(), reason.message());
                }
            }
        }
    }

    #[test]
    fn candidate_debug_hides_the_candidate_text() {
        let candidate = RootsInput::Candidate(Some(
            "roots.notes { path=\"/private-sentinel\" }".to_owned(),
        ));
        assert_eq!(format!("{candidate:?}"), "Candidate");
        assert_eq!(format!("{:?}", RootsInput::Candidate(None)), "Candidate");
        assert_eq!(format!("{:?}", RootsInput::ManagedOnDisk), "ManagedOnDisk");
    }
}
