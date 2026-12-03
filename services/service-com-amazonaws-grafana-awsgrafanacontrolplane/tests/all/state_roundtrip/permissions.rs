// SPDX-License-Identifier: CC0-1.0

//! Amazon Managed Grafana workspace PERMISSIONS, end to end over HTTP.
//!
//! RULE: a workspace holds, for each IAM Identity Center identity (a `User`: an `SsoId`
//! plus the `UserType` saying "whether this is a single user or a group"), the ONE Grafana
//! role that identity has in it — `UpdatePermissions` applies the batch's instructions in
//! order, `ADD` making the named role the one each identity holds and `REVOKE` taking away
//! only the role it names, and `ListPermissions` reports exactly those stored records as
//! `PermissionEntry` values, restricted to the identities the request asks about
//! (`userType`, `userId`, `groupId`) and cut into pages of at most `maxResults`, resumable
//! from the `nextToken` it issued; a request against a workspace that does not exist is
//! refused with the modelled `ResourceNotFoundException` (404) and a request whose
//! parameters the operation cannot honour with the modelled `ValidationException` (400).
//!
//! The rows differ along what the rule generalises over: the role (every `Role` value), the
//! identity kind (both `UserType` values), the form and size of the id (both published
//! `SsoId` length bounds and one past the maximum, a bare UUID and the directory-prefixed
//! form), the action (`ADD`, `REVOKE`, a repeat, a revoke of a role not held), the filter
//! (each member alone, in combination, and contradictory), and the page size.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. It is the write-then-read contract the parent module states, driven
//! through the two operations that own these records.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, PermissionHolder, PERMISSION_PAGE_LIMIT, PERMISSION_QUOTA, SSO_GROUP, SSO_USER,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The endpoint host every request here names; its first label is the route key this
/// service claims.
const HOST: &str = "grafana.us-east-1.amazonaws.com";

/// Every value of `Role`, the shape `UpdateInstruction$role` and `PermissionEntry$role`
/// target. Source: `smithy_query(query="shape", shape="Role")` — `values: ["ADMIN",
/// "EDITOR", "VIEWER"]`. Written out here so a role the model admits but the handler drops
/// fails this suite.
const EVERY_ROLE: [&str; 3] = ["ADMIN", "EDITOR", "VIEWER"];

/// Every value of `UserType` ("specifies whether this is a single user or a group").
/// Source: `smithy_query(query="shape", shape="UserType")` — `values: ["SSO_USER",
/// "SSO_GROUP"]`.
const EVERY_USER_TYPE: [&str; 2] = [SSO_USER, SSO_GROUP];

/// `SsoId`'s published bounds. Source: `smithy_query(query="shape", shape="SsoId")` —
/// `length: {min: 1, max: 47}`. The model constrains the id by LENGTH only; the pattern
/// `User$id`'s documentation quotes (an optional ten-character directory prefix before a
/// UUID) is prose, so both forms are exercised as data rather than enforced.
const ID_MIN_LEN: usize = 1;
const ID_MAX_LEN: usize = 47;

/// How long a case that waits for a workspace's accepted deletion to fall due keeps
/// looking before giving up. Generous: it bounds a condition this suite polls for, never
/// the speed of the host.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long each look in such a poll loop waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The `(userType, id, role)` triples one case expects a listing to report, borrowed from
/// the case's own identities.
type Expected<'a> = Vec<(&'a str, &'a str, &'a str)>;

/// The emulator under test: the router a client talks to, beside the one shared engine its
/// handlers write through, so a case can read the stored records back as persisted.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These cases exercise the service, not SigV4: the requests carry no signature.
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

    /// The `(userType, id, role)` triples a `ListPermissions` answer reports, in the order
    /// it reported them.
    fn entries(&self) -> Vec<(String, String, String)> {
        self.body["permissions"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["user"]["type"].as_str().unwrap_or_default().to_string(),
                            entry["user"]["id"].as_str().unwrap_or_default().to_string(),
                            entry["role"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn next_token(&self) -> Option<String> {
        self.body["nextToken"].as_str().map(str::to_string)
    }
}

async fn call(emulator: &Emulator, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = body
        .map(|document| serde_json::to_vec(&document).expect("serialize the request body"))
        .unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{HOST}{path}"))
        .header("host", HOST);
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
                "{method} {path} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A workspace to hold permissions.
async fn workspace(emulator: &Emulator) -> String {
    let created = call(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "SERVICE_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    created.body["workspace"]["id"]
        .as_str()
        .expect("CreateWorkspace answers an id")
        .to_string()
}

/// Look again at the workspace `id` until `DescribeWorkspace` reports `status`, or the
/// deadline passes: the wait for a state the clock owes it, with nothing asserted about how
/// long it took.
///
/// A workspace whose create is still in flight refuses a further change with
/// `ConflictException`, so a case that goes on to change one waits for the status it rests
/// in first — exactly as a client driving a change right after a create has to.
async fn await_status(emulator: &Emulator, id: &str, status: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = call(emulator, "GET", &format!("/workspaces/{id}"), None).await;
        if described.body["workspace"]["status"].as_str() == Some(status) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One `UpdateInstruction`: `action` on `role` for each `(userType, id)` in `users`.
fn instruction(action: &str, role: &str, users: &[(&str, &str)]) -> Value {
    json!({
        "action": action,
        "role": role,
        "users": users
            .iter()
            .map(|(user_type, id)| json!({"id": id, "type": user_type}))
            .collect::<Vec<Value>>(),
    })
}

async fn update(emulator: &Emulator, workspace_id: &str, batch: Vec<Value>) -> Answer {
    call(
        emulator,
        "PATCH",
        &format!("/workspaces/{workspace_id}/permissions"),
        Some(json!({"updateInstructionBatch": batch})),
    )
    .await
}

async fn list(emulator: &Emulator, workspace_id: &str, query: &str) -> Answer {
    call(
        emulator,
        "GET",
        &format!("/workspaces/{workspace_id}/permissions{query}"),
        None,
    )
    .await
}

/// The permission records the shared store holds for `workspace_id`, as persisted.
fn stored(emulator: &Emulator, workspace_id: &str) -> BTreeMap<PermissionHolder, String> {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let store = state.lock();
    store
        .workspaces
        .get(workspace_id)
        .map(|workspace| workspace.permissions.clone())
        .unwrap_or_default()
}

/// The role the store holds for one identity of a workspace, if any.
fn held_role(emulator: &Emulator, workspace_id: &str, user_type: &str, id: &str) -> Option<String> {
    stored(emulator, workspace_id)
        .get(&PermissionHolder {
            user_type: user_type.to_string(),
            id: id.to_string(),
        })
        .cloned()
}

/// Every entry of a workspace, walked one page of `page_size` at a time under `filter`.
///
/// Returns the pages, so a case can assert both the whole listing and the shape of each
/// page it was cut into.
async fn walk(
    emulator: &Emulator,
    workspace_id: &str,
    filter: &str,
    page_size: usize,
) -> Vec<Vec<(String, String, String)>> {
    let mut pages = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut query = format!("?maxResults={page_size}{filter}");
        if let Some(token) = &token {
            query.push_str(&format!("&nextToken={token}"));
        }
        let answer = list(emulator, workspace_id, &query).await;
        assert_eq!(
            answer.status, 200,
            "page size {page_size}, filter {filter:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        pages.push(answer.entries());
        token = answer.next_token();
        if token.is_none() {
            return pages;
        }
        assert!(
            pages.len() <= 1 + PERMISSION_QUOTA,
            "page size {page_size}: the listing never ended, {} pages so far",
            pages.len()
        );
    }
}

/// RULE: an `ADD` makes the named role the one the identity holds, and the listing reports
/// exactly the stored records.
///
/// The rows differ along the role (every `Role` value), the identity kind (both `UserType`
/// values) and the form and size of the id (a bare UUID, the directory-prefixed form at the
/// maximum length, the minimum length, a non-UUID label).
#[tokio::test]
async fn an_added_role_is_what_the_listing_reports() {
    let shortest = "a".repeat(ID_MIN_LEN);
    let longest = format!("0123456789-{}", "f".repeat(ID_MAX_LEN - 11));
    assert_eq!(
        longest.len(),
        ID_MAX_LEN,
        "the longest row must sit on the published maximum, got {longest:?}"
    );

    // (case, userType, id, role)
    let rows: [(&str, &str, &str, &str); 6] = [
        ("a user by bare UUID, ADMIN", SSO_USER, "4cf4c9e0-1a2b-4c3d-8e9f-0a1b2c3d4e5f", "ADMIN"),
        ("a group by bare UUID, EDITOR", SSO_GROUP, "7bd3a1c2-9f8e-4d7c-b6a5-123456789abc", "EDITOR"),
        ("a user at the maximum id length, VIEWER", SSO_USER, &longest, "VIEWER"),
        ("a group at the minimum id length, ADMIN", SSO_GROUP, &shortest, "ADMIN"),
        ("a user whose id is a label, EDITOR", SSO_USER, "platform-oncall", "EDITOR"),
        ("a group whose id is a label, VIEWER", SSO_GROUP, "finance-readers", "VIEWER"),
    ];

    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;

    for (case, user_type, id, role) in rows {
        let applied = update(
            &emulator,
            &workspace_id,
            vec![instruction("ADD", role, &[(user_type, id)])],
        )
        .await;
        assert_eq!(
            applied.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            applied.status, applied.body
        );
        assert_eq!(
            applied.body["errors"],
            json!([]),
            "case {case:?}: an applied batch reports no error, got {:?}",
            applied.body
        );
        assert_eq!(
            held_role(&emulator, &workspace_id, user_type, id).as_deref(),
            Some(role),
            "case {case:?}: the store must hold the added role, got {:?}",
            stored(&emulator, &workspace_id)
        );
    }

    // Read back through the reporting operation: every row, exactly once, with its role.
    let listed = list(&emulator, &workspace_id, "").await;
    assert_eq!(
        listed.status, 200,
        "the listing must be served, got {} with {:?}",
        listed.status, listed.body
    );
    let entries = listed.entries();
    assert_eq!(
        entries.len(),
        rows.len(),
        "the listing reports one entry per identity, got {entries:?}"
    );
    for (case, user_type, id, role) in rows {
        assert!(
            entries.contains(&(user_type.to_string(), id.to_string(), role.to_string())),
            "case {case:?}: expected ({user_type}, {id}, {role}) in the listing, got {entries:?}"
        );
    }
    assert_eq!(
        listed.next_token(),
        None,
        "a listing that reported every entry carries no nextToken, got {:?}",
        listed.body
    );
}

/// RULE: an identity holds ONE role, so adding a second role to it moves it rather than
/// adding an entry — whichever instruction the batch applied last decides.
#[tokio::test]
async fn an_identity_holds_the_role_added_last() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;
    let id = "9a8b7c6d-5e4f-4a3b-2c1d-0e9f8a7b6c5d";

    // Every ordered pair of distinct roles, each applied as two calls and then as one
    // batch, so the rule holds across calls and within a batch alike.
    for first in EVERY_ROLE {
        for second in EVERY_ROLE {
            for user_type in EVERY_USER_TYPE {
                let case = format!("{user_type}: {first} then {second}");
                for batched in [false, true] {
                    if batched {
                        let applied = update(
                            &emulator,
                            &workspace_id,
                            vec![
                                instruction("ADD", first, &[(user_type, id)]),
                                instruction("ADD", second, &[(user_type, id)]),
                            ],
                        )
                        .await;
                        assert_eq!(
                            applied.status, 200,
                            "case {case:?} (one batch): expected HTTP 200, got {} with {:?}",
                            applied.status, applied.body
                        );
                    } else {
                        for role in [first, second] {
                            let applied = update(
                                &emulator,
                                &workspace_id,
                                vec![instruction("ADD", role, &[(user_type, id)])],
                            )
                            .await;
                            assert_eq!(
                                applied.status, 200,
                                "case {case:?} (two calls): expected HTTP 200, got {} with {:?}",
                                applied.status, applied.body
                            );
                        }
                    }

                    let entries = list(&emulator, &workspace_id, "").await.entries();
                    assert_eq!(
                        entries,
                        vec![(user_type.to_string(), id.to_string(), second.to_string())],
                        "case {case:?} (batched {batched}): one identity holds one role, the \
                         one added last"
                    );
                }
                // Leave the workspace empty for the next row.
                let revoked = update(
                    &emulator,
                    &workspace_id,
                    vec![instruction("REVOKE", second, &[(user_type, id)])],
                )
                .await;
                assert_eq!(
                    revoked.status, 200,
                    "case {case:?}: the revoke that resets the row must be served, got {} with \
                     {:?}",
                    revoked.status, revoked.body
                );
                assert!(
                    stored(&emulator, &workspace_id).is_empty(),
                    "case {case:?}: the reset must leave no record, got {:?}",
                    stored(&emulator, &workspace_id)
                );
            }
        }
    }
}

/// RULE: a `REVOKE` takes away only the role it NAMES — an identity holding another role
/// keeps it, and revoking a role nobody holds changes nothing and is not an error.
#[tokio::test]
async fn a_revoke_takes_away_only_the_role_it_names() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;
    let user = "0123456789-abcdef01-2345-6789-abcd-ef0123456789";
    let group = "fedcba98-7654-3210-fedc-ba9876543210";

    // (case, the role held before, the role revoked, the role held afterwards)
    let rows: [(&str, &str, &str, Option<&str>); 5] = [
        ("the role it holds", "ADMIN", "ADMIN", None),
        ("a role it does not hold", "ADMIN", "EDITOR", Some("ADMIN")),
        ("another role it does not hold", "EDITOR", "VIEWER", Some("EDITOR")),
        ("the role it holds, as VIEWER", "VIEWER", "VIEWER", None),
        ("a role it does not hold, as VIEWER", "VIEWER", "ADMIN", Some("VIEWER")),
    ];

    for (case, held, revoked_role, left) in rows {
        for (user_type, id) in [(SSO_USER, user), (SSO_GROUP, group)] {
            let granted = update(
                &emulator,
                &workspace_id,
                vec![instruction("ADD", held, &[(user_type, id)])],
            )
            .await;
            assert_eq!(
                granted.status, 200,
                "case {case:?} ({user_type}): the grant this row needs must be served, got {} \
                 with {:?}",
                granted.status, granted.body
            );

            let answer = update(
                &emulator,
                &workspace_id,
                vec![instruction("REVOKE", revoked_role, &[(user_type, id)])],
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} ({user_type}): expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.body["errors"],
                json!([]),
                "case {case:?} ({user_type}): a revoke of a role not held is not an error, got \
                 {:?}",
                answer.body
            );
            assert_eq!(
                held_role(&emulator, &workspace_id, user_type, id).as_deref(),
                left,
                "case {case:?} ({user_type}): expected {left:?} left, got {:?}",
                stored(&emulator, &workspace_id)
            );
            let listed = list(&emulator, &workspace_id, "").await.entries();
            assert_eq!(
                listed.len(),
                usize::from(left.is_some()),
                "case {case:?} ({user_type}): the listing reports what the store holds, got \
                 {listed:?}"
            );

            // Leave nothing behind for the next row.
            if let Some(role) = left {
                update(
                    &emulator,
                    &workspace_id,
                    vec![instruction("REVOKE", role, &[(user_type, id)])],
                )
                .await;
            }
        }
    }

    // An identity nobody ever granted a role to: a revoke changes nothing, and an empty
    // batch is served too ("UpdateInstructionBatch" is `@length(min: 0, max: 20)`).
    for (case, batch) in [
        (
            "a revoke for an identity with no role",
            vec![instruction("REVOKE", "ADMIN", &[(SSO_USER, "no-such-identity")])],
        ),
        ("an empty batch", Vec::new()),
    ] {
        let answer = update(&emulator, &workspace_id, batch).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            stored(&emulator, &workspace_id).is_empty(),
            "case {case:?}: nothing may be stored, got {:?}",
            stored(&emulator, &workspace_id)
        );
    }
}

/// RULE: the listing is restricted to the identities the request asks about — `userType`
/// keeps that kind of identity, `userId` the one user and `groupId` the one group — and a
/// request that names both a `userId` and a `groupId` is refused.
#[tokio::test]
async fn a_listing_reports_only_the_identities_the_request_asks_for() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;
    let first_user = "11111111-2222-3333-4444-555555555555";
    let second_user = "66666666-7777-8888-9999-aaaaaaaaaaaa";
    let first_group = "bbbbbbbb-cccc-dddd-eeee-ffffffffffff";
    let second_group = "0123456789-98765432-1111-2222-3333-444444444444";

    let seeded = update(
        &emulator,
        &workspace_id,
        vec![
            instruction("ADD", "ADMIN", &[(SSO_USER, first_user)]),
            instruction("ADD", "EDITOR", &[(SSO_USER, second_user)]),
            instruction("ADD", "VIEWER", &[(SSO_GROUP, first_group)]),
            instruction("ADD", "ADMIN", &[(SSO_GROUP, second_group)]),
        ],
    )
    .await;
    assert_eq!(
        seeded.status, 200,
        "the seed batch must be served, got {} with {:?}",
        seeded.status, seeded.body
    );

    // (case, the query, the (userType, id, role) triples it must report)
    let rows: Vec<(&str, String, Expected<'_>)> = vec![
        (
            "no filter: every user and group",
            String::new(),
            vec![
                (SSO_USER, first_user, "ADMIN"),
                (SSO_USER, second_user, "EDITOR"),
                (SSO_GROUP, first_group, "VIEWER"),
                (SSO_GROUP, second_group, "ADMIN"),
            ],
        ),
        (
            "userType=SSO_USER: only users",
            format!("?userType={SSO_USER}"),
            vec![
                (SSO_USER, first_user, "ADMIN"),
                (SSO_USER, second_user, "EDITOR"),
            ],
        ),
        (
            "userType=SSO_GROUP: only groups",
            format!("?userType={SSO_GROUP}"),
            vec![
                (SSO_GROUP, first_group, "VIEWER"),
                (SSO_GROUP, second_group, "ADMIN"),
            ],
        ),
        (
            "userId: only that user",
            format!("?userId={second_user}"),
            vec![(SSO_USER, second_user, "EDITOR")],
        ),
        (
            "groupId: only that group",
            format!("?groupId={first_group}"),
            vec![(SSO_GROUP, first_group, "VIEWER")],
        ),
        (
            "userId with the matching userType",
            format!("?userId={first_user}&userType={SSO_USER}"),
            vec![(SSO_USER, first_user, "ADMIN")],
        ),
        (
            "userId with the other userType: nothing matches both",
            format!("?userId={first_user}&userType={SSO_GROUP}"),
            Vec::new(),
        ),
        (
            "userId naming a group's id: a userId limits users",
            format!("?userId={first_group}"),
            Vec::new(),
        ),
        (
            "groupId naming a user's id: a groupId limits groups",
            format!("?groupId={first_user}"),
            Vec::new(),
        ),
        (
            "an id nobody holds",
            "?userId=00000000-0000-0000-0000-000000000000".to_string(),
            Vec::new(),
        ),
    ];

    for (case, query, expected) in &rows {
        let answer = list(&emulator, &workspace_id, query).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let reported = answer.entries();
        assert_eq!(
            reported.len(),
            expected.len(),
            "case {case:?}: expected {} entries, got {reported:?}",
            expected.len()
        );
        for (user_type, id, role) in expected {
            assert!(
                reported.contains(&(
                    (*user_type).to_string(),
                    (*id).to_string(),
                    (*role).to_string()
                )),
                "case {case:?}: expected ({user_type}, {id}, {role}), got {reported:?}"
            );
        }
    }

    // "If you do this, you can specify only one userId or one groupId."
    let refused = list(
        &emulator,
        &workspace_id,
        &format!("?userId={first_user}&groupId={first_group}"),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "a request naming both a userId and a groupId is refused, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "expected ValidationException, got {:?}",
        refused.body
    );

    // A report changes nothing a later caller sees: the store, and a second identical
    // listing, are what they were.
    let before = stored(&emulator, &workspace_id);
    let first = list(&emulator, &workspace_id, "").await.entries();
    let again = list(&emulator, &workspace_id, "").await.entries();
    assert_eq!(first, again, "two identical listings must agree");
    assert_eq!(
        before,
        stored(&emulator, &workspace_id),
        "a listing must not change the stored records"
    );
}

/// RULE: `userId` and `groupId` are read out of the request URI, so a value outside
/// `SsoId`'s published length is refused with the modelled `ValidationException` — the
/// code this service keeps for a member it reads off the URI rather than out of a body.
///
/// The rows cover each of the two members, at both published bounds and one character past
/// the maximum. Source for the bounds: `smithy_query(query="shape", shape="SsoId")` —
/// `length: {min: 1, max: 47}`.
#[tokio::test]
async fn an_identity_filter_outside_the_published_length_is_refused() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;

    for member in ["userId", "groupId"] {
        // (case, how long the value is, expected status)
        let rows: [(&str, usize, u16); 3] = [
            ("the minimum length", ID_MIN_LEN, 200),
            ("the maximum length", ID_MAX_LEN, 200),
            ("one character past the maximum", ID_MAX_LEN + 1, 400),
        ];
        for (case, length, status) in rows {
            let value = "a".repeat(length);
            let answer = list(&emulator, &workspace_id, &format!("?{member}={value}")).await;
            assert_eq!(
                answer.status, status,
                "case {case:?} ({member} of {length} characters): expected HTTP {status}, got \
                 {} with {:?}",
                answer.status, answer.body
            );
            if status == 400 {
                assert_eq!(
                    answer.error_code(),
                    "ValidationException",
                    "case {case:?} ({member}): a URI-bound member keeps the modelled code, got \
                     {:?}",
                    answer.body
                );
            } else {
                assert!(
                    answer.entries().is_empty(),
                    "case {case:?} ({member}): no identity holds that id, got {:?}",
                    answer.body
                );
            }
        }
    }
}

/// RULE: a listing is cut into pages of at most `maxResults` and resumed from the
/// `nextToken` it issued, so a walk reports every entry the filter admits exactly once;
/// a `maxResults` outside the modelled range and a `nextToken` the operation never issued
/// are refused.
#[tokio::test]
async fn a_listing_pages_through_every_entry_once() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;

    // Seven identities, four users and three groups, so a page boundary falls inside each
    // kind as well as between them.
    let users: Vec<String> = (0..4)
        .map(|index| format!("{index:08x}-1111-2222-3333-44444444444{index}"))
        .collect();
    let groups: Vec<String> = (0..3)
        .map(|index| format!("group-{index}-aaaa-bbbb-cccc-dddddddddddd"))
        .collect();
    let mut batch = Vec::new();
    for (index, id) in users.iter().enumerate() {
        batch.push(instruction(
            "ADD",
            EVERY_ROLE[index % EVERY_ROLE.len()],
            &[(SSO_USER, id.as_str())],
        ));
    }
    for (index, id) in groups.iter().enumerate() {
        batch.push(instruction(
            "ADD",
            EVERY_ROLE[index % EVERY_ROLE.len()],
            &[(SSO_GROUP, id.as_str())],
        ));
    }
    let total = users.len() + groups.len();
    let seeded = update(&emulator, &workspace_id, batch).await;
    assert_eq!(
        seeded.status, 200,
        "the seed batch must be served, got {} with {:?}",
        seeded.status, seeded.body
    );

    let whole = list(&emulator, &workspace_id, "").await.entries();
    assert_eq!(
        whole.len(),
        total,
        "the unpaged listing reports every entry, got {whole:?}"
    );

    // (case, the query the walk appends, the userType it keeps, how many entries it admits)
    let filters: [(&str, &str, Option<&str>, usize); 3] = [
        ("no filter", "", None, 7),
        ("only users", "&userType=SSO_USER", Some(SSO_USER), 4),
        ("only groups", "&userType=SSO_GROUP", Some(SSO_GROUP), 3),
    ];
    for (case, filter, kept, admitted) in filters {
        for page_size in [1usize, 2, 3, admitted, admitted + 1, 100] {
            let pages = walk(&emulator, &workspace_id, filter, page_size).await;
            let walked: Vec<(String, String, String)> =
                pages.iter().flat_map(|page| page.clone()).collect();
            assert_eq!(
                walked.len(),
                admitted,
                "case {case:?} at maxResults={page_size}: expected {admitted} entries over \
                 {} pages, got {walked:?}",
                pages.len()
            );
            for page in pages.iter().take(pages.len().saturating_sub(1)) {
                assert_eq!(
                    page.len(),
                    page_size.min(admitted),
                    "case {case:?} at maxResults={page_size}: a page before the last is full, \
                     got {page:?}"
                );
            }
            let mut sorted = walked.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(
                sorted.len(),
                walked.len(),
                "case {case:?} at maxResults={page_size}: no entry may be reported twice, got \
                 {walked:?}"
            );
            let mut whole_under_filter: Vec<(String, String, String)> = whole
                .iter()
                .filter(|(user_type, _, _)| kept.is_none_or(|kind| kind == user_type))
                .cloned()
                .collect();
            whole_under_filter.sort();
            assert_eq!(
                sorted, whole_under_filter,
                "case {case:?} at maxResults={page_size}: a walk reports exactly what one page \
                 of everything does"
            );
        }
    }

    // `maxResults` is modelled `@range(min: 1, max: 100)`: both bounds are served and one
    // past each is refused before the handler runs.
    assert_eq!(
        PERMISSION_PAGE_LIMIT, 100,
        "the page limit is the modelled maximum of maxResults"
    );
    for (case, max_results, status) in [
        ("one below the minimum", 0, 400),
        ("the minimum", 1, 200),
        ("the maximum", PERMISSION_PAGE_LIMIT, 200),
        ("one past the maximum", PERMISSION_PAGE_LIMIT + 1, 400),
    ] {
        let answer = list(&emulator, &workspace_id, &format!("?maxResults={max_results}")).await;
        assert_eq!(
            answer.status, status,
            "case {case:?} (maxResults={max_results}): expected HTTP {status}, got {} with {:?}",
            answer.status, answer.body
        );
    }

    // A `nextToken` is "a token you received from a previous ListPermissions operation",
    // so one this operation never issued is refused rather than served as a first page.
    for (case, token) in [
        ("a token of another listing's form", "1"),
        ("a token naming no user type", "SSO_ADMIN-1234"),
        ("a token with no id", "SSO_USER-"),
        ("an opaque string", "not-a-token"),
    ] {
        let answer = list(&emulator, &workspace_id, &format!("?nextToken={token}")).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400 for nextToken {token:?}, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            answer.body
        );
    }

    // A token whose identity lost its role meanwhile still resumes the listing: the page
    // starts at the first identity at or after it.
    let cut = list(&emulator, &workspace_id, "?maxResults=1").await;
    let token = cut
        .next_token()
        .expect("a one-entry page of seven leaves a token");
    let dropped = PermissionHolder::from_token(&token).expect("the token names an identity");
    let revoked_role = held_role(&emulator, &workspace_id, &dropped.user_type, &dropped.id)
        .expect("the token names an identity that holds a role");
    let removed = update(
        &emulator,
        &workspace_id,
        vec![instruction(
            "REVOKE",
            &revoked_role,
            &[(dropped.user_type.as_str(), dropped.id.as_str())],
        )],
    )
    .await;
    assert_eq!(
        removed.status, 200,
        "the revoke this case needs must be served, got {} with {:?}",
        removed.status, removed.body
    );
    let resumed = list(&emulator, &workspace_id, &format!("?nextToken={token}")).await;
    assert_eq!(
        resumed.status, 200,
        "a token whose identity lost its role still resumes, got {} with {:?}",
        resumed.status, resumed.body
    );
    assert_eq!(
        resumed.entries().len(),
        total - 2,
        "the resumed page reports the entries after the one the first page served, got {:?}",
        resumed.entries()
    );
}

/// RULE: permissions belong to the workspace that holds them — another workspace's records
/// are untouched, and a `workspaceId` naming no workspace (never created, or released by a
/// delete) is refused with the modelled `ResourceNotFoundException` by both operations.
#[tokio::test]
async fn permissions_belong_to_the_workspace_that_holds_them() {
    let emulator = emulator();
    let first = workspace(&emulator).await;
    let second = workspace(&emulator).await;
    let deleted = workspace(&emulator).await;
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

    for (workspace_id, role) in [(&first, "ADMIN"), (&deleted, "EDITOR")] {
        let applied = update(
            &emulator,
            workspace_id,
            vec![instruction("ADD", role, &[(SSO_USER, id)])],
        )
        .await;
        assert_eq!(
            applied.status, 200,
            "the grant this case needs must be served, got {} with {:?}",
            applied.status, applied.body
        );
    }
    assert_eq!(
        held_role(&emulator, &first, SSO_USER, id).as_deref(),
        Some("ADMIN"),
        "the first workspace holds its own record"
    );
    assert!(
        list(&emulator, &second, "").await.entries().is_empty(),
        "a grant on one workspace reaches no other, got {:?}",
        stored(&emulator, &second)
    );

    await_status(&emulator, &deleted, "ACTIVE").await;
    let accepted = call(&emulator, "DELETE", &format!("/workspaces/{deleted}"), None).await;
    assert_eq!(
        accepted.status, 202,
        "DeleteWorkspace must accept the delete this case needs, got {} with {:?}",
        accepted.status, accepted.body
    );
    // The delete is ACCEPTED, not finished: the workspace is released once the removal the
    // clock owes it falls due. Look again until its id names nothing, rather than waiting
    // a fixed time.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let answer = list(&emulator, &deleted, "").await;
        if answer.status == 404 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the accepted delete never released the workspace: last answer {} with {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // (case, the workspaceId, expected status, expected wire error code)
    let rows: [(&str, &str, u16, &str); 5] = [
        ("an id no workspace carries", "g-0123456789", 404, "ResourceNotFoundException"),
        ("the id of a deleted workspace", &deleted, 404, "ResourceNotFoundException"),
        // `WorkspaceId` is `@pattern("^g-[0-9a-f]{10}$")`, so these name no workspace at
        // all and are refused at the boundary.
        ("an id with no g- prefix", "0123456789ab", 400, "ValidationException"),
        ("an id that is too short", "g-0123456", 400, "ValidationException"),
        ("an id carrying non-hex digits", "g-0123456xyz", 400, "ValidationException"),
    ];
    for (case, workspace_id, status, code) in rows {
        let listed = list(&emulator, workspace_id, "").await;
        assert_eq!(
            listed.status, status,
            "case {case:?}: ListPermissions expected HTTP {status}, got {} with {:?}",
            listed.status, listed.body
        );
        assert_eq!(
            listed.error_code(),
            code,
            "case {case:?}: ListPermissions expected {code}, got {:?}",
            listed.body
        );

        let applied = update(
            &emulator,
            workspace_id,
            vec![instruction("ADD", "ADMIN", &[(SSO_USER, id)])],
        )
        .await;
        assert_eq!(
            applied.status, status,
            "case {case:?}: UpdatePermissions expected HTTP {status}, got {} with {:?}",
            applied.status, applied.body
        );
        assert_eq!(
            applied.error_code(),
            code,
            "case {case:?}: UpdatePermissions expected {code}, got {:?}",
            applied.body
        );
    }

    // No refused call may have reached another workspace.
    assert_eq!(
        held_role(&emulator, &first, SSO_USER, id).as_deref(),
        Some("ADMIN"),
        "the first workspace's record is untouched, got {:?}",
        stored(&emulator, &first)
    );
    assert!(
        stored(&emulator, &second).is_empty(),
        "the second workspace holds nothing, got {:?}",
        stored(&emulator, &second)
    );
}

/// RULE: the store is bounded — past the quota a batch is refused with the modelled
/// `ValidationException` and stores NOTHING, rather than growing without end.
#[tokio::test]
async fn a_workspace_holds_a_bounded_number_of_permissions() {
    let emulator = emulator();
    let workspace_id = workspace(&emulator).await;

    // `UpdateInstructionBatch` is `@length(max: 20)` and `UserList` is unbounded, so the
    // quota is filled with instructions that each carry a share of the identities.
    let instructions = 20usize;
    let per_instruction = PERMISSION_QUOTA / instructions;
    assert_eq!(
        instructions * per_instruction,
        PERMISSION_QUOTA,
        "the quota must divide into the batch's instructions"
    );
    let ids: Vec<String> = (0..PERMISSION_QUOTA)
        .map(|index| format!("{index:08x}-0000-0000-0000-000000000000"))
        .collect();
    let batch: Vec<Value> = ids
        .chunks(per_instruction)
        .enumerate()
        .map(|(index, chunk)| {
            let users: Vec<(&str, &str)> = chunk
                .iter()
                .map(|id| (SSO_USER, id.as_str()))
                .collect();
            instruction("ADD", EVERY_ROLE[index % EVERY_ROLE.len()], &users)
        })
        .collect();
    let filled = update(&emulator, &workspace_id, batch).await;
    assert_eq!(
        filled.status, 200,
        "a batch that fills the quota exactly is served, got {} with {:?}",
        filled.status, filled.body
    );
    assert_eq!(
        stored(&emulator, &workspace_id).len(),
        PERMISSION_QUOTA,
        "the store holds every identity the batch named"
    );

    let refused = update(
        &emulator,
        &workspace_id,
        vec![instruction(
            "ADD",
            "ADMIN",
            &[(SSO_GROUP, "one-too-many-0000-0000-0000-000000000000")],
        )],
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "a batch past the quota is refused, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "expected ValidationException, got {:?}",
        refused.body
    );
    assert_eq!(
        stored(&emulator, &workspace_id).len(),
        PERMISSION_QUOTA,
        "the refused batch stores nothing"
    );

    // The bound is per workspace, so another workspace still accepts a grant.
    let other = workspace(&emulator).await;
    let elsewhere = update(
        &emulator,
        &other,
        vec![instruction(
            "ADD",
            "ADMIN",
            &[(SSO_GROUP, "one-too-many-0000-0000-0000-000000000000")],
        )],
    )
    .await;
    assert_eq!(
        elsewhere.status, 200,
        "the bound is per workspace, got {} with {:?}",
        elsewhere.status, elsewhere.body
    );
}
