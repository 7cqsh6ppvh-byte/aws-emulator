// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of the NETWORK SCOPE slice of this service — `CreateNetworkScope`,
//! `GetNetworkScope`, `ListNetworkScopes`, `UpdateNetworkScope`, `DeleteNetworkScope` and the
//! three principal operations — driven over HTTP through the real router (the harness lives
//! in `crate::global_network_lifecycle`).
//!
//! The rule under test: a network scope is one stored record of the ACCOUNT, and everything
//! any of these operations answers is computed from that record, from the principals stored
//! against it and from the clock. A create mints the id and the ARN, stores the name, the
//! access mode and the Regions the request carried, and answers the scope `PENDING`; the
//! clock then owes it `AVAILABLE`, or `FAILED` with the reason where the prerequisite its
//! access mode stands on was missing. An update writes a name at once and leaves a Region
//! change `UPDATING` until the transition the clock owes falls due, and a member supplied with
//! the value the scope already carries changes nothing. A delete answers `DELETING`, the clock
//! owes `DELETED`, and both states are still read back and listed. A principal is admitted
//! `ASSOCIATING` and becomes `ASSOCIATED` — or `FAILED`, with the reason, for an account the
//! access mode keeps out — always carrying the Regions of its scope; a disassociation leaves
//! it `DISASSOCIATING` and the clock then removes it, after which no listing or request
//! reaches it. A request addressed at a scope or a principal this account does not hold is a
//! 404, one addressed at a scope in the wrong state a 409, and a value no scope can carry a
//! 400 naming the member.
//!
//! The tables below span that class: scopes differing in access mode, in how many Regions
//! they cover, in whether they carry tags and in whether the prerequisite of their access
//! mode is in place; updates differing in which members they supply and in whether each
//! changes anything; principals differing in whether the access mode admits them; and
//! refusals differing in which reference, value or state is at fault.
//!
//! Nothing here reaches into `crate::state`: every scope and principal is read back through
//! an operation.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::global_network_lifecycle::{error_code, expected_arn, is_minted_id, Emulator};
use crate::resource_tagging::{list_tags, tag};

/// The id prefix and ARN resource type of a network scope.
const NETWORK_SCOPE: &str = "network-scope";

/// The values `NetworkScopeAccessMode` enumerates (`smithy_query
/// shape=NetworkScopeAccessMode`).
const ACCOUNTS: &str = "ACCOUNTS";
/// See [`ACCOUNTS`].
const ORGANIZATIONS: &str = "ORGANIZATIONS";

/// The values of `NetworkScopeState` this slice reports (`smithy_query
/// shape=NetworkScopeState`).
const PENDING: &str = "PENDING";
/// See [`PENDING`].
const AVAILABLE: &str = "AVAILABLE";
/// See [`PENDING`].
const UPDATING: &str = "UPDATING";
/// See [`PENDING`].
const DELETING: &str = "DELETING";
/// See [`PENDING`].
const DELETED: &str = "DELETED";
/// See [`PENDING`].
const FAILED: &str = "FAILED";

/// The values of `NetworkScopePrincipalState` this slice reports (`smithy_query
/// shape=NetworkScopePrincipalState`).
const ASSOCIATING: &str = "ASSOCIATING";
/// See [`ASSOCIATING`].
const ASSOCIATED: &str = "ASSOCIATED";
/// See [`ASSOCIATING`].
const DISASSOCIATING: &str = "DISASSOCIATING";

/// Regions of the published catalog this emulator knows AWS to have, which is what a network
/// scope's Regions are judged against.
const REGIONS: [&str; 3] = ["us-west-2", "eu-central-1", "ap-south-1"];

/// Two AWS account ids that are not this emulator's own: 12 digits, the form a `Principal` of
/// a network scope takes ("the 12-digit ID of the AWS account to associate with the network
/// scope", `smithy_query query="doc" shape="AssociateNetworkScopePrincipalRequest"
/// member="Principal"`).
const OTHER_ACCOUNT: &str = "210987654321";
/// See [`OTHER_ACCOUNT`].
const THIRD_ACCOUNT: &str = "309876543210";

/// How long a wait for a transition the clock owes may take before the suite gives up, and
/// how long it waits between looks.
///
/// Every wait here is on a CONDITION — a stored record reaching the state the clock owes it —
/// so the suite looks again until that state holds rather than sleeping for a span: the
/// deadline is generous, so a loaded or a faster host changes nothing about what is asserted.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// Look again until `holds` answers true, or [`DEADLINE`] passes.
async fn poll_until<Look, Held>(what: &str, mut holds: Look)
where
    Look: FnMut() -> Held,
    Held: Future<Output = bool>,
{
    let started = Instant::now();
    loop {
        if holds().await {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {what:?}: the condition did not hold within {DEADLINE:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `CreateNetworkScope` with the request body `body`.
async fn create(emulator: &Emulator, body: Value) -> (u16, Value) {
    emulator.post("/network-scopes", body).await
}

/// `CreateNetworkScope` of a scope named `name` covering `regions` under `access_mode`,
/// asserting it was accepted, and answering the `NetworkScope` it reports.
async fn create_ok(
    emulator: &Emulator,
    case: &str,
    name: &str,
    access_mode: &str,
    regions: &[&str],
) -> Value {
    let (status, body) = create(
        emulator,
        json!({
            "Name": name,
            "AccessMode": access_mode,
            "NetworkScopeRegions": regions,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateNetworkScope expected 200, got {status} with {body}"
    );
    body["NetworkScope"].clone()
}

/// The id of a scope a create or a read answered.
fn scope_id(case: &str, scope: &Value) -> String {
    scope["NetworkScopeId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NetworkScopeId in {scope}"))
        .to_string()
}

/// `GetNetworkScope` of `id`.
async fn get(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.get(&format!("/network-scopes/{id}")).await
}

/// `GetNetworkScope` of `id`, asserting it was answered, and returning the `NetworkScope`.
async fn read(emulator: &Emulator, case: &str, id: &str) -> Value {
    let (status, body) = get(emulator, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetNetworkScope({id}) expected 200, got {status} with {body}"
    );
    body["NetworkScope"].clone()
}

/// The state `GetNetworkScope` reports for `id` right now, or `None` where the scope is no
/// longer found at all.
async fn state_of(emulator: &Emulator, id: &str) -> Option<String> {
    let (status, body) = get(emulator, id).await;
    (status == 200)
        .then(|| body["NetworkScope"]["State"].as_str().map(str::to_string))
        .flatten()
}

/// Look until `GetNetworkScope` reports `id` in `state`.
async fn poll_state(emulator: &Emulator, case: &str, id: &str, state: &str) {
    poll_until(case, || async {
        state_of(emulator, id).await.as_deref() == Some(state)
    })
    .await;
}

/// `UpdateNetworkScope` of `id` with the request body `body`.
async fn update(emulator: &Emulator, id: &str, body: Value) -> (u16, Value) {
    emulator
        .patch(&format!("/network-scopes/{id}"), body)
        .await
}

/// `DeleteNetworkScope` of `id`.
async fn delete(emulator: &Emulator, id: &str) -> (u16, Value) {
    emulator.delete(&format!("/network-scopes/{id}")).await
}

/// `ListNetworkScopes`, with an optional query string.
async fn list(emulator: &Emulator, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        "/network-scopes".to_string()
    } else {
        format!("/network-scopes?{query}")
    };
    emulator.get(&uri).await
}

/// The `NetworkScopes` of a listing page, asserting the call was answered.
async fn listed(emulator: &Emulator, case: &str, query: &str) -> Vec<Value> {
    let (status, body) = list(emulator, query).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListNetworkScopes expected 200, got {status} with {body}"
    );
    body["NetworkScopes"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NetworkScopes array in {body}"))
        .clone()
}

/// The summary a listing carries for `id`, or `None` where the listing does not carry it.
async fn summary_of(emulator: &Emulator, case: &str, id: &str) -> Option<Value> {
    listed(emulator, case, "")
        .await
        .into_iter()
        .find(|summary| summary["NetworkScopeId"] == json!(id))
}

/// `AssociateNetworkScopePrincipal` of `principal` with `id`.
async fn associate(emulator: &Emulator, id: &str, principal: &str) -> (u16, Value) {
    emulator
        .post(
            &format!("/network-scopes/{id}/principals"),
            json!({ "Principal": principal }),
        )
        .await
}

/// `DisassociateNetworkScopePrincipal` of `principal` from `id`.
async fn disassociate(emulator: &Emulator, id: &str, principal: &str) -> (u16, Value) {
    emulator
        .delete(&format!("/network-scopes/{id}/principals/{principal}"))
        .await
}

/// `ListNetworkScopePrincipals` of `id`, with an optional query string.
async fn list_principals(emulator: &Emulator, id: &str, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        format!("/network-scopes/{id}/principals")
    } else {
        format!("/network-scopes/{id}/principals?{query}")
    };
    emulator.get(&uri).await
}

/// The `NetworkScopePrincipals` a listing of `id` reports, asserting the call was answered.
async fn principals_of(emulator: &Emulator, case: &str, id: &str, query: &str) -> Vec<Value> {
    let (status, body) = list_principals(emulator, id, query).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListNetworkScopePrincipals expected 200, got {status} with {body}"
    );
    body["NetworkScopePrincipals"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a NetworkScopePrincipals array in {body}")
        })
        .clone()
}

/// The principal a listing of `id` carries for the account `principal`, or `None` where the
/// listing no longer carries it.
async fn principal_of(
    emulator: &Emulator,
    case: &str,
    id: &str,
    principal: &str,
) -> Option<Value> {
    principals_of(emulator, case, id, "")
        .await
        .into_iter()
        .find(|held| held["Principal"] == json!(principal))
}

/// Enable Network Manager trusted access in the account's organization, which is the
/// prerequisite an `ORGANIZATIONS` network scope stands on, and answer the accounts the
/// organization then covers.
async fn enable_organization_access(emulator: &Emulator) {
    let (status, body) = emulator
        .post("/organizations/service-access", json!({ "Action": "ENABLE" }))
        .await;
    assert_eq!(
        status, 200,
        "StartOrganizationServiceAccessUpdate(ENABLE) expected 200, got {status} with {body}"
    );
}

/// Disable it again.
async fn disable_organization_access(emulator: &Emulator) {
    let (status, body) = emulator
        .post(
            "/organizations/service-access",
            json!({ "Action": "DISABLE" }),
        )
        .await;
    assert_eq!(
        status, 200,
        "StartOrganizationServiceAccessUpdate(DISABLE) expected 200, got {status} with {body}"
    );
}

/// One row of the create table: the case, the name, the access mode and the Regions it asks
/// for, and whether the prerequisite of that access mode is in place when it is created.
struct Creation {
    case: &'static str,
    name: &'static str,
    access_mode: &'static str,
    regions: &'static [&'static str],
    prerequisite_met: bool,
}

/// Every network scope a create mints is reported from its own stored record, and the clock
/// owes it the state its access mode's prerequisite decides.
#[tokio::test]
async fn a_created_network_scope_is_reported_from_its_stored_record() {
    let rows = [
        Creation {
            case: "one Region, ACCOUNTS, which stands on no prerequisite",
            name: "west only",
            access_mode: ACCOUNTS,
            regions: &[REGIONS[0]],
            prerequisite_met: true,
        },
        Creation {
            case: "three Regions, ACCOUNTS",
            name: "every Region . _ : / + = @ -",
            access_mode: ACCOUNTS,
            regions: &REGIONS,
            prerequisite_met: true,
        },
        Creation {
            case: "ORGANIZATIONS with trusted access enabled",
            name: "the organization",
            access_mode: ORGANIZATIONS,
            regions: &[REGIONS[1], REGIONS[2]],
            prerequisite_met: true,
        },
        Creation {
            case: "ORGANIZATIONS with trusted access missing",
            name: "the organization, blocked",
            access_mode: ORGANIZATIONS,
            regions: &[REGIONS[0]],
            prerequisite_met: false,
        },
    ];

    for row in rows {
        let emulator = Emulator::new();
        if row.prerequisite_met {
            enable_organization_access(&emulator).await;
        }
        let created = create_ok(
            &emulator,
            row.case,
            row.name,
            row.access_mode,
            row.regions,
        )
        .await;
        let id = scope_id(row.case, &created);

        assert!(
            is_minted_id(&id, NETWORK_SCOPE),
            "case {:?}: expected a minted network scope id, got {id:?}",
            row.case
        );
        assert_eq!(
            created["NetworkScopeArn"],
            json!(expected_arn(NETWORK_SCOPE, &id)),
            "case {:?}: expected the ARN of the minted scope, got {created}",
            row.case
        );
        assert_eq!(
            created["State"],
            json!(PENDING),
            "case {:?}: a create answers the scope PENDING, got {created}",
            row.case
        );
        assert_eq!(
            created["Name"],
            json!(row.name),
            "case {:?}: expected the name the create carried, got {created}",
            row.case
        );
        assert_eq!(
            created["AccessMode"],
            json!(row.access_mode),
            "case {:?}: expected the access mode the create carried, got {created}",
            row.case
        );
        assert_eq!(
            created["NetworkScopeRegions"],
            json!(row.regions),
            "case {:?}: expected the Regions the create carried, in order, got {created}",
            row.case
        );
        assert!(
            created["CreatedAt"].is_number(),
            "case {:?}: expected a CreatedAt timestamp, got {created}",
            row.case
        );

        // The transition the clock owes: AVAILABLE where nothing blocks the scope, and the
        // terminal FAILED with its reason where the prerequisite was missing.
        let settled = if row.prerequisite_met { AVAILABLE } else { FAILED };
        poll_state(&emulator, row.case, &id, settled).await;
        let scope = read(&emulator, row.case, &id).await;
        assert_eq!(
            scope["NetworkScopeRegions"],
            json!(row.regions),
            "case {:?}: a read reports the stored Regions, got {scope}",
            row.case
        );
        if row.prerequisite_met {
            assert!(
                scope["StateReason"].is_null(),
                "case {:?}: a scope nothing blocks carries no StateReason, got {scope}",
                row.case
            );
        } else {
            assert_eq!(
                scope["StateReason"]["Code"],
                json!("NETWORK_MANAGER_SERVICE_ACCESS_NOT_ENABLED"),
                "case {:?}: a FAILED scope names the prerequisite it waits on, got {scope}",
                row.case
            );
            assert!(
                scope["StateReason"]["Message"]
                    .as_str()
                    .is_some_and(|message| message.contains(&id)),
                "case {:?}: the reason describes the scope it is about, got {scope}",
                row.case
            );
        }

        // The listing reports the same scope, as the summary: every member of the read except
        // the Regions, which only a read carries.
        let summary = summary_of(&emulator, row.case, &id)
            .await
            .unwrap_or_else(|| panic!("case {:?}: expected {id} in the listing", row.case));
        for member in ["NetworkScopeArn", "Name", "AccessMode", "State", "CreatedAt"] {
            assert_eq!(
                summary[member], scope[member],
                "case {:?}: the listing and the read must agree on {member}, got {summary} \
                 and {scope}",
                row.case
            );
        }
        assert!(
            summary["NetworkScopeRegions"].is_null(),
            "case {:?}: a summary carries no Regions, got {summary}",
            row.case
        );
    }
}

/// A create's tags are stored on the scope and read back through `ListTagsForResource`, and a
/// retry under the same client token answers the scope the first call minted.
#[tokio::test]
async fn a_create_stores_its_tags_and_is_idempotent_under_its_client_token() {
    let emulator = Emulator::new();
    let request = json!({
        "Name": "tagged",
        "AccessMode": ACCOUNTS,
        "NetworkScopeRegions": [REGIONS[0]],
        "Tags": [tag("team", "networking"), tag("env", "test")],
        "ClientToken": "token-network-scope",
    });

    let (status, first) = create(&emulator, request.clone()).await;
    assert_eq!(
        status, 200,
        "the first create expected 200, got {status} with {first}"
    );
    let id = scope_id("tagged", &first["NetworkScope"]);

    let (status, again) = create(&emulator, request.clone()).await;
    assert_eq!(
        status, 200,
        "the retry under the same token expected 200, got {status} with {again}"
    );
    assert_eq!(
        scope_id("retry", &again["NetworkScope"]),
        id,
        "the retry answers the scope the first call minted, got {again}"
    );

    let (status, tags) = list_tags(&emulator, &expected_arn(NETWORK_SCOPE, &id)).await;
    assert_eq!(
        status, 200,
        "ListTagsForResource expected 200, got {status} with {tags}"
    );
    assert_eq!(
        tags,
        json!([tag("team", "networking"), tag("env", "test")]),
        "expected the tags the create carried, in the order it gave them, got {tags}"
    );

    // The same token asking for something else is the conflict every tokened operation of
    // this service answers, and mints nothing.
    let mut different = request;
    different["Name"] = json!("something else");
    let (status, refused) = create(&emulator, different).await;
    assert_eq!(
        status, 409,
        "the same token asking for another scope expected 409, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "expected ConflictException, got {refused}"
    );
    assert_eq!(
        listed(&emulator, "after the conflict", "").await.len(),
        1,
        "the conflict mints nothing: one scope is held"
    );
}

/// One row of the update table: what the update supplies, and whether that leaves the scope
/// `UPDATING` or `AVAILABLE` right away.
struct Change {
    case: &'static str,
    body: fn() -> Value,
    state: &'static str,
    name: &'static str,
    regions: &'static [&'static str],
}

/// An update writes the members it supplies: a name takes effect at once, a Region change is
/// owed a transition, and a member carrying what the scope already holds changes nothing.
#[tokio::test]
async fn an_update_writes_the_members_it_supplies() {
    let rows = [
        Change {
            case: "the name alone, which takes effect immediately",
            body: || json!({ "Name": "renamed" }),
            state: AVAILABLE,
            name: "renamed",
            regions: &[REGIONS[0], REGIONS[1]],
        },
        Change {
            case: "the Regions alone, which are applied asynchronously",
            body: || json!({ "NetworkScopeRegions": [REGIONS[2]] }),
            state: UPDATING,
            name: "scope under test",
            regions: &[REGIONS[2]],
        },
        Change {
            case: "both members at once",
            body: || json!({ "Name": "both", "NetworkScopeRegions": REGIONS }),
            state: UPDATING,
            name: "both",
            regions: &REGIONS,
        },
        Change {
            case: "the Regions the scope already covers, which is no change at all",
            body: || json!({ "NetworkScopeRegions": [REGIONS[0], REGIONS[1]] }),
            state: AVAILABLE,
            name: "scope under test",
            regions: &[REGIONS[0], REGIONS[1]],
        },
    ];

    for row in rows {
        let emulator = Emulator::new();
        let created = create_ok(
            &emulator,
            row.case,
            "scope under test",
            ACCOUNTS,
            &[REGIONS[0], REGIONS[1]],
        )
        .await;
        let id = scope_id(row.case, &created);
        poll_state(&emulator, row.case, &id, AVAILABLE).await;

        let (status, updated) = update(&emulator, &id, (row.body)()).await;
        assert_eq!(
            status, 200,
            "case {:?}: UpdateNetworkScope expected 200, got {status} with {updated}",
            row.case
        );
        assert_eq!(
            updated["NetworkScope"]["State"],
            json!(row.state),
            "case {:?}: expected the scope {} after the update, got {updated}",
            row.case,
            row.state
        );
        assert_eq!(
            updated["NetworkScope"]["Name"],
            json!(row.name),
            "case {:?}: expected the name {:?} after the update, got {updated}",
            row.case,
            row.name
        );
        assert_eq!(
            updated["NetworkScope"]["NetworkScopeRegions"],
            json!(row.regions),
            "case {:?}: expected the Regions {:?} after the update, got {updated}",
            row.case,
            row.regions
        );

        // Whatever the update asked for, the scope settles back to AVAILABLE and a read
        // reports exactly what was written.
        poll_state(&emulator, row.case, &id, AVAILABLE).await;
        let scope = read(&emulator, row.case, &id).await;
        assert_eq!(
            scope["Name"],
            json!(row.name),
            "case {:?}: a read reports the written name, got {scope}",
            row.case
        );
        assert_eq!(
            scope["NetworkScopeRegions"],
            json!(row.regions),
            "case {:?}: a read reports the written Regions, got {scope}",
            row.case
        );
        assert_eq!(
            scope["AccessMode"],
            json!(ACCOUNTS),
            "case {:?}: an update cannot change the access mode, got {scope}",
            row.case
        );
    }
}

/// A delete answers `DELETING`, the clock owes `DELETED`, both states are still read back and
/// listed, a repeat answers the scope unchanged, and the principals of the scope are gone.
#[tokio::test]
async fn a_delete_reports_deleting_and_keeps_the_scope_readable() {
    let emulator = Emulator::new();
    let created = create_ok(&emulator, "delete", "to delete", ACCOUNTS, &[REGIONS[0]]).await;
    let id = scope_id("delete", &created);
    poll_state(&emulator, "delete", &id, AVAILABLE).await;

    let (status, associated) = associate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 200,
        "AssociateNetworkScopePrincipal expected 200, got {status} with {associated}"
    );

    let (status, deleted) = delete(&emulator, &id).await;
    assert_eq!(
        status, 200,
        "DeleteNetworkScope expected 200, got {status} with {deleted}"
    );
    assert_eq!(
        deleted["NetworkScope"]["State"],
        json!(DELETING),
        "a delete answers the scope DELETING, got {deleted}"
    );

    // A repeat of the delete answers the scope as it stands and starts nothing over.
    let (status, again) = delete(&emulator, &id).await;
    assert_eq!(
        status, 200,
        "the repeated delete expected 200, got {status} with {again}"
    );
    assert!(
        [DELETING, DELETED].contains(
            &again["NetworkScope"]["State"]
                .as_str()
                .unwrap_or_default()
        ),
        "the repeated delete answers the scope being deleted, got {again}"
    );

    // The principals of the scope are addressed only through it, so none is left.
    assert_eq!(
        principals_of(&emulator, "after the delete", &id, "").await,
        Vec::<Value>::new(),
        "a deleted scope admits no principal"
    );

    poll_state(&emulator, "the delete settles", &id, DELETED).await;
    let summary = summary_of(&emulator, "after the delete", &id)
        .await
        .unwrap_or_else(|| panic!("a deleted scope is still listed for its retention"));
    assert_eq!(
        summary["State"],
        json!(DELETED),
        "the listing reports the deleted scope, got {summary}"
    );
}

/// One row of the principal table: the access mode of the scope, the account admitted, and
/// the state the clock then owes that principal.
struct Admission {
    case: &'static str,
    access_mode: &'static str,
    principal: String,
    settled: &'static str,
    reason: Option<&'static str>,
}

/// A principal is admitted `ASSOCIATING`, carries the Regions of its scope, and settles to the
/// state the scope's access mode decides.
#[tokio::test]
async fn a_principal_is_admitted_and_settles_as_the_access_mode_decides() {
    let rows = [
        Admission {
            case: "ACCOUNTS admits any account",
            access_mode: ACCOUNTS,
            principal: OTHER_ACCOUNT.to_string(),
            settled: ASSOCIATED,
            reason: None,
        },
        Admission {
            case: "ORGANIZATIONS admits a member account of the organization",
            access_mode: ORGANIZATIONS,
            principal: engine::emulator_account_id().to_string(),
            settled: ASSOCIATED,
            reason: None,
        },
        Admission {
            case: "ORGANIZATIONS keeps an account outside the organization out",
            access_mode: ORGANIZATIONS,
            principal: OTHER_ACCOUNT.to_string(),
            settled: "FAILED",
            reason: Some("NOT_IN_OWNER_ORGANIZATION"),
        },
    ];

    for row in rows {
        let emulator = Emulator::new();
        enable_organization_access(&emulator).await;
        let created = create_ok(
            &emulator,
            row.case,
            "principals",
            row.access_mode,
            &[REGIONS[0], REGIONS[1]],
        )
        .await;
        let id = scope_id(row.case, &created);
        poll_state(&emulator, row.case, &id, AVAILABLE).await;

        let (status, admitted) = associate(&emulator, &id, &row.principal).await;
        assert_eq!(
            status, 200,
            "case {:?}: AssociateNetworkScopePrincipal expected 200, got {status} with {admitted}",
            row.case
        );
        assert_eq!(
            admitted["State"],
            json!(ASSOCIATING),
            "case {:?}: an associate answers the principal ASSOCIATING, got {admitted}",
            row.case
        );
        assert_eq!(
            admitted["NetworkScopeId"],
            json!(id),
            "case {:?}: expected the scope the principal was admitted to, got {admitted}",
            row.case
        );
        assert_eq!(
            admitted["Principal"],
            json!(row.principal),
            "case {:?}: expected the account the request named, got {admitted}",
            row.case
        );
        assert_eq!(
            admitted["PrincipalRegions"],
            json!([REGIONS[0], REGIONS[1]]),
            "case {:?}: a principal always carries the Regions of its scope, got {admitted}",
            row.case
        );

        poll_until(row.case, || async {
            principal_of(&emulator, row.case, &id, &row.principal)
                .await
                .is_some_and(|held| held["State"] == json!(row.settled))
        })
        .await;
        let held = principal_of(&emulator, row.case, &id, &row.principal)
            .await
            .unwrap_or_else(|| panic!("case {:?}: expected the principal listed", row.case));
        assert_eq!(
            held["PrincipalRegions"],
            json!([REGIONS[0], REGIONS[1]]),
            "case {:?}: the listing reports the Regions of the scope, got {held}",
            row.case
        );
        match row.reason {
            None => assert!(
                held["StateReason"].is_null(),
                "case {:?}: a principal nothing blocks carries no reason, got {held}",
                row.case
            ),
            Some(code) => {
                assert_eq!(
                    held["StateReason"]["Code"],
                    json!(code),
                    "case {:?}: expected the reason the account is not covered, got {held}",
                    row.case
                );
                // A scope whose principal is covered nowhere says so itself, derived from the
                // principals it holds rather than from anything stored on the scope.
                let scope = read(&emulator, row.case, &id).await;
                assert_eq!(
                    scope["StateReason"]["Code"],
                    json!("PRINCIPALS_NOT_FULLY_COVERED"),
                    "case {:?}: the scope reports its uncovered principal, got {scope}",
                    row.case
                );
                assert_eq!(
                    scope["State"],
                    json!(AVAILABLE),
                    "case {:?}: such a scope stays usable, got {scope}",
                    row.case
                );
            }
        }
    }
}

/// A disassociation leaves the principal `DISASSOCIATING`, the clock then removes it, and the
/// account can be admitted again once it is gone.
#[tokio::test]
async fn a_disassociated_principal_is_removed_and_can_be_admitted_again() {
    let emulator = Emulator::new();
    let created = create_ok(&emulator, "removal", "principals", ACCOUNTS, &[REGIONS[0]]).await;
    let id = scope_id("removal", &created);
    poll_state(&emulator, "removal", &id, AVAILABLE).await;

    for principal in [OTHER_ACCOUNT, THIRD_ACCOUNT] {
        let (status, admitted) = associate(&emulator, &id, principal).await;
        assert_eq!(
            status, 200,
            "AssociateNetworkScopePrincipal({principal}) expected 200, got {status} \
             with {admitted}"
        );
    }
    // The listing is in account-id order, whichever order the accounts were admitted in, and
    // the selector narrows it to the accounts it names.
    let listed: Vec<Value> = principals_of(&emulator, "both admitted", &id, "")
        .await
        .iter()
        .map(|held| held["Principal"].clone())
        .collect();
    assert_eq!(
        listed,
        vec![json!(OTHER_ACCOUNT), json!(THIRD_ACCOUNT)],
        "expected both principals in account-id order, got {listed:?}"
    );
    let selected: Vec<Value> = principals_of(
        &emulator,
        "the selector",
        &id,
        &format!("principals={THIRD_ACCOUNT}"),
    )
    .await
    .iter()
    .map(|held| held["Principal"].clone())
    .collect();
    assert_eq!(
        selected,
        vec![json!(THIRD_ACCOUNT)],
        "the selector narrows the listing to the account it names, got {selected:?}"
    );

    let (status, removing) = disassociate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 200,
        "DisassociateNetworkScopePrincipal expected 200, got {status} with {removing}"
    );
    assert_eq!(
        removing["State"],
        json!(DISASSOCIATING),
        "a disassociate answers the principal DISASSOCIATING, got {removing}"
    );
    // The repeat while the removal is in flight answers it unchanged.
    let (status, again) = disassociate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 200,
        "the repeated disassociate expected 200, got {status} with {again}"
    );
    assert_eq!(
        again["State"],
        json!(DISASSOCIATING),
        "the repeat answers the principal unchanged, got {again}"
    );

    poll_until("the removal completes", || async {
        principal_of(&emulator, "the removal", &id, OTHER_ACCOUNT)
            .await
            .is_none()
    })
    .await;
    assert!(
        principal_of(&emulator, "the other account", &id, THIRD_ACCOUNT)
            .await
            .is_some(),
        "removing one principal leaves the others"
    );
    let (status, refused) = disassociate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 404,
        "a removed principal is no longer found, got {status} with {refused}"
    );

    // "To associate a principal again, disassociate it and wait until
    // ListNetworkScopePrincipals no longer returns it."
    let (status, readmitted) = associate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 200,
        "the removed account can be admitted again, got {status} with {readmitted}"
    );
    assert_eq!(
        readmitted["State"],
        json!(ASSOCIATING),
        "the fresh association starts over, got {readmitted}"
    );

    // Admitting and removing one account after another leaves the scope holding only the
    // principals a reader reports: a removed one is gone, so what the listing carries is what
    // the per-scope quota bounds however many cycles a caller runs.
    for index in 0..5 {
        let account = format!("4000000000{index:02}");
        let (status, admitted) = associate(&emulator, &id, &account).await;
        assert_eq!(
            status, 200,
            "AssociateNetworkScopePrincipal({account}) expected 200, got {status} \
             with {admitted}"
        );
        let (status, removing) = disassociate(&emulator, &id, &account).await;
        assert_eq!(
            status, 200,
            "DisassociateNetworkScopePrincipal({account}) expected 200, got {status} \
             with {removing}"
        );
        poll_until("the cycle's principal is removed", || async {
            principal_of(&emulator, "the cycle", &id, &account)
                .await
                .is_none()
        })
        .await;
    }
    let held: Vec<Value> = principals_of(&emulator, "after the cycles", &id, "")
        .await
        .iter()
        .map(|held| held["Principal"].clone())
        .collect();
    assert_eq!(
        held,
        vec![json!(OTHER_ACCOUNT), json!(THIRD_ACCOUNT)],
        "only the principals still admitted are held, got {held:?}"
    );
}

/// Every refusal of this slice: the state, the reference and the value each operation turns
/// down, and what it answers.
#[tokio::test]
async fn every_refusal_names_what_is_at_fault() {
    let emulator = Emulator::new();
    let created = create_ok(&emulator, "refusals", "refusals", ACCOUNTS, &[REGIONS[0]]).await;
    let id = scope_id("refusals", &created);
    let absent = "network-scope-0123456789abcdef0";

    // A scope still being created is in the wrong state for an update, a delete and an
    // associate: the concurrent-state refusal, answered while the create's own span is owed.
    for (case, (status, body)) in [
        (
            "update while PENDING",
            update(&emulator, &id, json!({ "Name": "too soon" })).await,
        ),
        ("delete while PENDING", delete(&emulator, &id).await),
        (
            "associate while PENDING",
            associate(&emulator, &id, OTHER_ACCOUNT).await,
        ),
    ] {
        assert_eq!(
            status, 409,
            "case {case:?}: expected 409 while the scope is {PENDING}, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {body}"
        );
    }

    poll_state(&emulator, "refusals", &id, AVAILABLE).await;

    // An id naming no scope is not found, whichever operation is addressed at it.
    for (case, (status, body)) in [
        ("get", get(&emulator, absent).await),
        (
            "update",
            update(&emulator, absent, json!({ "Name": "nothing" })).await,
        ),
        ("delete", delete(&emulator, absent).await),
        ("associate", associate(&emulator, absent, OTHER_ACCOUNT).await),
        (
            "disassociate",
            disassociate(&emulator, absent, OTHER_ACCOUNT).await,
        ),
        ("list principals", list_principals(&emulator, absent, "").await),
    ] {
        assert_eq!(
            status, 404,
            "case {case:?}: an unknown network scope is not found, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
    }

    // Every value no network scope can carry, each naming the member at fault.
    let refusals = [
        (
            "a Region that is no Region",
            create(
                &emulator,
                json!({
                    "Name": "bad region",
                    "AccessMode": ACCOUNTS,
                    "NetworkScopeRegions": ["middle-earth-1"],
                }),
            )
            .await,
            "networkScopeRegions",
        ),
        (
            "the same Region twice",
            create(
                &emulator,
                json!({
                    "Name": "repeated region",
                    "AccessMode": ACCOUNTS,
                    "NetworkScopeRegions": [REGIONS[0], REGIONS[0]],
                }),
            )
            .await,
            "networkScopeRegions",
        ),
        (
            "an update that asks for nothing",
            update(&emulator, &id, json!({})).await,
            "name",
        ),
        (
            "a Region no scope can cover, on an update",
            update(
                &emulator,
                &id,
                json!({ "NetworkScopeRegions": ["middle-earth-1"] }),
            )
            .await,
            "networkScopeRegions",
        ),
        (
            "a principal that is no account id",
            associate(&emulator, &id, "not-an-account").await,
            "principal",
        ),
        (
            "a page token this listing did not mint",
            list(&emulator, "nextToken=not-a-token").await,
            "NextToken",
        ),
        (
            "a page token this principal listing did not mint",
            list_principals(&emulator, &id, "nextToken=not-a-token").await,
            "NextToken",
        ),
    ];
    for (case, (status, body), member) in refusals {
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert!(
            body["Fields"]
                .as_array()
                .is_some_and(|fields| fields
                    .iter()
                    .any(|field| field["Name"] == json!(member))),
            "case {case:?}: expected the refusal to name {member}, got {body}"
        );
    }

    // An account the scope already admits cannot be admitted again in any state.
    let (status, admitted) = associate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 200,
        "AssociateNetworkScopePrincipal expected 200, got {status} with {admitted}"
    );
    let (status, refused) = associate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 409,
        "an account already admitted is a conflict, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ConflictException",
        "expected ConflictException, got {refused}"
    );
    // An account the scope never admitted is not found.
    let (status, refused) = disassociate(&emulator, &id, THIRD_ACCOUNT).await;
    assert_eq!(
        status, 404,
        "an account the scope does not admit is not found, got {status} with {refused}"
    );
}

/// A prerequisite that goes missing AFTER the scope was created leaves the scope usable with
/// the reason, and refuses the request that needs it with the same code in `ReasonCode`.
#[tokio::test]
async fn a_prerequisite_that_goes_missing_is_reported_and_refused_by_its_code() {
    const CODE: &str = "NETWORK_MANAGER_SERVICE_ACCESS_NOT_ENABLED";

    let emulator = Emulator::new();
    enable_organization_access(&emulator).await;
    let created = create_ok(
        &emulator,
        "the prerequisite",
        "organizations",
        ORGANIZATIONS,
        &[REGIONS[0]],
    )
    .await;
    let id = scope_id("the prerequisite", &created);
    poll_state(&emulator, "the prerequisite", &id, AVAILABLE).await;

    disable_organization_access(&emulator).await;

    // "A change that's blocked by a prerequisite that you must complete leaves the network
    // scope AVAILABLE with a StateReason."
    let scope = read(&emulator, "the prerequisite", &id).await;
    assert_eq!(
        scope["State"],
        json!(AVAILABLE),
        "a scope blocked by a prerequisite stays usable, got {scope}"
    );
    assert_eq!(
        scope["StateReason"]["Code"],
        json!(CODE),
        "expected the prerequisite that is missing now, got {scope}"
    );

    let (status, refused) = associate(&emulator, &id, OTHER_ACCOUNT).await;
    assert_eq!(
        status, 400,
        "the associate needs the prerequisite, got {status} with {refused}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "expected ValidationException, got {refused}"
    );
    assert_eq!(
        refused["ReasonCode"],
        json!(CODE),
        "the refusal carries the same code the state reason does, got {refused}"
    );

    // Completing the prerequisite again clears the reason and lets the associate through:
    // "for an AVAILABLE network scope, the reason clears after you resolve the cause".
    enable_organization_access(&emulator).await;
    let scope = read(&emulator, "resolved", &id).await;
    assert!(
        scope["StateReason"].is_null(),
        "the reason clears once the cause is resolved, got {scope}"
    );
    let (status, admitted) = associate(&emulator, &id, engine::emulator_account_id()).await;
    assert_eq!(
        status, 200,
        "the associate goes through once the prerequisite is met, got {status} with {admitted}"
    );
}

/// `ListNetworkScopes` pages over the scopes the account holds, in the one stable order the
/// store keeps them in, and a token resumes after the last scope of the page.
#[tokio::test]
async fn the_listing_pages_over_every_scope_in_one_stable_order() {
    let emulator = Emulator::new();
    let mut minted: Vec<String> = Vec::new();
    for (index, region) in REGIONS.iter().enumerate() {
        let created = create_ok(
            &emulator,
            "paging",
            &format!("scope {index}"),
            ACCOUNTS,
            &[region],
        )
        .await;
        minted.push(scope_id("paging", &created));
    }
    minted.sort();

    let (status, first) = list(&emulator, "maxResults=2").await;
    assert_eq!(
        status, 200,
        "ListNetworkScopes expected 200, got {status} with {first}"
    );
    let page: Vec<Value> = first["NetworkScopes"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a NetworkScopes array in {first}"))
        .iter()
        .map(|summary| summary["NetworkScopeId"].clone())
        .collect();
    assert_eq!(
        page,
        vec![json!(minted[0]), json!(minted[1])],
        "expected the first two scopes in id order, got {page:?}"
    );
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a NextToken in {first}"));

    let (status, second) = list(&emulator, &format!("nextToken={token}")).await;
    assert_eq!(
        status, 200,
        "the second page expected 200, got {status} with {second}"
    );
    let page: Vec<Value> = second["NetworkScopes"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a NetworkScopes array in {second}"))
        .iter()
        .map(|summary| summary["NetworkScopeId"].clone())
        .collect();
    assert_eq!(
        page,
        vec![json!(minted[2])],
        "expected the last scope on the second page, got {page:?}"
    );
    assert!(
        second["NextToken"].is_null(),
        "no token is due once every scope has been reported, got {second}"
    );
}
