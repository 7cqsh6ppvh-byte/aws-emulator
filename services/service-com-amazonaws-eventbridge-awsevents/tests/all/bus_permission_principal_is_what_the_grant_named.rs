// SPDX-License-Identifier: CC0-1.0

//! What a grant's own members put into the `Principal` element of the statement this
//! service installs on an event bus, end to end over the wire (`awsJson1_1`, `POST /`
//! with `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`.
//!
//! The RULE asserted here: a statement this service ASSEMBLES from a grant's own members
//! states the value the request supplied as the principal, byte for byte — it is never
//! rewritten into another spelling of the same account. `PutPermission$Principal` is
//! "The 12-digit Amazon Web Services account ID that you are permitting to put events to
//! your default event bus. Specify \"*\" to permit any account", with
//! `@length(min: 1, max: 12)` and `@pattern ^(\d{12}|\*)$`
//! (`smithy_query(query="shape",shape="Principal")`), so the member can only ever carry a
//! bare 12-digit account id or the wildcard — a bare id stays bare under the `AWS`
//! principal type, and the wildcard stays the bare string the policy language writes
//! "every principal" as.
//!
//! The rows span what the rule generalises over — which account id the grant names (digits
//! all the same, leading zeros, the smallest and largest id the pattern admits, this
//! emulator's own account, another account), and the wildcard both bare and carrying the
//! organization condition the documentation presents — and the same rule is then asserted
//! as a FIXED POINT: the document a client reads back and submits again whole installs the
//! same bytes, which is what lets a reconciler compare `Statement[].Principal.AWS` with
//! the account id it granted.

use serde_json::{json, Value};

use crate::api_destination_update::{emulator, events};

/// The one action an event bus's resource policy grants
/// (`smithy_query(query="doc",shape="PutPermissionRequest",member="Action")`).
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// The only value of `Principal` that is not a 12-digit account id, per its modelled
/// pattern `^(\d{12}|\*)$`.
const WILDCARD: &str = "*";

/// The text no statement assembled from a grant's members may carry: an account id is not
/// expanded into an IAM ARN of any kind.
const IAM_ARN_PREFIX: &str = "arn:aws:iam:";

/// One grant row: the `Principal` the request carries, and the element the installed
/// statement must report for it.
struct Row {
    case: &'static str,
    sid: &'static str,
    principal: String,
    condition: Option<Value>,
    expected: Value,
}

fn rows() -> Vec<Row> {
    // A named account: the statement states exactly what the request named.
    let named = |case: &'static str, sid: &'static str, principal: String| Row {
        case,
        sid,
        expected: json!({ "AWS": principal.clone() }),
        principal,
        condition: None,
    };
    vec![
        named(
            "an account other than this one",
            "Other",
            "111122223333".to_string(),
        ),
        named(
            "this emulator's own account",
            "Own",
            engine::emulator_account_id().to_string(),
        ),
        named(
            "an account id carrying leading zeros",
            "LeadingZeros",
            "000987654321".to_string(),
        ),
        named(
            "the smallest account id the pattern admits",
            "SmallestId",
            "000000000000".to_string(),
        ),
        named(
            "the largest account id the pattern admits",
            "LargestId",
            "999999999999".to_string(),
        ),
        Row {
            case: "every account there is, the wildcard",
            sid: "Everyone",
            principal: WILDCARD.to_string(),
            condition: None,
            expected: json!(WILDCARD),
        },
        Row {
            case: "every account of one organization, the wildcard with a condition",
            sid: "OneOrganization",
            principal: WILDCARD.to_string(),
            condition: Some(json!({
                "Type": "StringEquals",
                "Key": "aws:PrincipalOrgID",
                "Value": "o-9876543210",
            })),
            expected: json!(WILDCARD),
        },
    ]
}

/// A bus the account holds, created with no configuration at all.
async fn create_bus(router: &smithy_server_runtime::MultiServiceRouter, name: &str) {
    let (status, body) = events(router, "CreateEventBus", &json!({ "Name": name })).await;
    assert_eq!(status, 200, "CreateEventBus {name} answered {status} {body}");
}

/// Install one grant, which must be accepted.
async fn grant(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    bus: &str,
    sid: &str,
    principal: &str,
    condition: Option<&Value>,
) {
    let mut request = json!({
        "EventBusName": bus,
        "StatementId": sid,
        "Action": PUT_EVENTS_ACTION,
        "Principal": principal,
    });
    if let Some(condition) = condition {
        request["Condition"] = condition.clone();
    }
    let (status, body) = events(router, "PutPermission", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutPermission answered {status} {body}"
    );
}

/// The policy document `DescribeEventBus` reports for `bus`, as it reports it.
async fn policy_document(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    bus: &str,
) -> String {
    let (status, body) = events(router, "DescribeEventBus", &json!({ "Name": bus })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeEventBus answered {status} {body}"
    );
    body["Policy"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the granted bus reports no Policy: {body}"))
        .to_string()
}

/// The statements of the policy `DescribeEventBus` reports for `bus`.
async fn statements(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    bus: &str,
) -> Vec<Value> {
    let text = policy_document(router, case, bus).await;
    let parsed: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("case {case:?}: the Policy is not JSON ({error}): {text}"));
    parsed["Statement"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the Policy carries no Statement: {text}"))
        .clone()
}

/// RULE: the installed statement's `Principal` is the value the grant named.
#[tokio::test]
async fn a_grants_statement_states_the_principal_the_request_named() {
    let router = emulator();
    let bus = "grant-principal";
    create_bus(&router, bus).await;

    for row in rows() {
        grant(
            &router,
            row.case,
            bus,
            row.sid,
            &row.principal,
            row.condition.as_ref(),
        )
        .await;

        let document = policy_document(&router, row.case, bus).await;
        let held = statements(&router, row.case, bus).await;
        let statement = held
            .iter()
            .find(|statement| statement["Sid"] == json!(row.sid))
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: no statement {:?} among {held:?}",
                    row.case, row.sid
                )
            });
        assert_eq!(
            statement["Principal"], row.expected,
            "case {:?}: expected Principal {}, got {statement}",
            row.case, row.expected
        );
        // No account the grants named is rewritten into an IAM ARN — not the row's own,
        // and not an earlier row's either, so one grant never rewrites another.
        assert!(
            !document.contains(IAM_ARN_PREFIX),
            "case {:?}: expected no IAM ARN in the reported policy, got {document}",
            row.case
        );
    }

    // Every row's statement is still installed, each under its own id and each still
    // stating the principal its own grant named.
    let held = statements(&router, "every grant installed", bus).await;
    assert_eq!(
        held.len(),
        rows().len(),
        "expected one statement per grant, got {held:?}"
    );
    for row in rows() {
        let statement = held
            .iter()
            .find(|statement| statement["Sid"] == json!(row.sid))
            .unwrap_or_else(|| panic!("case {:?}: statement {:?} is gone", row.case, row.sid));
        assert_eq!(
            statement["Principal"], row.expected,
            "case {:?}: expected Principal {} after every grant, got {statement}",
            row.case, row.expected
        );
    }
}

/// RULE, as a fixed point: a reconciler that reads the policy back finds the account id it
/// granted, and submitting the document it read back whole installs the same bytes.
#[tokio::test]
async fn the_granted_account_id_is_what_a_reader_finds_and_can_put_back() {
    let router = emulator();
    let bus = "grant-principal-round-trip";
    create_bus(&router, bus).await;

    for (case, principal) in [
        ("an account other than this one", "210987654321"),
        ("this emulator's own account", engine::emulator_account_id()),
        ("an account id carrying leading zeros", "000123456789"),
    ] {
        let sid = "RoundTrip";
        grant(&router, case, bus, sid, principal, None).await;

        // What a reconciler compares: the set of account ids the policy names.
        let granted: Vec<Value> = statements(&router, case, bus)
            .await
            .iter()
            .map(|statement| statement["Principal"]["AWS"].clone())
            .collect();
        assert_eq!(
            granted,
            vec![json!(principal)],
            "case {case:?}: expected the granted account id among the policy's principals, \
             got {granted:?}"
        );

        // The document a client READ, submitted back whole: the statement it carries is
        // the one it read, so the re-put stores the same bytes and a policy diff reports
        // no drift.
        let document = policy_document(&router, case, bus).await;
        let (status, body) = events(
            &router,
            "PutPermission",
            &json!({ "EventBusName": bus, "Policy": document.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: re-putting the reported document answered {status} {body}"
        );
        let again = policy_document(&router, case, bus).await;
        assert_eq!(
            again, document,
            "case {case:?}: expected the re-put document to be stored as it was read, got \
             {again}"
        );

        // Leave the bus as it was found, so the next row's grant is the only statement.
        let (status, body) = events(
            &router,
            "RemovePermission",
            &json!({ "EventBusName": bus, "StatementId": sid }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: RemovePermission answered {status} {body}"
        );
    }
}
