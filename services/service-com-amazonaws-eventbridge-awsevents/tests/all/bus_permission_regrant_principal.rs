// SPDX-License-Identifier: CC0-1.0

//! The `Principal` a grant RE-INSTALLED under a statement id already held reports, end to end
//! over the wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through
//! the real `MultiServiceRouter`.
//!
//! The rule under test: a `StatementId` identifies the grant ("Each StatementId must be
//! unique", `smithy_query(query="doc",shape="PutPermissionRequest",member="StatementId")`), so
//! granting again under an id already installed REPLACES that one statement in place; and what
//! the replaced statement reports under `Principal.AWS` is the value the second grant
//! carried, byte for byte — no other spelling of the same account, its root-user ARN
//! included. `PutPermission$Principal` is "the 12-digit Amazon Web Services account
//! ID that you are permitting to put events to your default event bus", whose modelled
//! `@length(min 1, max 12)` and `@pattern ^(\d{12}|\*)$`
//! (`smithy_query(query="shape",shape="Principal")`) admit a bare account id and the wildcard
//! alone. The wildcard, which names every principal there is, stays the bare string the policy
//! language writes it as.
//!
//! The rows span what the rule generalises over: which pair of accounts the first and second
//! grant name (an account other than this one, this emulator's own, an id carrying leading
//! zeros, the largest id the pattern admits), whether the grant being replaced is the only
//! statement of the policy or sits among others (a bare wildcard grant and a wildcard grant
//! with an organization condition), and how many times the re-grant is repeated.

use serde_json::{json, Value};

use crate::api_destination_update::{emulator, events};

/// The one action an event bus's resource policy grants.
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// `Principal`'s modelled pattern admits exactly the wildcard beside a 12-digit account id.
const WILDCARD: &str = "*";

/// The statement id the rows re-grant under; the neighbours take their own.
const REPLACED_SID: &str = "CrossAccount";

/// Install one grant, which must be accepted.
async fn grant(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    bus: &str,
    sid: &str,
    principal: &str,
    condition: Option<Value>,
) {
    let mut request = json!({
        "EventBusName": bus,
        "StatementId": sid,
        "Action": PUT_EVENTS_ACTION,
        "Principal": principal,
    });
    if let Some(condition) = condition {
        request["Condition"] = condition;
    }
    let (status, body) = events(router, "PutPermission", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutPermission answered {status} {body}"
    );
}

/// The statements of the policy `DescribeEventBus` reports for `bus`.
async fn statements(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    bus: &str,
) -> Vec<Value> {
    let (status, body) = events(router, "DescribeEventBus", &json!({ "Name": bus })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeEventBus answered {status} {body}"
    );
    let text = body["Policy"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the bus reports no Policy: {body}"))
        .to_string();
    let policy: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("case {case:?}: the Policy is not JSON ({error}): {text}"));
    policy["Statement"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the Policy carries no Statement: {text}"))
        .clone()
}

/// The statement carrying `sid`, or a panic naming the case.
fn statement_of<'a>(case: &str, held: &'a [Value], sid: &str) -> &'a Value {
    held.iter()
        .find(|statement| statement["Sid"] == json!(sid))
        .unwrap_or_else(|| panic!("case {case:?}: no statement {sid:?} among {held:?}"))
}

/// `arn:aws:iam::<account id>:root` — ONE other spelling of a whole account, which is NOT
/// what a grant's statement states; composed here so a rendering that expands the supplied
/// account id fails.
fn account_root_arn(account_id: &str) -> String {
    format!("arn:aws:iam::{account_id}:root")
}

/// RULE: re-granting a statement id already held replaces that one statement, and the replaced
/// statement names the account the second grant carried.
#[tokio::test]
async fn a_regrant_under_a_held_statement_id_reports_the_second_account() {
    // (case, the account the first grant names, the account the second grant names)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "two accounts other than this one",
            "444455556666".to_string(),
            "555566667777".to_string(),
        ),
        (
            "replaced by this emulator's own account",
            "444455556666".to_string(),
            engine::emulator_account_id().to_string(),
        ),
        (
            "replaced by an id carrying leading zeros",
            engine::emulator_account_id().to_string(),
            "000123456789".to_string(),
        ),
        (
            "replaced by the largest id the pattern admits",
            "000123456789".to_string(),
            "999999999999".to_string(),
        ),
    ];

    for (case, first, second) in rows {
        let router = emulator();
        let bus = "regranted";
        let (status, created) = events(&router, "CreateEventBus", &json!({ "Name": bus })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateEventBus answered {status} {created}"
        );

        // Two neighbour grants, so the replacement happens among other statements rather than
        // in a policy of one: the wildcard bare, and the wildcard with an organization
        // condition, which is the other form the documentation presents.
        grant(&router, case, bus, "Everyone", WILDCARD, None).await;
        grant(
            &router,
            case,
            bus,
            "OneOrganization",
            WILDCARD,
            Some(json!({
                "Type": "StringEquals",
                "Key": "aws:PrincipalOrgID",
                "Value": "o-1234567890",
            })),
        )
        .await;
        grant(&router, case, bus, REPLACED_SID, &first, None).await;

        let held = statements(&router, case, bus).await;
        assert_eq!(
            held.len(),
            3,
            "case {case:?}: expected one statement per grant, got {held:?}"
        );
        assert_eq!(
            statement_of(case, &held, REPLACED_SID)["Principal"],
            json!({ "AWS": first.clone() }),
            "case {case:?}: expected the account id the first grant carried, got {held:?}"
        );

        // The SAME statement id, a different account: one statement is replaced in place, the
        // neighbours and the order are left alone, and the account the second grant named is
        // what the policy reports. Twice, because a replacement is idempotent.
        for attempt in 1..=2 {
            grant(&router, case, bus, REPLACED_SID, &second, None).await;
            let held = statements(&router, case, bus).await;
            assert_eq!(
                held.len(),
                3,
                "case {case:?} attempt {attempt}: a re-grant must replace rather than add, got \
                 {held:?}"
            );
            let sids: Vec<&str> = held
                .iter()
                .map(|statement| statement["Sid"].as_str().unwrap_or_default())
                .collect();
            assert_eq!(
                sids,
                vec!["Everyone", "OneOrganization", REPLACED_SID],
                "case {case:?} attempt {attempt}: expected the statements in the order they \
                 were installed, got {held:?}"
            );
            let replaced = statement_of(case, &held, REPLACED_SID);
            assert_eq!(
                replaced["Principal"],
                json!({ "AWS": second.clone() }),
                "case {case:?} attempt {attempt}: expected the account id the second grant \
                 carried, got {replaced}"
            );
            assert_ne!(
                replaced["Principal"],
                json!({ "AWS": account_root_arn(&second) }),
                "case {case:?} attempt {attempt}: the statement states the value the grant \
                 carried, not the account's root ARN, got {replaced}"
            );

            // The wildcard neighbours are untouched, and the wildcard is still the bare
            // string the policy language writes "every principal" as.
            for sid in ["Everyone", "OneOrganization"] {
                let neighbour = statement_of(case, &held, sid);
                assert_eq!(
                    neighbour["Principal"],
                    json!(WILDCARD),
                    "case {case:?} attempt {attempt}: expected {sid} to keep the bare \
                     wildcard, got {neighbour}"
                );
            }
        }
    }
}
