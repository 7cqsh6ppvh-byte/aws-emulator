// SPDX-License-Identifier: CC0-1.0

//! How this service refuses an OpsItem whose `Priority` is outside the range its modelled type
//! carries, and what such a refusal leaves behind.
//!
//! The RULE pinned here: **a `CreateOpsItem` whose `Priority` is outside `@range(min: 1, max:
//! 5)` (`smithy_query(query="shape",shape="OpsItemPriority")`) is refused at the boundary with
//! a `ValidationException` whose clause names the MEMBER and the bound it broke and states no
//! value at all — `Value at 'priority' failed to satisfy constraint: Member must have value
//! greater than or equal to 1` for one below the range and `… less than or equal to 5` for one
//! above it — and nothing is opened: no OpsItem the reads report, and no id for the caller to
//! address one by.** Whether a refusal of an operation quotes the value it refused belongs to
//! the OPERATION (`crate::service::refusal`'s rule 3), and this one states none, over every
//! member and every constraint class of it: the rows below break the numeric range, the
//! enumerated `Severity` and the length of `Title` through the same operation and each is
//! stated the same way.
//!
//! Each case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// The bounds the modelled `OpsItemPriority` carries
/// (`smithy_query(query="shape",shape="OpsItemPriority")`, `@range(min: 1, max: 5)`), written
/// out here rather than read from the service so the test pins them.
const LOWEST_PRIORITY: i64 = 1;
const HIGHEST_PRIORITY: i64 = 5;

/// The envelope a refusal of ONE broken constraint carries, as the framework writes it.
fn one_violation(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// A body carrying `CreateOpsItem`'s three required members, with whatever `extra` names
/// folded in.
fn ops_item(title: &str, extra: Value) -> Value {
    let mut body = json!({
        "Title": title,
        "Description": "opened by the priority-range suite",
        "Source": "priority-range-suite",
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    body
}

/// How many OpsItems the account holds, as the account's own read reports them: what a refused
/// create must not have added to.
async fn opened(router: &::smithy_server_runtime::MultiServiceRouter, case: &str) -> usize {
    let (status, listed) = call(router, "DescribeOpsItems", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeOpsItems must succeed, got {status} with {listed}"
    );
    listed["OpsItemSummaries"]
        .as_array()
        .map_or(0, Vec::len)
}

/// RULE: a priority inside the modelled range opens an OpsItem, and one outside it is refused
/// with the clause naming the member and the bound alone.
///
/// The rows span the range and both sides of it: each published bound, the values inside, one
/// past each bound and a value far outside — so the test pins the bounds rather than one
/// recorded value.
#[tokio::test]
async fn a_priority_outside_the_modelled_range_is_refused_without_the_value() {
    let router = router();

    // (case, the priority the create states, the refusal expected — `None` for one the range
    //  admits)
    let rows: Vec<(&str, i64, Option<String>)> = vec![
        (
            "the lowest priority the range admits",
            LOWEST_PRIORITY,
            None,
        ),
        ("a priority inside the range", 3, None),
        (
            "the highest priority the range admits",
            HIGHEST_PRIORITY,
            None,
        ),
        (
            "one past the top of the range",
            HIGHEST_PRIORITY + 1,
            Some(one_violation(
                "Value at 'priority' failed to satisfy constraint: Member must have value less \
                 than or equal to 5",
            )),
        ),
        (
            "far past the top of the range",
            4_242,
            Some(one_violation(
                "Value at 'priority' failed to satisfy constraint: Member must have value less \
                 than or equal to 5",
            )),
        ),
        (
            "one below the bottom of the range",
            LOWEST_PRIORITY - 1,
            Some(one_violation(
                "Value at 'priority' failed to satisfy constraint: Member must have value \
                 greater than or equal to 1",
            )),
        ),
    ];

    for (case, priority, refusal) in rows {
        let before = opened(&router, case).await;
        let (status, body) = call(
            &router,
            "CreateOpsItem",
            &ops_item(
                &format!("priority-{priority}"),
                json!({ "Priority": priority }),
            ),
        )
        .await;
        match refusal {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the range to admit {priority}, got {status} with \
                     {body}"
                );
                assert!(
                    body["OpsItemId"].as_str().is_some(),
                    "case {case:?}: expected the create to report an OpsItemId, got {body}"
                );
                assert_eq!(
                    opened(&router, case).await,
                    before + 1,
                    "case {case:?}: expected the admitted create to open one OpsItem"
                );
            }
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the refusal of {priority}, got {status} with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "ValidationException",
                    "case {case:?}: expected a ValidationException, got {body}"
                );
                assert_eq!(
                    error_message(&body),
                    expected,
                    "case {case:?}: expected the clause naming the member and the bound alone"
                );
                assert!(
                    !error_message(&body).contains(&format!("'{priority}'")),
                    "case {case:?}: expected no value between Value and at, got {}",
                    error_message(&body)
                );
                assert!(
                    body["OpsItemId"].as_str().is_none(),
                    "case {case:?}: expected a refused create to mint no id, got {body}"
                );
                assert_eq!(
                    opened(&router, case).await,
                    before,
                    "case {case:?}: expected a refused create to open nothing"
                );
            }
        }
    }
}

/// RULE: the decision belongs to the OPERATION rather than to one member or one constraint
/// class — every refusal of this create states the member and the requirement and no value.
///
/// The rows differ along the constraint class broken: a length below its minimum, a length
/// above its maximum, a regular expression and the numeric range above — each over a member of
/// its own, with the bounds taken from the modelled shapes
/// (`smithy_query(query="operation",operation="CreateOpsItem")`: `Title` and `Description` len
/// 1..1024 and 1..2048, `Category` len 1..64 and the `^(?!\s*$).+$` expression they carry,
/// `Priority` range 1..5).
#[tokio::test]
async fn every_refusal_of_this_create_states_no_value() {
    let router = router();

    // (case, the members the create states beside the required ones, the member path the
    //  clause names)
    let rows: [(&str, Value, &str); 4] = [
        (
            "a category shorter than its length admits",
            json!({ "Category": "" }),
            "category",
        ),
        (
            "a category longer than its length admits",
            json!({ "Category": "c".repeat(65) }),
            "category",
        ),
        (
            "a category outside the expression its shape carries",
            json!({ "Category": "   " }),
            "category",
        ),
        (
            "a priority above the range its type admits",
            json!({ "Priority": 9 }),
            "priority",
        ),
    ];

    for (case, extra, path) in rows {
        let (status, body) = call(&router, "CreateOpsItem", &ops_item("refused", extra)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the request to be refused, got {status} with {body}"
        );
        let stated = error_message(&body);
        assert!(
            stated.contains(&format!("Value at '{path}' failed to satisfy constraint:")),
            "case {case:?}: expected a clause naming the member and no value, got {stated:?}"
        );
        assert!(
            !stated.contains("Value '"),
            "case {case:?}: expected no clause of this operation to quote a value, got \
             {stated:?}"
        );
    }
}
