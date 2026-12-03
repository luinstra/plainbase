//! Port of the token-service and policy audit tests over real SQLite repositories.

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use plainbase_domain::compat::Clock;
use plainbase_domain::discussion::IdentityDigest;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{Agent, EditGrant, Human, Principal, SubjectKey};
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, AuditEntry, AuditRepository, Role,
    RoleRepository, StoreError,
};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootRegistry};
use plainbase_domain::service::{
    AccessDenied, ApiTokenService, DenyReason, DiscussionAction, DiscussionFacts, IdProvider,
    PolicyService, ReliedOn, RootedResource, ServiceError, WriteClass,
};
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{
    AppDb, SQL_SOURCES, SqlDelightApiTokenRepository, SqlDelightAuditRepository,
    SqlDelightRoleRepository,
};
use rusqlite::Connection;
use time::OffsetDateTime;

const HOUR: Duration = Duration::from_secs(3600);
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap()
}

// A clock the test moves forward, so expiry and last-used assertions are deterministic.
struct MutableClock(Mutex<OffsetDateTime>);

impl Clock for MutableClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().unwrap()
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct World {
    roles: Arc<SqlDelightRoleRepository>,
    tokens: Arc<SqlDelightApiTokenRepository>,
    audit: Arc<SqlDelightAuditRepository>,
    clock: Arc<MutableClock>,
    // Close the repositories' pooled connections before removing their directory.
    _dir: TempDir,
}

impl World {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "plainbase-store-policy-services-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let dir = TempDir(dir);
        let path = dir.0.join("plainbase.db");
        let db = Arc::new(AppDb::new(
            move || {
                let connection = Connection::open(&path)?;
                connection.pragma_update(None, "foreign_keys", false)?;
                Ok(connection)
            },
            Duration::from_millis(3000),
        ));
        // The opener runs per pooled connection, but CREATE TABLE must run only once on this shared file.
        db.autocommit::<_, StoreError>(|connection| {
            for (name, label) in [
                ("SubjectRole", "selectByIdentity"),
                ("ApiTokens", "insert"),
                ("AuditLog", "insert"),
            ] {
                let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                let ddl = source.split(&format!("\n{label}:")).next().unwrap();
                connection
                    .execute_batch(ddl)
                    .map_err(|e| StoreError::caused_by(e.to_string(), e))?;
            }
            Ok(())
        })
        .unwrap();
        Self {
            roles: Arc::new(SqlDelightRoleRepository::new(Arc::clone(&db))),
            tokens: Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(&db))),
            audit: Arc::new(SqlDelightAuditRepository::new(db)),
            clock: Arc::new(MutableClock(Mutex::new(now()))),
            _dir: dir,
        }
    }

    fn service(&self) -> ApiTokenService {
        self.service_over(self.tokens.clone())
    }

    fn service_over(&self, tokens: Arc<dyn ApiTokenRepository>) -> ApiTokenService {
        ApiTokenService::new(
            Arc::new(ApiTokenMinter::default()),
            Arc::new(TokenHasher),
            tokens,
            self.clock.clone(),
        )
    }

    fn policy(&self, ids: &Arc<dyn IdProvider>, enforced: bool) -> PolicyService {
        self.policy_with(ids, enforced, |_| true)
    }

    fn policy_with(
        &self,
        ids: &Arc<dyn IdProvider>,
        enforced: bool,
        discussions_enabled_of: impl Fn(&RootName) -> bool + Send + Sync + 'static,
    ) -> PolicyService {
        PolicyService::new(
            self.roles.clone(),
            self.tokens.clone(),
            self.audit.clone(),
            Arc::clone(ids),
            self.clock.clone(),
            enforced,
            discussions_enabled_of,
        )
    }

    fn grant(&self, external_id: &str, role: Role) {
        self.roles
            .upsert("builtin", external_id, role, now())
            .unwrap();
    }

    fn agent(&self, mode: AgentMode) -> Principal {
        // Exercise the production minter and hasher even when only the persisted mode decides authorization.
        let token_id = self.service().mint("agent", mode, None).unwrap().id;
        Principal::Agent(Agent { token_id })
    }

    fn revoke(&self, principal: &Principal) {
        let Principal::Agent(agent) = principal else {
            panic!("expected agent, got {principal:?}");
        };
        self.tokens.revoke(&agent.token_id, now()).unwrap();
    }

    fn recent(&self, limit: i32) -> Vec<AuditEntry> {
        self.audit.recent(limit).unwrap()
    }

    fn latest(&self) -> AuditEntry {
        let [row]: [AuditEntry; 1] = self.recent(1).try_into().expect("exactly one row");
        row
    }
}

fn serial_ids() -> Arc<dyn IdProvider> {
    ids_from("0190aaaa-bbbb-7ccc-8ddd-", 0)
}

fn test_ids() -> Arc<dyn IdProvider> {
    ids_from("01900000-0000-7000-8000-", 1)
}

fn ids_from(prefix: &'static str, start: usize) -> Arc<dyn IdProvider> {
    let next = AtomicUsize::new(start);
    Arc::new(move || {
        let n = next.fetch_add(1, Ordering::SeqCst);
        PageId::require(&format!("{prefix}{n:012}")).unwrap()
    })
}

fn human(external_id: &str) -> Principal {
    Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: external_id.to_owned(),
    })
}

fn unrooted(resource: &str) -> RootedResource {
    RootedResource {
        root: None,
        resource: resource.to_owned(),
    }
}

// Unknown-page resources stay bare and skip the root editable check, isolating the role decision.
fn edit(
    policy: &PolicyService,
    principal: &Principal,
    resource: &str,
) -> Result<EditGrant, ServiceError> {
    policy.check_edit(principal, WriteClass::PageEdit, &unrooted(resource))
}

fn digest(issuer: &str, id: &str) -> Result<String, Box<dyn Error>> {
    let subject = SubjectKey::new(issuer, id)?;
    Ok(IdentityDigest::of(&subject)?)
}

fn known(starter: Option<String>, author: Option<String>) -> DiscussionFacts {
    DiscussionFacts::Known {
        state: "ok".to_owned(),
        page_id: None,
        status: Some("open".to_owned()),
        starter_key: starter,
        author_key: author,
    }
}

fn owner_facts() -> Result<DiscussionFacts, Box<dyn Error>> {
    let owner = digest("builtin", "owner")?;
    Ok(known(Some(owner.clone()), Some(owner)))
}

fn discussion(resource: &str) -> RootedResource {
    RootedResource {
        root: Some(RootName::PRIMARY),
        resource: resource.to_owned(),
    }
}

const DISCUSSION_ACTIONS: [DiscussionAction; 8] = [
    DiscussionAction::Start,
    DiscussionAction::Comment,
    DiscussionAction::Edit,
    DiscussionAction::Retract,
    DiscussionAction::Resolve,
    DiscussionAction::Reopen,
    DiscussionAction::Reattach,
    DiscussionAction::Purge,
];

fn access_denied<G>(result: Result<G, ServiceError>) -> AccessDenied {
    match result {
        Err(ServiceError::Denied(denied)) => denied,
        Err(other) => panic!("expected AccessDenied, got {other:?}"),
        Ok(_) => panic!("expected AccessDenied, got Ok"),
    }
}

// A stale read still sees an active token, but a concurrent revoke or expiry wins the conditional write.
// Authentication must trust that write, not the earlier read.
struct RaceLosingRepo {
    delegate: Arc<SqlDelightApiTokenRepository>,
    touch_calls: AtomicUsize,
}

impl ApiTokenRepository for RaceLosingRepo {
    fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
        self.delegate.insert(row)
    }
    fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
        self.delegate.find_by_id(id)
    }
    fn mode_of(&self, id: &str, at: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
        self.delegate.mode_of(id, at)
    }
    fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.delegate.agent_label_by_id(id)
    }
    fn touch_if_active(&self, _: &str, _: OffsetDateTime) -> Result<bool, StoreError> {
        self.touch_calls.fetch_add(1, Ordering::SeqCst);
        Ok(false)
    }
    fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.delegate.revoke(id, at)
    }
    fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
        self.delegate.all()
    }
}

#[test]
fn mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock_on_sqlite() {
    let world = World::new();
    let service = world.service();
    let minted = service.mint("ci-bot", AgentMode::ReadOnly, None).unwrap();
    *world.clock.0.lock().unwrap() = now() + HOUR;
    assert_eq!(
        service.authenticate(&minted.plaintext).unwrap(),
        Principal::Agent(Agent {
            token_id: minted.id
        })
    );
    let rows = service.list().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].last_used_at, Some(now() + HOUR));
}

#[test]
fn a_wrong_secret_resolves_to_anonymous_on_sqlite() {
    let world = World::new();
    let service = world.service();
    let minted = service.mint("ci-bot", AgentMode::ReadOnly, None).unwrap();
    let suffix = if minted.plaintext.ends_with('A') {
        "BB"
    } else {
        "AA"
    };
    // The minted alphabet is ASCII, so dropping its last two characters also drops two bytes.
    let wrong = format!(
        "{}{suffix}",
        &minted.plaintext[..minted.plaintext.len() - 2]
    );
    assert_eq!(service.authenticate(&wrong).unwrap(), Principal::Anonymous);
}

#[test]
fn an_unknown_but_well_formed_prefix_resolves_to_anonymous_on_sqlite() {
    let world = World::new();
    // This valid public id and base64url secret were never minted, exercising the anti-enumeration path.
    assert_eq!(
        world
            .service()
            .authenticate("pb_00112233445566ff_AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8")
            .unwrap(),
        Principal::Anonymous
    );
}

#[test]
fn a_revoked_token_resolves_to_anonymous_on_sqlite() {
    let world = World::new();
    let service = world.service();
    let minted = service.mint("ci-bot", AgentMode::ReadOnly, None).unwrap();
    service.revoke(&minted.id).unwrap();
    assert_eq!(
        service.authenticate(&minted.plaintext).unwrap(),
        Principal::Anonymous
    );
}

#[test]
fn an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at_on_sqlite() {
    let world = World::new();
    let service = world.service();
    let minted = service
        .mint("ci-bot", AgentMode::ReadOnly, Some(HOUR))
        .unwrap();
    assert!(matches!(
        service.authenticate(&minted.plaintext).unwrap(),
        Principal::Agent(_)
    ));
    *world.clock.0.lock().unwrap() = now() + 2 * HOUR;
    assert_eq!(
        service.authenticate(&minted.plaintext).unwrap(),
        Principal::Anonymous
    );
}

#[test]
fn authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous_on_sqlite()
 {
    let world = World::new();
    let racing = Arc::new(RaceLosingRepo {
        delegate: world.tokens.clone(),
        touch_calls: AtomicUsize::new(0),
    });
    let service = world.service_over(racing.clone());
    let minted = service.mint("ci-bot", AgentMode::ReadOnly, None).unwrap();
    // The genuine secret verifies and the stale read would admit this unrevoked row.
    assert_eq!(
        world
            .tokens
            .find_by_id(&minted.id)
            .unwrap()
            .unwrap()
            .revoked_at,
        None
    );
    // ...but the conditional touch, the linearization point, reports the row was no longer active.
    assert_eq!(
        service.authenticate(&minted.plaintext).unwrap(),
        Principal::Anonymous
    );
    // Success was decided by the one conditional write.
    assert_eq!(racing.touch_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn check_edit_returns_a_grant_on_allow_and_audits_exactly_one_allowed_row_check_read_audits_nothing_on_sqlite()
 {
    let world = World::new();
    let policy = world.policy(&serial_ids(), true);
    world.grant("editor", Role::Editor);
    edit(&policy, &human("editor"), "page-1").unwrap();
    policy.check_read(&human("editor"), "page-1").unwrap();
    let rows = world.recent(10);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].decision, "allowed");
    assert_eq!(rows[0].action, "EDIT");
    assert_eq!(rows[0].resource, "page-1");
    assert_eq!(rows[0].principal_kind, "human");
    assert_eq!(rows[0].external_id.as_deref(), Some("editor"));
}

#[test]
fn a_denied_mutating_check_audits_exactly_one_denied_row_before_throwing_on_sqlite() {
    let world = World::new();
    let policy = world.policy(&serial_ids(), true);
    world.grant("viewer", Role::Viewer);
    access_denied(edit(&policy, &human("viewer"), "page-9"));
    let rows = world.recent(10);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].decision, "denied");
    assert_eq!(rows[0].resource, "page-9");
}

#[test]
fn admin_gets_an_approve_grant_and_the_audit_row_is_action_approve_decision_allowed_on_sqlite() {
    let world = World::new();
    // Off mode bypasses the role matrix, so approval coverage must enforce authorization.
    let policy = world.policy(&serial_ids(), true);
    world.grant("admin", Role::Admin);
    policy
        .check_approve(&human("admin"), "proposal:p1:approve")
        .unwrap();
    let rows = world.recent(10);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, "APPROVE");
    assert_eq!(rows[0].decision, "allowed");
    assert_eq!(rows[0].resource, "proposal:p1:approve");
}

#[test]
fn viewer_editor_every_agent_mode_and_anonymous_are_denied_the_deny_row_is_written_before_the_throw_on_sqlite()
 {
    let world = World::new();
    let policy = world.policy(&serial_ids(), true);
    world.grant("viewer", Role::Viewer);
    world.grant("editor", Role::Editor);
    let propose_agent = world.agent(AgentMode::Propose);
    let commit_agent = world.agent(AgentMode::Commit);
    let read_only_agent = world.agent(AgentMode::ReadOnly);

    let denied = [
        human("viewer"),
        human("editor"),
        propose_agent,
        commit_agent,
        read_only_agent,
        Principal::Anonymous,
    ];
    for principal in &denied {
        access_denied(policy.check_approve(principal, "proposal:p1:approve"));
    }
    // One denied audit row per attempt, all action=APPROVE decision=denied (written before each failure).
    let rows = world.recent(20);
    assert_eq!(rows.len(), denied.len());
    assert!(rows.iter().all(|row| row.action == "APPROVE"));
    assert!(rows.iter().all(|row| row.decision == "denied"));
}

#[test]
fn viewer_ownership_allows_only_matching_mutations_and_records_one_decision_on_sqlite()
-> Result<(), Box<dyn Error>> {
    let world = World::new();
    let policy = world.policy(&serial_ids(), true);
    world.grant("owner", Role::Viewer);
    world.grant("other", Role::Viewer);
    let resource = discussion("discussion/d/comment/c");

    let grant = policy
        .check_discussion(
            &human("owner"),
            DiscussionAction::Edit,
            &owner_facts()?,
            &resource,
        )
        .unwrap();
    assert_eq!(
        grant.relied_on().author,
        Some(SubjectKey::of(&human("owner")).unwrap())
    );
    access_denied(policy.check_discussion(
        &human("other"),
        DiscussionAction::Edit,
        &owner_facts()?,
        &resource,
    ));
    // Equal timestamps are ordered by descending audit id, so the denied attempt must appear first.
    let rows: Vec<(String, String, String)> = (world.recent(10).into_iter())
        .map(|row| (row.action, row.resource, row.decision))
        .collect();
    let audited = format!("{}:discussion/d/comment/c", RootName::PRIMARY.value());
    let row = |decision: &str| ("DISCUSS".to_owned(), audited.clone(), decision.to_owned());
    assert_eq!(rows, [row("denied"), row("allowed")]);
    Ok(())
}

#[test]
fn human_discussion_matrix_keeps_edits_author_owned_and_viewer_status_starter_owned_on_sqlite()
-> Result<(), Box<dyn Error>> {
    let world = World::new();
    let policy = world.policy(&serial_ids(), true);
    for (id, role) in [
        ("viewer", Role::Viewer),
        ("editor", Role::Editor),
        ("admin", Role::Admin),
    ] {
        world.grant(id, role);
    }
    let other_facts = known(
        Some(digest("builtin", "starter")?),
        Some(digest("builtin", "author")?),
    );
    let resource = discussion("discussion/d");
    let check = |id: &str, action: DiscussionAction, facts: &DiscussionFacts| {
        policy.check_discussion(&human(id), action, facts, &resource)
    };

    for id in ["viewer", "editor", "admin"] {
        check(id, DiscussionAction::Start, &DiscussionFacts::Missing).unwrap();
        check(id, DiscussionAction::Comment, &other_facts).unwrap();
        access_denied(check(id, DiscussionAction::Edit, &other_facts));
        access_denied(check(id, DiscussionAction::Retract, &other_facts));
    }
    access_denied(check("viewer", DiscussionAction::Resolve, &other_facts));
    check("editor", DiscussionAction::Resolve, &other_facts).unwrap();
    check("admin", DiscussionAction::Reopen, &other_facts).unwrap();
    access_denied(check("viewer", DiscussionAction::Reattach, &other_facts));
    check("editor", DiscussionAction::Reattach, &other_facts).unwrap();
    for id in ["viewer", "editor"] {
        access_denied(check(id, DiscussionAction::Purge, &other_facts));
    }
    check("admin", DiscussionAction::Purge, &DiscussionFacts::Unknown).unwrap();
    assert_eq!(world.recent(50).len(), 20);
    Ok(())
}

#[test]
fn off_mode_anonymous_bypasses_ownership_and_purge_with_no_relied_fact_on_sqlite()
-> Result<(), Box<dyn Error>> {
    let world = World::new();
    let policy = world.policy(&serial_ids(), false);
    let resource = discussion("discussion/d");
    let other_facts = known(
        Some(digest("builtin", "starter")?),
        Some(digest("builtin", "author")?),
    );
    for action in [
        DiscussionAction::Edit,
        DiscussionAction::Retract,
        DiscussionAction::Resolve,
        DiscussionAction::Reopen,
        DiscussionAction::Reattach,
    ] {
        let grant = policy
            .check_discussion(&Principal::Anonymous, action, &other_facts, &resource)
            .unwrap();
        assert_eq!(grant.relied_on(), &ReliedOn::default(), "{action:?}");
    }
    let purge = policy
        .check_discussion(
            &Principal::Anonymous,
            DiscussionAction::Purge,
            &DiscussionFacts::Unknown,
            &resource,
        )
        .unwrap();
    assert_eq!(purge.relied_on(), &ReliedOn::default());
    assert!(world.recent(10).iter().all(|row| row.decision == "allowed"));
    Ok(())
}

#[test]
fn off_mode_agents_still_require_live_tokens_and_discussion_mode_capability_on_sqlite()
-> Result<(), Box<dyn Error>> {
    let world = World::new();
    let policy = world.policy(&serial_ids(), false);
    let read_only = world.agent(AgentMode::ReadOnly);
    let propose = world.agent(AgentMode::Propose);
    let commit = world.agent(AgentMode::Commit);
    let resource = discussion("discussion/d");
    let other_facts = known(
        Some(digest("builtin", "other")?),
        Some(digest("builtin", "other")?),
    );
    let check = |principal: &Principal, action: DiscussionAction| {
        policy.check_discussion(principal, action, &other_facts, &resource)
    };

    assert_eq!(
        policy
            .check_discussion_read(&read_only, &resource, false)
            .unwrap(),
        None
    );
    access_denied(check(&read_only, DiscussionAction::Comment));
    for principal in [&propose, &commit] {
        check(principal, DiscussionAction::Resolve).unwrap();
        access_denied(check(principal, DiscussionAction::Edit));
        access_denied(check(principal, DiscussionAction::Reattach));
        access_denied(check(principal, DiscussionAction::Purge));
    }
    world.revoke(&propose);
    access_denied(policy.check_discussion_read(&propose, &resource, false));
    access_denied(check(&propose, DiscussionAction::Comment));
    let rows = world.recent(20);
    let count = |decision: &str| rows.iter().filter(|row| row.decision == decision).count();
    assert_eq!(count("allowed"), 2);
    assert_eq!(count("denied"), 8);
    Ok(())
}

#[test]
fn configured_disable_precedes_mode_role_and_ownership_for_every_known_root_write_on_sqlite()
-> Result<(), Box<dyn Error>> {
    let world = World::new();
    world.grant("admin", Role::Admin);
    world.grant("viewer", Role::Viewer);
    let agents: Vec<Principal> = AgentMode::ENTRIES
        .into_iter()
        .map(|mode| world.agent(mode))
        .collect();
    let callers: Vec<Principal> = [human("admin"), human("viewer")]
        .into_iter()
        .chain(agents.iter().cloned())
        .collect();
    let predicate_calls = Arc::new(AtomicUsize::new(0));
    let audit_ids = test_ids();
    let policy = |enforced: bool, editable: bool, object_backed: bool| {
        let calls = Arc::clone(&predicate_calls);
        world
            .policy_with(&audit_ids, enforced, move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                false
            })
            .with_editable_of(move |_| editable)
            .with_object_backend_of(move |_| object_backed)
    };
    let calls = || predicate_calls.load(Ordering::SeqCst);
    let resource = discussion("discussion/d");
    let facts = owner_facts()?;

    for principal in &callers {
        let guarded = policy(true, true, false);
        assert_eq!(
            guarded
                .check_discussion_read(principal, &resource, false)
                .unwrap(),
            Some(DenyReason::DiscussionsDisabled)
        );
        for action in DISCUSSION_ACTIONS {
            let before = world.recent(500).len();
            let denied =
                access_denied(guarded.check_discussion(principal, action, &facts, &resource));
            assert_eq!(denied.reason, DenyReason::DiscussionsDisabled);
            assert_eq!(world.recent(500).len(), before + 1);
            assert_eq!(world.latest().decision, "denied");
        }
    }
    for action in DISCUSSION_ACTIONS {
        let off = policy(false, true, false);
        let denied =
            access_denied(off.check_discussion(&Principal::Anonymous, action, &facts, &resource));
        assert_eq!(denied.reason, DenyReason::DiscussionsDisabled);
    }
    assert_eq!(
        policy(false, false, false)
            .check_discussion_read(&Principal::Anonymous, &resource, false)
            .unwrap(),
        Some(DenyReason::RootNotEditable)
    );
    assert_eq!(
        policy(false, true, true)
            .check_discussion_read(&Principal::Anonymous, &resource, false)
            .unwrap(),
        Some(DenyReason::DiscussionsUnsupported)
    );
    let before_earlier_topology = calls();
    for (guarded, reason) in [
        (policy(false, false, false), DenyReason::RootNotEditable),
        (
            policy(false, true, true),
            DenyReason::DiscussionsUnsupported,
        ),
    ] {
        let denied = access_denied(guarded.check_discussion(
            &Principal::Anonymous,
            DiscussionAction::Purge,
            &facts,
            &resource,
        ));
        assert_eq!(denied.reason, reason);
    }
    assert_eq!(calls(), before_earlier_topology);
    let before = calls();
    let anonymous = access_denied(policy(true, true, false).check_discussion(
        &Principal::Anonymous,
        DiscussionAction::Purge,
        &facts,
        &resource,
    ));
    assert_eq!(anonymous.reason, DenyReason::Policy);
    world.revoke(&agents[0]);
    let revoked = access_denied(policy(true, true, false).check_discussion(
        &agents[0],
        DiscussionAction::Comment,
        &facts,
        &resource,
    ));
    assert_eq!(revoked.reason, DenyReason::Policy);
    assert_eq!(calls(), before);
    Ok(())
}

#[test]
fn null_root_missing_facts_preserve_caller_permissions_without_consulting_topology_on_sqlite() {
    let world = World::new();
    world.grant("admin", Role::Admin);
    world.grant("viewer", Role::Viewer);
    let agents: Vec<(AgentMode, Principal)> = AgentMode::ENTRIES
        .into_iter()
        .map(|mode| {
            let agent = world.agent(mode);
            (mode, agent)
        })
        .collect();
    let predicate_calls = Arc::new(AtomicUsize::new(0));
    let audit_ids = test_ids();
    let policy = |enforced: bool| {
        let calls = Arc::clone(&predicate_calls);
        world.policy_with(&audit_ids, enforced, move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            false
        })
    };
    let callers: Vec<(Principal, bool)> = [
        (Principal::Anonymous, false),
        (human("admin"), true),
        (human("viewer"), true),
    ]
    .into_iter()
    .chain(agents.iter().map(|(_, agent)| (agent.clone(), true)))
    .collect();
    let resource = unrooted("discussion/missing");

    for (principal, enforced) in &callers {
        let guarded = policy(*enforced);
        for action in DISCUSSION_ACTIONS
            .into_iter()
            .filter(|action| *action != DiscussionAction::Start)
        {
            let mode = (agents.iter())
                .find(|(_, agent)| agent == principal)
                .map(|(mode, _)| *mode);
            let allowed = match mode {
                Some(AgentMode::ReadOnly) => false,
                Some(_) => {
                    action != DiscussionAction::Reattach && action != DiscussionAction::Purge
                }
                None if *principal == human("viewer") => action != DiscussionAction::Purge,
                None => true,
            };
            let result =
                guarded.check_discussion(principal, action, &DiscussionFacts::Missing, &resource);
            if allowed {
                result.unwrap();
            } else {
                access_denied(result);
            }
            let latest = world.latest();
            assert_eq!(latest.resource, resource.audit());
            assert_eq!(latest.decision, if allowed { "allowed" } else { "denied" });
        }
        assert_eq!(
            guarded
                .check_discussion_read(principal, &resource, false)
                .unwrap(),
            None
        );
    }
    assert_eq!(predicate_calls.load(Ordering::SeqCst), 0);
    let registry = RootRegistry::of(vec![Root::new(
        RootName::PRIMARY,
        RootBackend::Local {
            path: PathBuf::from("/roots/docs"),
        },
        true,
        HistoryMode::Off,
    )])
    .unwrap();
    let exact_predicate = move |name: &RootName| {
        registry
            .by_name(name)
            .is_some_and(|root| root.discussions_enabled)
    };
    let unknown = RootName::require("unknown").unwrap();
    assert!(!exact_predicate(&unknown));
    let defense = world
        .policy_with(&test_ids(), false, exact_predicate)
        .with_editable_of(|_| true)
        .with_object_backend_of(|_| false);
    let unknown_resource = RootedResource {
        root: Some(unknown),
        resource: "discussion/d".to_owned(),
    };
    assert_eq!(
        defense
            .check_discussion_read(&Principal::Anonymous, &unknown_resource, false)
            .unwrap(),
        Some(DenyReason::DiscussionsDisabled)
    );
}
