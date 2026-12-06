// SPDX-License-Identifier: CC0-1.0

//! WHICH WAY a workspace's `permissionType` may travel through `UpdateWorkspace`, end to
//! end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: `permissionType` is the member to "use if you want to change a
//! workspace from `SERVICE_MANAGED` to `CUSTOMER_MANAGED`", and its own documentation
//! closes by naming the one move it may NOT be used for — "Do not use this to convert a
//! `CUSTOMER_MANAGED` workspace to `SERVICE_MANAGED`", which "you can convert ... using
//! the Amazon Managed Grafana console"
//! (`smithy_query(query="doc",shape="UpdateWorkspaceRequest",member="permissionType")`).
//! The permission type therefore travels ONE WAY through this API: a request that asks a
//! workspace already `CUSTOMER_MANAGED` to become `SERVICE_MANAGED` is refused with 400
//! `ValidationException` naming the member at fault, and writes nothing — so no read ever
//! reports a conversion the API does not serve. Every other combination of the member is
//! untouched: the conversion the member exists for, the type a record already carries
//! re-stated, and an update that names the member at all.
//!
//! The tables span what the rule generalises over: the direction asked for (both
//! conversions and both no-ops), where the deciding stored value came from (the create and
//! an earlier update), what else the stored record holds (the workspace role, no role, an
//! Organizations role name), and which other members the request carries (none, a
//! description, a name, a workspace role, the account access type with the organizational
//! units it needs).
//!
//! It is a CHILD module of `workspace_refusal_messages` rather than a suite of its own
//! because the rule is the third condition stated by the same member's documentation as the
//! two that suite already covers, and it shares that suite's `emulator`, `update`,
//! `describe` and `Answer`, so a refusal is read the same way here as there.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::{
    active_workspace, at, customer_managed_create, customer_managed_without_role_create, describe,
    emulator, service_managed_create, service_managed_with_role_create, update, workspace_of,
    Answer, ACTIVE, CLOCK_DEADLINE, CREATED_ROLE, CUSTOMER_MANAGED, FIELD_VALIDATION_FAILED,
    ORGANIZATION_ROLE, POLL_INTERVAL, SERVICE_MANAGED, UPDATED_ROLE,
};

/// The modelled refusal of a member value, and the status its `@httpError` publishes.
const VALIDATION_EXCEPTION: &str = "ValidationException";
const VALIDATION_STATUS: u16 = 400;

/// The member whose documented direction is under test, as the wire spells it.
const MEMBER: &str = "permissionType";

/// An organizational unit id, for the request that carries `ORGANIZATION` account access:
/// `OrganizationalUnitList` holds plain strings.
const ORGANIZATIONAL_UNIT: &str = "ou-1234-abcdefgh";

/// Look again until the workspace reports `ACTIVE`, so a case that sends a SECOND change
/// is not answered as the conflict an in-flight one is. The loop waits for the CONDITION a
/// read reports, never for a span of time.
async fn settle(router: &MultiServiceRouter, id: &str, case: &str) {
    let deadline = Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(router, id).await;
        if described.body["workspace"]["status"].as_str() == Some(ACTIVE) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the workspace never reached {ACTIVE}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE, asserted on one refusal: 400 `ValidationException`, classified as a member
/// failure and naming the member at fault in both the message and `fieldList`, with the
/// two permission types the ruled-out move runs between stated.
fn assert_refuses_the_conversion(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, VALIDATION_STATUS,
        "case {case:?}: expected HTTP {VALIDATION_STATUS}, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.body["reason"].as_str().unwrap_or_default(),
        FIELD_VALIDATION_FAILED,
        "case {case:?}: expected reason {FIELD_VALIDATION_FAILED}, got {:?}",
        answer.body
    );
    let named: Vec<String> = answer.body["fieldList"]
        .as_array()
        .map(|fields| {
            fields
                .iter()
                .map(|field| field["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        named.iter().any(|name| name == MEMBER),
        "case {case:?}: the refusal must name {MEMBER} in its fieldList, got {named:?}"
    );
    assert!(
        answer.message().contains(MEMBER)
            && answer.message().contains(CUSTOMER_MANAGED)
            && answer.message().contains(SERVICE_MANAGED),
        "case {case:?}: the message must state the move {MEMBER} may not be used for, \
         between {CUSTOMER_MANAGED} and {SERVICE_MANAGED}, got {:?}",
        answer.message()
    );
}

/// A create of a customer-managed workspace carrying the Organizations role name only such
/// a workspace admits: the record whose other members the ruled-out move would also leave
/// behind.
fn customer_managed_with_organization_role_create() -> Value {
    json!({
        "accountAccessType": "CURRENT_ACCOUNT",
        "permissionType": CUSTOMER_MANAGED,
        "authenticationProviders": ["AWS_SSO"],
        "workspaceRoleArn": CREATED_ROLE,
        "organizationRoleName": ORGANIZATION_ROLE,
    })
}

/// The updates that ask for the move the member documents as unavailable here: the stored
/// record they are sent against, and the request.
fn updates_asking_for_the_ruled_out_move() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "the move alone, on a workspace holding the role a customer-managed one needs",
            customer_managed_create(),
            json!({"permissionType": SERVICE_MANAGED}),
        ),
        (
            "the move on a customer-managed workspace holding no role",
            customer_managed_without_role_create(),
            json!({"permissionType": SERVICE_MANAGED}),
        ),
        (
            "the move on a customer-managed workspace carrying an Organizations role name",
            customer_managed_with_organization_role_create(),
            json!({"permissionType": SERVICE_MANAGED}),
        ),
        (
            "the move beside a member no condition mentions",
            customer_managed_create(),
            json!({"permissionType": SERVICE_MANAGED, "workspaceDescription": "service managed"}),
        ),
        (
            "the move beside a new workspace role",
            customer_managed_create(),
            json!({"permissionType": SERVICE_MANAGED, "workspaceRoleArn": UPDATED_ROLE}),
        ),
        (
            "the move beside the account access type and the units that type needs",
            customer_managed_create(),
            json!({
                "permissionType": SERVICE_MANAGED,
                "accountAccessType": "ORGANIZATION",
                "workspaceOrganizationalUnits": [ORGANIZATIONAL_UNIT],
            }),
        ),
        (
            "the move beside a new name",
            customer_managed_create(),
            json!({"permissionType": SERVICE_MANAGED, "workspaceName": "converted-by-the-api"}),
        ),
    ]
}

/// THE RULE: an update asking a customer-managed workspace to become service managed is
/// refused, whatever else it carries and whatever else the record holds, and the stored
/// record is left exactly as it was.
#[tokio::test]
async fn update_workspace_refuses_the_conversion_the_member_documents_as_console_only() {
    let router = emulator();
    for (case, created_with, patch) in updates_asking_for_the_ruled_out_move() {
        let id = active_workspace(&router, created_with).await;
        let before = workspace_of(&describe(&router, &id).await);

        let refused = update(&router, &id, patch).await;
        assert_refuses_the_conversion(case, &refused);

        let after = workspace_of(&describe(&router, &id).await);
        assert_eq!(
            before, after,
            "case {case:?}: a refused update must leave the stored record untouched"
        );
        assert_eq!(
            at(&after, "/permissionType"),
            json!(CUSTOMER_MANAGED),
            "case {case:?}: the stored record must still be {CUSTOMER_MANAGED}, got {:?}",
            at(&after, "/permissionType")
        );
    }
}

/// One accepted case: its name, the create the stored record comes from, the update sent,
/// and the (JSON pointer, value) pairs `DescribeWorkspace` must report afterwards.
type AcceptedCase = (&'static str, Value, Value, Vec<(&'static str, Value)>);

/// The updates the rule leaves alone: the conversion the member exists for, the type a
/// record already carries re-stated, and an update that names the member not at all.
fn updates_the_rule_leaves_alone() -> Vec<AcceptedCase> {
    vec![
        (
            "the conversion the member is for, satisfied by the role the create stored",
            service_managed_with_role_create(),
            json!({"permissionType": CUSTOMER_MANAGED}),
            vec![
                ("/permissionType", json!(CUSTOMER_MANAGED)),
                ("/workspaceRoleArn", json!(CREATED_ROLE)),
            ],
        ),
        (
            "the conversion the member is for, beside other members",
            service_managed_create(),
            json!({
                "permissionType": CUSTOMER_MANAGED,
                "workspaceRoleArn": UPDATED_ROLE,
                "workspaceName": "converted-by-the-api",
            }),
            vec![
                ("/permissionType", json!(CUSTOMER_MANAGED)),
                ("/workspaceRoleArn", json!(UPDATED_ROLE)),
                ("/name", json!("converted-by-the-api")),
            ],
        ),
        (
            "the service-managed type re-stated on a workspace that already carries it",
            service_managed_create(),
            json!({"permissionType": SERVICE_MANAGED}),
            vec![
                ("/permissionType", json!(SERVICE_MANAGED)),
                ("/workspaceRoleArn", Value::Null),
            ],
        ),
        (
            "the customer-managed type re-stated on a workspace that already carries it",
            customer_managed_create(),
            json!({"permissionType": CUSTOMER_MANAGED}),
            vec![
                ("/permissionType", json!(CUSTOMER_MANAGED)),
                ("/workspaceRoleArn", json!(CREATED_ROLE)),
            ],
        ),
        (
            "an update of a customer-managed workspace that names no permission type",
            customer_managed_create(),
            json!({"workspaceDescription": "the member is not carried"}),
            vec![
                ("/permissionType", json!(CUSTOMER_MANAGED)),
                ("/description", json!("the member is not carried")),
            ],
        ),
    ]
}

/// THE RULE from the other side: only the one documented move is refused, so every other
/// use of the member is accepted and persisted — which is what shows the refusal comes from
/// the direction asked for and not from the member being rejected outright.
#[tokio::test]
async fn update_workspace_accepts_every_other_use_of_the_permission_type() {
    let router = emulator();
    for (case, created_with, patch, expected) in updates_the_rule_leaves_alone() {
        let id = active_workspace(&router, created_with).await;

        let accepted = update(&router, &id, patch).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: expected HTTP 202, got {} with {:?}",
            accepted.status, accepted.body
        );

        let answered = workspace_of(&accepted);
        let stored = workspace_of(&describe(&router, &id).await);
        for (pointer, value) in expected {
            assert_eq!(
                at(&stored, pointer),
                value,
                "case {case:?}: {pointer} expected {value:?}, got {:?}",
                at(&stored, pointer)
            );
            assert_eq!(
                at(&answered, pointer),
                value,
                "case {case:?}: UpdateWorkspace's own answer must match the stored record \
                 at {pointer}, got {:?}",
                at(&answered, pointer)
            );
        }
    }
}

/// THE RULE on the value an EARLIER UPDATE stored: the direction is judged against what the
/// record carries now, so a workspace the API itself converted to customer managed cannot
/// be converted back either — the member travels one way however the record got there.
#[tokio::test]
async fn a_workspace_an_update_made_customer_managed_cannot_be_converted_back() {
    let case = "the deciding value comes from an earlier update";
    let router = emulator();
    let id = active_workspace(&router, service_managed_create()).await;

    // The conversion the member exists for, through the API.
    let converted = update(
        &router,
        &id,
        json!({"permissionType": CUSTOMER_MANAGED, "workspaceRoleArn": UPDATED_ROLE}),
    )
    .await;
    assert_eq!(
        converted.status, 202,
        "case {case:?}: the conversion the member is for must be accepted, got {} with {:?}",
        converted.status, converted.body
    );
    settle(&router, &id, case).await;

    let before = workspace_of(&describe(&router, &id).await);
    assert_eq!(
        at(&before, "/permissionType"),
        json!(CUSTOMER_MANAGED),
        "case {case:?}: the accepted conversion must be persisted, got {:?}",
        at(&before, "/permissionType")
    );

    let refused = update(&router, &id, json!({"permissionType": SERVICE_MANAGED})).await;
    assert_refuses_the_conversion(case, &refused);

    let after = workspace_of(&describe(&router, &id).await);
    assert_eq!(
        before, after,
        "case {case:?}: a refused update must leave the stored record untouched"
    );
}
