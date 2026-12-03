//! Policy matrices through the real SQLite role, token and audit repositories.

#[path = "support/policy_db.rs"]
mod policy_db;

use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_domain::compat::Clock;
use plainbase_domain::discussion::IdentityDigest;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{
    Agent, CredentialError, Human, MintedToken, Principal, SubjectKey, TokenMinter,
};
use plainbase_domain::repository::{AgentMode, ApiTokenRepository, Role, RoleRepository};
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    ApiTokenService, DiscussionAction, DiscussionFacts, PolicyService, RootedResource,
    ServiceError, WriteClass,
};
use plainbase_security::TokenHasher;
use plainbase_store::sqldelight::{
    SqlDelightApiTokenRepository, SqlDelightAuditRepository, SqlDelightRoleRepository,
};
use serde::Deserialize;
use time::OffsetDateTime;

#[derive(Deserialize)]
struct Corpus {
    epoch_millis: i64,
    issuer: String,
    id_prefix: String,
    agent_label: String,
    agent_plaintext: String,
    agent_hash_byte: u8,
    state: String,
    status: String,
    other: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    enforced: bool,
    grants: Vec<(String, String)>,
    agents: Vec<String>,
    checks: Vec<Check>,
}

#[derive(Debug, Deserialize)]
struct Check {
    principal: String,
    action: Action,
    allowed: bool,
    resource: String,
    #[serde(default)]
    revoke_before: bool,
}

#[derive(Debug, Deserialize)]
enum Action {
    Read,
    Edit,
    Create,
    Manage,
    Approve,
    DiscussionRead,
    Comment,
    Resolve,
    Reattach,
    Purge,
}

struct FixedClock(OffsetDateTime);
impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

struct FixedMinter(MintedToken);
impl TokenMinter for FixedMinter {
    fn mint(&self) -> Result<MintedToken, CredentialError> {
        Ok(MintedToken {
            id: self.0.id.clone(),
            plaintext: self.0.plaintext.clone(),
            secret_hash: self.0.secret_hash,
        })
    }
}

fn run_case(index: usize, name: &str, check_count: usize) -> Result<(), Box<dyn Error>> {
    let corpus: Corpus = serde_json::from_str(include_str!("fixtures/policy-matrix.json")).unwrap();
    assert_eq!(corpus.cases.len(), 6);
    let case = &corpus.cases[index];
    assert_eq!(case.name, name);
    assert_eq!(case.checks.len(), check_count);
    let db = policy_db::memory_db();
    let roles = Arc::new(SqlDelightRoleRepository::new(db.clone()));
    let tokens = Arc::new(SqlDelightApiTokenRepository::new(db.clone()));
    let clock = Arc::new(FixedClock(
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(corpus.epoch_millis) * 1_000_000)
            .unwrap(),
    ));
    let prefix = corpus.id_prefix;
    let next = AtomicUsize::new(0);
    let policy = PolicyService::new(
        roles.clone(),
        tokens.clone(),
        Arc::new(SqlDelightAuditRepository::new(db)),
        Arc::new(move || {
            PageId::require(&format!(
                "{prefix}{:012}",
                next.fetch_add(1, Ordering::SeqCst)
            ))
            .unwrap()
        }),
        clock.clone(),
        case.enforced,
        |_| true,
    );
    for (id, role) in &case.grants {
        roles
            .upsert(
                &corpus.issuer,
                id,
                Role::value_of(role).unwrap(),
                clock.now(),
            )
            .unwrap();
    }
    let mut agents = HashMap::new();
    for mode in &case.agents {
        let minter = FixedMinter(MintedToken {
            id: format!("pb_{mode}"),
            plaintext: corpus.agent_plaintext.clone(),
            secret_hash: [corpus.agent_hash_byte; 32],
        });
        let service = ApiTokenService::new(
            Arc::new(minter),
            Arc::new(TokenHasher),
            tokens.clone(),
            clock.clone(),
        );
        let minted = service
            .mint(
                &corpus.agent_label,
                AgentMode::value_of(mode).unwrap(),
                None,
            )
            .unwrap();
        agents.insert(
            mode,
            Principal::Agent(Agent {
                token_id: minted.id,
            }),
        );
    }
    let subject = SubjectKey::new(&corpus.issuer, &corpus.other)?;
    let starter_key = IdentityDigest::of(&subject)?;
    let facts = DiscussionFacts::Known {
        state: corpus.state,
        page_id: None,
        status: Some(corpus.status),
        starter_key: Some(starter_key),
        author_key: None,
    };
    for check in &case.checks {
        let principal = agents.get(&check.principal).cloned().unwrap_or_else(|| {
            if check.principal == "anonymous" {
                Principal::Anonymous
            } else {
                Principal::Human(Human {
                    issuer: corpus.issuer.clone(),
                    external_id: check.principal.clone(),
                })
            }
        });
        if check.revoke_before {
            let Principal::Agent(agent) = &principal else {
                panic!("revoke requires an agent fixture")
            };
            tokens.revoke(&agent.token_id, clock.now()).unwrap();
        }
        let resource = RootedResource {
            root: None,
            resource: check.resource.clone(),
        };
        let discussion_resource = RootedResource {
            root: Some(RootName::PRIMARY),
            resource: check.resource.clone(),
        };
        let result = match check.action {
            Action::Read => policy.check_read(&principal, &check.resource),
            Action::Edit => policy
                .check_edit(&principal, WriteClass::PageEdit, &resource)
                .map(|_| ()),
            Action::Create => policy
                .check_create(&principal, WriteClass::PageCreate, &resource)
                .map(|_| ()),
            Action::Manage => policy.check_manage(&principal).map(|_| ()),
            Action::Approve => policy
                .check_approve(&principal, &check.resource)
                .map(|_| ()),
            Action::DiscussionRead => policy
                .check_discussion_read(&principal, &discussion_resource, false)
                .map(|reason| assert_eq!(reason, None)),
            Action::Comment | Action::Resolve | Action::Reattach | Action::Purge => {
                let action = match check.action {
                    Action::Comment => DiscussionAction::Comment,
                    Action::Resolve => DiscussionAction::Resolve,
                    Action::Reattach => DiscussionAction::Reattach,
                    Action::Purge => DiscussionAction::Purge,
                    _ => unreachable!(),
                };
                policy
                    .check_discussion(&principal, action, &facts, &discussion_resource)
                    .map(|_| ())
            }
        };
        if check.allowed {
            result.unwrap_or_else(|error| panic!("{}: {check:?}: {error}", case.name));
        } else {
            assert!(
                matches!(result, Err(ServiceError::Denied(_))),
                "{}: {check:?}: {result:?}",
                case.name
            );
        }
    }
    Ok(())
}

#[test]
fn the_full_role_x_action_matrix_for_a_human_subject() -> Result<(), Box<dyn Error>> {
    run_case(0, "the full role x action matrix for a Human subject", 12)
}

#[test]
fn anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything()
-> Result<(), Box<dyn Error>> {
    run_case(
        1,
        "anonymous and an unknown identity (no subject_role row) deny everything",
        4,
    )
}

#[test]
fn an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor()
-> Result<(), Box<dyn Error>> {
    run_case(
        2,
        "an Agent's mode maps onto the role axis: READ_ONLY -> VIEWER, PROPOSE/COMMIT -> EDITOR",
        7,
    )
}

#[test]
fn non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row()
-> Result<(), Box<dyn Error>> {
    run_case(
        3,
        "non-escalation: a 'role: admin' claim has ZERO effect \u{2014} privilege is only the subject_role row",
        2,
    )
}

#[test]
fn off_mode_enforced_false_authorizes_every_principal_incl_anonymous_the_e1_short_circuit()
-> Result<(), Box<dyn Error>> {
    run_case(
        4,
        "OFF mode (enforced=false) authorizes EVERY principal incl. Anonymous (the E1 short-circuit)",
        2,
    )
}

#[test]
fn agent_mode_remains_live_and_separate_from_the_human_discuss_role() -> Result<(), Box<dyn Error>>
{
    run_case(
        5,
        "agent mode remains live and separate from the human DISCUSS role",
        12,
    )
}
