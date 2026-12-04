// SPDX-License-Identifier: CC0-1.0

//! Changing a RESOURCE THAT LIVES ON a workspace whose own previous accepted change is
//! still in flight, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: every operation that CHANGES a workspace or a resource that lives
//! on it, and whose model declares `ConflictException` (`smithy_query(query="digest")` —
//! the three sub-resource creates, the three sub-resource deletes and
//! `UpdateWorkspaceAuthentication`, beside the three workspace mutations the sibling suite
//! drives), refuses a workspace resting in none of its statuses — one whose previous
//! accepted change the clock still owes a further change out of — with HTTP 409
//! `ConflictException` naming the status it is in, and stores nothing. A workspace the
//! clock has settled accepts the very same requests.
//!
//! The table spans what the rule generalises over: the in-flight status the workspace is in
//! (every value of `IN_FLIGHT_WORKSPACE_STATUSES`, each reached through the call that leaves
//! it there, `CREATING` through the create itself), and the operation (all seven), over
//! both kinds of sub-resource (an API key, a service account and its token) and the
//! workspace's own authentication record.
//!
//! The clock is HELD after each accepted call — the instant the change it owes falls due is
//! pushed out, leaving the status the accepted call wrote exactly as written — so no case
//! races [`LIFECYCLE_TRANSITION`] for a transient status.
//!
//! It is a CHILD module of this suite rather than a suite of its own because this crate
//! still declares each suite by hand in `tests/all.rs`, which a fix may not edit; a module
//! declared from a declared suite needs no entry there, and keeps the same place once the
//! crate adopts the `automod` layout.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, IN_FLIGHT_WORKSPACE_STATUSES, LIFECYCLE_TRANSITION, WORKSPACE_ACTIVE,
    WORKSPACE_CREATING, WORKSPACE_DELETING, WORKSPACE_UPDATING, WORKSPACE_UPGRADING,
    WORKSPACE_VERSION_UPDATING,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The error code and `resourceType` a refused workspace change carries, spelled out here
/// rather than imported so a wrong code or type in the implementation fails.
const CONFLICT_CODE: &str = "ConflictException";
const WORKSPACE_TYPE: &str = "Workspace";

/// The version the fixture workspace runs, and the newer one a configuration update moves
/// it to. The fixture version is above the documented Grafana floor for service accounts
/// ("version 9 and above") and below the newest the service offers, so it has an upgrade
/// target at all. Source: the catalogue `ListVersions` publishes.
const FIXTURE_GRAFANA_VERSION: &str = "9.4";
const NEWER_GRAFANA_VERSION: &str = "10.4";

/// One of the two values `LicenseType` admits, the one whose association carries no Grafana
/// Labs token. Source: `smithy_query(query="shape", shape="LicenseType")`.
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// How long a case waits for a status the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How far out [`hold_the_clock`] pushes what the clock owes a workspace: far beyond
/// anything any case below waits for, so no read materialises it.
const CLOCK_HOLD: Duration = Duration::from_secs(3_600);

/// The emulator under test: the router a client talks to, beside the one shared engine its
/// handlers write through, so a case can read the stored records back as stored.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The error message, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// That workspace's reported `status`.
    fn workspace_status(&self) -> &str {
        self.body["workspace"]["status"].as_str().unwrap_or_default()
    }
}

async fn call(emulator: &Emulator, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// The resources one case addresses: the workspace, and the sub-resources it holds when the
/// case could create any (the ids a request path carries).
struct Fixture {
    workspace_id: String,
    key_name: String,
    service_account_id: String,
    token_id: String,
}

/// The one request an operation under the rule carries, built from the fixture it addresses.
struct Mutation {
    operation: &'static str,
    method: &'static str,
    uri: fn(&Fixture) -> String,
    body: fn(&Fixture) -> Option<Value>,
}

/// Every operation that changes a resource living on a workspace, or the workspace's own
/// authentication record, and declares `ConflictException`
/// (`smithy_query(query="digest")`). Each row carries a request the operation accepts on a
/// settled workspace, so the only thing a refusal can be about is the workspace's state.
fn mutations() -> Vec<Mutation> {
    vec![
        Mutation {
            operation: "CreateWorkspaceApiKey",
            method: "POST",
            uri: |fixture| format!("/workspaces/{}/apikeys", fixture.workspace_id),
            body: |_| Some(json!({"keyName": "minted", "keyRole": "ADMIN", "secondsToLive": 3_600})),
        },
        Mutation {
            operation: "CreateWorkspaceServiceAccount",
            method: "POST",
            uri: |fixture| format!("/workspaces/{}/serviceaccounts", fixture.workspace_id),
            body: |_| Some(json!({"name": "minted", "grafanaRole": "ADMIN"})),
        },
        Mutation {
            operation: "CreateWorkspaceServiceAccountToken",
            method: "POST",
            uri: |fixture| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}/tokens",
                    fixture.workspace_id, fixture.service_account_id
                )
            },
            body: |_| Some(json!({"name": "minted", "secondsToLive": 3_600})),
        },
        Mutation {
            operation: "UpdateWorkspaceAuthentication",
            method: "POST",
            uri: |fixture| format!("/workspaces/{}/authentication", fixture.workspace_id),
            body: |_| Some(json!({"authenticationProviders": ["SAML"]})),
        },
        Mutation {
            operation: "DeleteWorkspaceServiceAccountToken",
            method: "DELETE",
            uri: |fixture| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}/tokens/{}",
                    fixture.workspace_id, fixture.service_account_id, fixture.token_id
                )
            },
            body: |_| None,
        },
        Mutation {
            operation: "DeleteWorkspaceServiceAccount",
            method: "DELETE",
            uri: |fixture| {
                format!(
                    "/workspaces/{}/serviceaccounts/{}",
                    fixture.workspace_id, fixture.service_account_id
                )
            },
            body: |_| None,
        },
        Mutation {
            operation: "DeleteWorkspaceApiKey",
            method: "DELETE",
            uri: |fixture| {
                format!(
                    "/workspaces/{}/apikeys/{}",
                    fixture.workspace_id, fixture.key_name
                )
            },
            body: |_| None,
        },
    ]
}

/// Drive one mutation against the fixture it addresses.
async fn mutate(emulator: &Emulator, mutation: &Mutation, fixture: &Fixture) -> Answer {
    let uri = (mutation.uri)(fixture);
    call(emulator, mutation.method, &uri, (mutation.body)(fixture)).await
}

/// A workspace the clock has settled, running [`FIXTURE_GRAFANA_VERSION`].
async fn active_workspace(emulator: &Emulator) -> String {
    let created = call(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
            "grafanaVersion": FIXTURE_GRAFANA_VERSION,
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the fixture workspace must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateWorkspace must answer an id: {:?}", created.body))
        .to_string();
    await_status(emulator, &id, WORKSPACE_ACTIVE, "the fixture workspace").await;
    id
}

/// A settled workspace holding one API key, one service account and one token of that
/// account: the records the delete rows name, created while the workspace rests in
/// `ACTIVE` because that is the only state a create of one is accepted in.
async fn settled_fixture(emulator: &Emulator) -> Fixture {
    let workspace_id = active_workspace(emulator).await;

    let key = call(
        emulator,
        "POST",
        &format!("/workspaces/{workspace_id}/apikeys"),
        Some(json!({"keyName": "held", "keyRole": "VIEWER", "secondsToLive": 3_600})),
    )
    .await;
    assert_eq!(
        key.status, 200,
        "the fixture key must be minted on the settled workspace, got {} with {:?}",
        key.status, key.body
    );

    let account = call(
        emulator,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts"),
        Some(json!({"name": "held", "grafanaRole": "EDITOR"})),
    )
    .await;
    assert_eq!(
        account.status, 200,
        "the fixture service account must be created, got {} with {:?}",
        account.status, account.body
    );
    let service_account_id = account.body["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the create must answer an account id: {:?}", account.body))
        .to_string();

    let token = call(
        emulator,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts/{service_account_id}/tokens"),
        Some(json!({"name": "held", "secondsToLive": 3_600})),
    )
    .await;
    assert_eq!(
        token.status, 200,
        "the fixture token must be minted, got {} with {:?}",
        token.status, token.body
    );
    let token_id = token.body["serviceAccountToken"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the create must answer a token id: {:?}", token.body))
        .to_string();

    Fixture {
        workspace_id,
        key_name: "held".to_string(),
        service_account_id,
        token_id,
    }
}

/// How a case puts the workspace into the in-flight status it is about: the operation whose
/// `202` leaves it there.
#[derive(Debug, Clone, Copy)]
enum StartedBy {
    /// The create itself, which leaves the workspace `CREATING` — and holding nothing,
    /// because a sub-resource of it cannot be created before it is settled.
    Create,
    Update,
    ConfigurationUpdate,
    LicenseAssociation,
    Delete,
}

/// Build the fixture and leave it in the in-flight status this row is about, with the clock
/// held so the status stays as the accepted call wrote it.
async fn in_flight_fixture(emulator: &Emulator, started_by: StartedBy, case: &str) -> Fixture {
    let fixture = match started_by {
        StartedBy::Create => {
            // Nothing is settled yet, so this workspace holds no sub-resource at all: the
            // ids the delete rows name resolve to nothing, and the rule still answers for
            // the WORKSPACE, which is the resource in an inconsistent state.
            let created = call(
                emulator,
                "POST",
                "/workspaces",
                Some(json!({
                    "accountAccessType": "CURRENT_ACCOUNT",
                    "permissionType": "CUSTOMER_MANAGED",
                    "authenticationProviders": ["AWS_SSO"],
                    "grafanaVersion": FIXTURE_GRAFANA_VERSION,
                })),
            )
            .await;
            assert_eq!(
                created.status, 202,
                "case {case:?}: the fixture workspace must be created, got {} with {:?}",
                created.status, created.body
            );
            Fixture {
                workspace_id: created.body["workspace"]["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("CreateWorkspace must answer an id"))
                    .to_string(),
                key_name: "held".to_string(),
                service_account_id: "1".to_string(),
                token_id: "1".to_string(),
            }
        }
        _ => {
            let fixture = settled_fixture(emulator).await;
            let (method, uri, body) = match started_by {
                StartedBy::Update => (
                    "PUT",
                    format!("/workspaces/{}", fixture.workspace_id),
                    Some(json!({"workspaceDescription": "started-by-the-case"})),
                ),
                StartedBy::ConfigurationUpdate => (
                    "PUT",
                    format!("/workspaces/{}/configuration", fixture.workspace_id),
                    Some(json!({
                        "configuration": "{\"started\":\"by-the-case\"}",
                        "grafanaVersion": NEWER_GRAFANA_VERSION,
                    })),
                ),
                StartedBy::LicenseAssociation => (
                    "POST",
                    format!(
                        "/workspaces/{}/licenses/{ENTERPRISE_FREE_TRIAL}",
                        fixture.workspace_id
                    ),
                    None,
                ),
                StartedBy::Delete => (
                    "DELETE",
                    format!("/workspaces/{}", fixture.workspace_id),
                    None,
                ),
                StartedBy::Create => unreachable!("handled above"),
            };
            let accepted = call(emulator, method, &uri, body).await;
            assert_eq!(
                accepted.status, 202,
                "case {case:?}: the change this row starts must be accepted, got {} with {:?}",
                accepted.status, accepted.body
            );
            fixture
        }
    };
    hold_the_clock(emulator, &fixture.workspace_id, case);
    fixture
}

/// Hold the clock on the workspace `id`: push the instant the change it owes falls due far
/// enough out that no read below materialises it, so a case asserting on a status that is IN
/// FLIGHT does not race [`LIFECYCLE_TRANSITION`] for it.
fn hold_the_clock(emulator: &Emulator, id: &str, case: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the workspace {id}"));
    let pending = workspace.pending.as_mut().unwrap_or_else(|| {
        panic!(
            "case {case:?}: an accepted change must leave the clock owing the workspace a \
             further change, got status {:?} and nothing pending",
            workspace.status
        )
    });
    pending.due = SystemTime::now() + CLOCK_HOLD;
}

/// Release the clock held by [`hold_the_clock`]: what it owes falls due from now on.
fn release_the_clock(emulator: &Emulator, id: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    if let Some(workspace) = store.workspaces.get_mut(id) {
        if let Some(pending) = workspace.pending.as_mut() {
            pending.due = SystemTime::now();
        }
    }
}

/// Look again at the workspace `id` until `DescribeWorkspace` reports `status`, or the
/// deadline passes: the wait for something the clock owes, with nothing asserted about how
/// long it took.
async fn await_status(emulator: &Emulator, id: &str, status: &str, what: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = call(emulator, "GET", &format!("/workspaces/{id}"), None).await;
        if described.workspace_status() == status {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Everything a refused call could have written, read off the stored workspace: its status,
/// its authentication-provider list, the keys it holds, and its service accounts with their
/// tokens.
fn stored_state(emulator: &Emulator, id: &str) -> Vec<String> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    let Some(workspace) = store.workspaces.get(id) else {
        return vec!["no such workspace".to_string()];
    };
    let mut lines = vec![
        format!("status {}", workspace.status),
        format!("providers {:?}", workspace.authentication_providers),
    ];
    for (name, key) in &workspace.api_keys {
        lines.push(format!("key {name} role {}", key.role));
    }
    for account in &workspace.service_accounts {
        lines.push(format!(
            "account {} {} {}",
            account.id, account.name, account.grafana_role
        ));
        for token in &account.tokens {
            lines.push(format!("token {}/{} {}", account.id, token.id, token.name));
        }
    }
    lines
}

/// THE RULE: every change to a resource living on a workspace whose previous accepted
/// change is still in flight is refused with HTTP 409 `ConflictException` naming the status
/// the workspace is in, and writes nothing.
#[tokio::test]
async fn a_sub_resource_change_on_a_workspace_in_flight_is_a_conflict() {
    // (how the workspace got there, the status it reports) — one row per value of
    // `IN_FLIGHT_WORKSPACE_STATUSES`.
    let in_flight: [(StartedBy, &str); 5] = [
        (StartedBy::Create, WORKSPACE_CREATING),
        (StartedBy::Update, WORKSPACE_UPDATING),
        (StartedBy::ConfigurationUpdate, WORKSPACE_VERSION_UPDATING),
        (StartedBy::LicenseAssociation, WORKSPACE_UPGRADING),
        (StartedBy::Delete, WORKSPACE_DELETING),
    ];
    assert_eq!(
        in_flight.len(),
        IN_FLIGHT_WORKSPACE_STATUSES.len(),
        "every in-flight status must have a row: {IN_FLIGHT_WORKSPACE_STATUSES:?}"
    );

    for (started_by, status) in in_flight {
        // A fresh store per status: no row can pass on another's write.
        let emulator = emulator();
        let case = format!("a workspace in {status} (started by {started_by:?})");
        let fixture = in_flight_fixture(&emulator, started_by, &case).await;
        let described = call(
            &emulator,
            "GET",
            &format!("/workspaces/{}", fixture.workspace_id),
            None,
        )
        .await;
        assert_eq!(
            described.workspace_status(),
            status,
            "case {case:?}: the workspace must report {status} before the refusals, got {:?}",
            described.body
        );
        let before = stored_state(&emulator, &fixture.workspace_id);

        for mutation in mutations() {
            let case = format!("{} against {case}", mutation.operation);
            let refused = mutate(&emulator, &mutation, &fixture).await;
            assert_eq!(
                refused.status, 409,
                "case {case:?}: expected HTTP 409, got {} with {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                CONFLICT_CODE,
                "case {case:?}: expected {CONFLICT_CODE}, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.message(),
                format!("Workspace operation failed. Workspace is currently in the {status} state."),
                "case {case:?}: expected the conflict to name the status, got {:?}",
                refused.message()
            );
            assert_eq!(
                (
                    refused.body["resourceId"].as_str().unwrap_or_default(),
                    refused.body["resourceType"].as_str().unwrap_or_default(),
                ),
                (fixture.workspace_id.as_str(), WORKSPACE_TYPE),
                "case {case:?}: the conflict must name the workspace in the way, got {:?}",
                refused.body
            );

            let after = stored_state(&emulator, &fixture.workspace_id);
            assert_eq!(
                before, after,
                "case {case:?}: a refused change must leave the stored records untouched"
            );
        }
    }
}

/// The refusal is about the workspace's STATE, not about the operation: once the clock has
/// settled the workspace, every one of the same requests is accepted and takes effect.
#[tokio::test]
async fn once_the_workspace_is_settled_the_same_changes_are_accepted() {
    let emulator = emulator();
    let case = "a workspace settled out of UPDATING";
    let fixture = in_flight_fixture(&emulator, StartedBy::Update, case).await;

    let refused = mutate(&emulator, &mutations()[0], &fixture).await;
    assert_eq!(
        refused.status, 409,
        "case {case:?}: the change must first be refused while the update is in flight, got \
         {} with {:?}",
        refused.status, refused.body
    );

    release_the_clock(&emulator, &fixture.workspace_id);
    await_status(&emulator, &fixture.workspace_id, WORKSPACE_ACTIVE, case).await;

    // The rows that ADD a record, in table order, each accepted now; what they wrote is
    // read back off the store.
    let adding = ["CreateWorkspaceApiKey", "CreateWorkspaceServiceAccount",
        "CreateWorkspaceServiceAccountToken", "UpdateWorkspaceAuthentication"];
    for mutation in mutations()
        .iter()
        .filter(|mutation| adding.contains(&mutation.operation))
    {
        let accepted = mutate(&emulator, mutation, &fixture).await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: {} must be accepted on a settled workspace, got {} with {:?}",
            mutation.operation, accepted.status, accepted.body
        );
    }
    let stored = stored_state(&emulator, &fixture.workspace_id);
    assert!(
        stored.contains(&"key minted role ADMIN".to_string()),
        "case {case:?}: the minted key must be stored, got {stored:?}"
    );
    assert!(
        stored.iter().any(|line| line.ends_with("minted ADMIN")),
        "case {case:?}: the minted service account must be stored, got {stored:?}"
    );
    assert!(
        stored.iter().any(|line| line.starts_with("token ")
            && line.ends_with("minted")),
        "case {case:?}: the minted token must be stored, got {stored:?}"
    );
    assert!(
        stored.contains(&"providers [\"SAML\"]".to_string()),
        "case {case:?}: the authentication update must be stored, got {stored:?}"
    );

    // And the rows that REMOVE one: each accepted now, and what they named is gone — the
    // account taking its own tokens with it.
    for mutation in mutations()
        .iter()
        .filter(|mutation| !adding.contains(&mutation.operation))
    {
        let accepted = mutate(&emulator, mutation, &fixture).await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: {} must be accepted on a settled workspace, got {} with {:?}",
            mutation.operation, accepted.status, accepted.body
        );
    }
    let stored = stored_state(&emulator, &fixture.workspace_id);
    assert!(
        !stored.iter().any(|line| line.contains("held")),
        "case {case:?}: every record the deletes named must be gone, got {stored:?}"
    );
    assert!(
        stored.iter().any(|line| line.ends_with("minted ADMIN")),
        "case {case:?}: the deletes must reach only what they named, got {stored:?}"
    );
}
