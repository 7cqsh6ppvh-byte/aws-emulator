// SPDX-License-Identifier: CC0-1.0

//! The `Principal` element of a statement a permission grant installs on an event bus,
//! end to end over the wire (`awsJson1_1`, `POST /` with `X-Amz-Target:
//! AWSEvents.<Operation>`) through the real `MultiServiceRouter`.
//!
//! The RULE asserted here: in a resource-policy statement this service ASSEMBLES from a
//! grant's members, the value the request supplied as the principal is what the
//! `Principal` element states, in no other spelling of the same account — a named Amazon
//! Web Services account as the bare account id it was given as, under the `AWS` principal
//! type, while the wildcard, which names every principal there is, stays the bare string
//! the policy language writes it as. The rendering is a fixed point: a document a client
//! reads back and submits again whole stores the same bytes and a policy diff against the
//! account id the client granted reports no drift.
//!
//! The rows span the class rather than the one recorded case: the account id varies (an
//! account other than this one, this emulator's own, one carrying leading zeros, the
//! largest id the modelled pattern admits), the wildcard appears bare and with a
//! condition, and every row is read back through BOTH readers that report a bus policy
//! (`DescribeEventBus` and the `ListEventBuses` listing).

use serde_json::{json, Value};

use crate::api_destination_update::{emulator, events};

/// The region the shared call helper signs for, so the bus ARN a statement names can be
/// composed here rather than read from the implementation.
const REGION: &str = "us-west-2";

/// `Principal`'s modelled `@pattern ^(\d{12}|\*)$`, from
/// `smithy_query(query="shape", shape="Principal")`: the wildcard is the only value that
/// is not a 12-digit account id.
const WILDCARD: &str = "*";

/// The one action an event bus's resource policy grants.
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// This emulator's account id — the account every ARN it mints names.
fn account() -> &'static str {
    engine::emulator_account_id()
}

/// `arn:aws:events:<region>:<account>:event-bus/<name>`, composed here.
fn event_bus_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{}:event-bus/{name}", account())
}

/// `arn:aws:iam::<account id>:root` — the ARN of an account's root user, which is ONE
/// other spelling of a whole account and is NOT what a grant's statement states; composed
/// here so a rendering that expands the supplied account id fails.
fn account_root_arn(account_id: &str) -> String {
    format!("arn:aws:iam::{account_id}:root")
}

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
        named("this emulator's own account", "Own", account().to_string()),
        named(
            "an account id carrying leading zeros",
            "LeadingZeros",
            "000123456789".to_string(),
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
            // The policy language writes "every principal" as the bare string.
            expected: json!(WILDCARD),
        },
        Row {
            case: "every account of one organization, the wildcard with a condition",
            sid: "OneOrganization",
            principal: WILDCARD.to_string(),
            condition: Some(json!({
                "Type": "StringEquals",
                "Key": "aws:PrincipalOrgID",
                "Value": "o-1234567890",
            })),
            expected: json!(WILDCARD),
        },
    ]
}

/// The statements of the policy `reader` reports for `bus`, or a panic naming the case.
async fn statements(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    reader: &str,
    bus: &str,
) -> Vec<Value> {
    let (status, body) = match reader {
        "DescribeEventBus" => events(router, reader, &json!({ "Name": bus })).await,
        _ => events(router, reader, &json!({ "NamePrefix": bus })).await,
    };
    assert_eq!(
        status, 200,
        "case {case:?}: {reader} answered {status} {body}"
    );
    let document = match reader {
        "DescribeEventBus" => body.get("Policy").cloned().unwrap_or(Value::Null),
        _ => body["EventBuses"]
            .as_array()
            .and_then(|listed| {
                listed
                    .iter()
                    .find(|entry| entry["Name"] == json!(bus))
                    .map(|entry| entry.get("Policy").cloned().unwrap_or(Value::Null))
            })
            .unwrap_or(Value::Null),
    };
    let text = document.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: {reader} reports no policy document for {bus}: {body}")
    });
    let parsed: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: {reader} reports {text:?} ({error})"));
    parsed["Statement"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: {reader} reports no Statement in {text:?}"))
        .clone()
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

#[tokio::test]
async fn a_granted_account_principal_is_written_as_the_account_id_supplied() {
    let router = emulator();
    let bus = "principal-form";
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

        // BOTH readers that report a bus policy report the same document, so the spelling
        // is a property of the stored statement rather than of one read path.
        for reader in ["DescribeEventBus", "ListEventBuses"] {
            let held = statements(&router, row.case, reader, bus).await;
            let statement = held
                .iter()
                .find(|statement| statement["Sid"] == json!(row.sid))
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: {reader} reports no statement {:?}, got {held:?}",
                        row.case, row.sid
                    )
                });
            assert_eq!(
                statement["Principal"], row.expected,
                "case {:?}: {reader} must report Principal {}, got {statement}",
                row.case, row.expected
            );
            assert_eq!(
                statement["Action"],
                json!(PUT_EVENTS_ACTION),
                "case {:?}: {reader} must report the granted action, got {statement}",
                row.case
            );
            assert_eq!(
                statement["Resource"],
                json!(event_bus_arn(bus)),
                "case {:?}: {reader} must report the bus ARN as the Resource, got {statement}",
                row.case
            );
            // The statement states the value the request carried: no other spelling of
            // the same account, the root-user ARN included, is what it holds.
            if row.principal != WILDCARD {
                assert_ne!(
                    statement["Principal"],
                    json!({ "AWS": account_root_arn(&row.principal) }),
                    "case {:?}: {reader} must not expand the account id into a root ARN, got \
                     {statement}",
                    row.case
                );
            }
        }
    }

    // Every row's statement is still installed, each under its own id: a later grant
    // rewrites no earlier statement's principal.
    let held = statements(&router, "every grant installed", "DescribeEventBus", bus).await;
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

#[tokio::test]
async fn the_reported_account_principal_survives_a_read_modify_write() {
    let router = emulator();
    let bus = "principal-round-trip";
    create_bus(&router, bus).await;

    let principal = "210987654321";
    grant(
        &router,
        "the first grant",
        bus,
        "RoundTrip",
        principal,
        None,
    )
    .await;

    let (status, described) = events(&router, "DescribeEventBus", &json!({ "Name": bus })).await;
    assert_eq!(
        status, 200,
        "DescribeEventBus answered {status} {described}"
    );
    let document = described["Policy"]
        .as_str()
        .unwrap_or_else(|| panic!("the granted bus reports no Policy: {described}"))
        .to_string();
    assert!(
        document.contains(&format!("\"AWS\":\"{principal}\"")),
        "case {:?}: expected the granted account id in the reported policy, got {document}",
        "the first grant"
    );
    assert!(
        !document.contains(&account_root_arn(principal)),
        "case {:?}: the reported policy must not expand the account id into a root ARN, got \
         {document}",
        "the first grant"
    );

    // The SAME grant again, under the same id: the statement is replaced, and what it is
    // replaced by is the same document — so the spelling does not drift between grants.
    grant(&router, "the grant again", bus, "RoundTrip", principal, None).await;
    let (status, again) = events(&router, "DescribeEventBus", &json!({ "Name": bus })).await;
    assert_eq!(status, 200, "DescribeEventBus answered {status} {again}");
    assert_eq!(
        again["Policy"],
        json!(document.clone()),
        "case {:?}: regranting must report the same document, got {again}",
        "the grant again"
    );

    // The document a client READ, submitted back whole: the statement it carries is the
    // one it read, so a read-modify-write client's re-put stores the same bytes and a
    // policy diff reports no drift.
    let (status, body) = events(
        &router,
        "PutPermission",
        &json!({ "EventBusName": bus, "Policy": document.clone() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "re-putting the reported document answered {status} {body}"
    );
    let held = statements(&router, "the document put back", "DescribeEventBus", bus).await;
    assert_eq!(
        held.len(),
        1,
        "expected the one statement the document carried, got {held:?}"
    );
    assert_eq!(
        held[0]["Principal"],
        json!({ "AWS": principal }),
        "expected the granted account id after the re-put, got {:?}",
        held[0]
    );
}
