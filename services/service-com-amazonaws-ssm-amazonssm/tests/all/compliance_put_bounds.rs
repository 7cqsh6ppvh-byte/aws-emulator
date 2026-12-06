// SPDX-License-Identifier: CC0-1.0

//! How much ONE `PutComplianceItems` call may write.
//!
//! RULE: a put "registers a compliance type and other compliance details on a designated
//! resource" (`smithy_query(query="operation", operation="PutComplianceItems")`), and what it
//! registers is held in this endpoint's store and walked by every later read and roll-up of
//! that resource — so a write past what one call may carry is REFUSED rather than stored: a
//! write that is too BIG — one oversized item, or an upload past the size the service
//! publishes for one upload — is the modelled `ItemSizeLimitExceededException` ("shrink this
//! write and resubmit") and a put carrying more items than this emulator writes in one call is
//! the modelled `TotalSizeLimitExceededException`, both HTTP 400, and either leaves the
//! compliance the resource already held exactly as it was.
//!
//! The rows span what the rule generalises over: the bound being tested (how many items a put
//! carries, how many details one item carries, how many bytes it carries), and each bound at
//! the ceiling, one past it and well past it.
//!
//! Every case goes through the front door a client uses — the harness in
//! `all/compliance_items.rs` seeds the one thing no call of this model creates (a registered
//! managed node) and writes every compliance item through `PutComplianceItems` itself, so
//! what a read reports is what a put persisted.

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::compliance_items::{
    MAX_COMPLIANCE_ITEMS_PER_PUT, MAX_COMPLIANCE_ITEM_BYTES, MAX_COMPLIANCE_ITEM_DETAILS,
    MAX_COMPLIANCE_PUT_BYTES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::compliance_items::{put, register, MANAGED_INSTANCE};
use crate::parameter_store::{call_in_region, error_code, router_with_engine, REGION};

/// The node every case reports compliance about: an EC2 node id of the 17-character form the
/// modelled `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// The compliance type every case reports under, in the caller's own namespace ("specify
/// `Association` (for a State Manager association), `Patch`, or `Custom:string`",
/// `PutComplianceItemsRequest$ComplianceType`).
const COMPLIANCE_TYPE: &str = "Custom:Sim2RealBounds";

/// The error class a write that is too big is refused with — one oversized item, or an upload
/// past the size one upload may carry
/// (`smithy_query(query="operation", operation="PutComplianceItems")`).
const ITEM_TOO_LARGE: &str = "ItemSizeLimitExceededException";

/// The error class a put carrying too many items is refused with, from the same list.
const TOO_MANY_ITEMS: &str = "TotalSizeLimitExceededException";

/// One compliance item carrying `details` detail pairs, each value `value_bytes` long.
fn item(id: usize, details: usize, value_bytes: usize) -> Value {
    let mut entry = json!({
        "Id": format!("item-{id}"),
        "Severity": "LOW",
        "Status": "COMPLIANT",
    });
    if details > 0 {
        let mut map = json!({});
        for pair in 0..details {
            map[format!("detail-{pair}")] = json!("v".repeat(value_bytes));
        }
        entry["Details"] = map;
    }
    entry
}

/// The largest page `ListComplianceItems` serves, which is the upper bound of its modelled
/// `MaxResults` (`smithy_query(query="operation", operation="ListComplianceItems")`: range
/// 1..50) — so a read of a resource holding more than that many items reports this many and a
/// token for the rest.
const READ_PAGE: usize = 50;

/// The items `ListComplianceItems` reports for the node on one page, read through this
/// service's own read of the plane the put writes.
async fn held_items(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let (status, response) = call_in_region(
        router,
        REGION,
        "ListComplianceItems",
        &json!({
            "ResourceIds": [NODE],
            "ResourceTypes": [MANAGED_INSTANCE],
            "MaxResults": READ_PAGE,
            "Filters": [{
                "Key": "ComplianceType",
                "Values": [COMPLIANCE_TYPE],
                "Type": "EQUAL"
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: ListComplianceItems must succeed, got {status} {response}"
    );
    response["ComplianceItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// One row of the table: the put it makes, and the refusal it must answer (or none).
struct Row<'a> {
    case: &'a str,
    /// How many items the put carries.
    items: usize,
    /// How many detail pairs each of those items carries.
    details: usize,
    /// How many bytes each detail value carries.
    value_bytes: usize,
    /// The error class the put must be refused with, or `None` for a put that is served.
    refused_with: Option<&'a str>,
}

/// A put at each bound is served and a put past it is refused, with the class that bound's
/// own refusal names — and a refused put leaves the compliance the resource already held.
#[tokio::test]
async fn a_put_is_bounded_by_what_one_call_may_write() {
    let rows = [
        Row {
            case: "one item with one detail",
            items: 1,
            details: 1,
            value_bytes: 8,
            refused_with: None,
        },
        Row {
            case: "as many items as one put may carry",
            items: MAX_COMPLIANCE_ITEMS_PER_PUT,
            details: 1,
            value_bytes: 8,
            refused_with: None,
        },
        Row {
            case: "one item past that many",
            items: MAX_COMPLIANCE_ITEMS_PER_PUT + 1,
            details: 0,
            value_bytes: 0,
            refused_with: Some(TOO_MANY_ITEMS),
        },
        Row {
            case: "twice that many",
            items: MAX_COMPLIANCE_ITEMS_PER_PUT * 2,
            details: 0,
            value_bytes: 0,
            refused_with: Some(TOO_MANY_ITEMS),
        },
        Row {
            case: "more item content than one upload may carry",
            // Inside every per-item bound and well inside the item count, so what the put is
            // refused for is the content it carries in TOTAL: each item carries nearly the
            // bytes one item may, and there are enough of them to pass the upload's own bound.
            items: MAX_COMPLIANCE_PUT_BYTES / MAX_COMPLIANCE_ITEM_BYTES + 10,
            details: MAX_COMPLIANCE_ITEM_DETAILS,
            value_bytes: MAX_COMPLIANCE_ITEM_BYTES / MAX_COMPLIANCE_ITEM_DETAILS - 16,
            refused_with: Some(ITEM_TOO_LARGE),
        },
        Row {
            case: "an item carrying as many details as one item may",
            items: 1,
            details: MAX_COMPLIANCE_ITEM_DETAILS,
            value_bytes: 4,
            refused_with: None,
        },
        Row {
            case: "an item carrying one detail past that many",
            items: 1,
            details: MAX_COMPLIANCE_ITEM_DETAILS + 1,
            value_bytes: 4,
            refused_with: Some(ITEM_TOO_LARGE),
        },
        Row {
            case: "an item carrying more bytes than one item may",
            items: 1,
            // Few details, each value at the largest the modelled `AttributeValue` admits
            // (length 0..4096), so the item is refused for its SIZE rather than its count.
            details: MAX_COMPLIANCE_ITEM_BYTES / 4096 + 1,
            value_bytes: 4096,
            refused_with: Some(ITEM_TOO_LARGE),
        },
    ];

    for row in &rows {
        // A store of its own per row: a served put overwrites the compliance of its type, so
        // the rows cannot share the resource they write about.
        let (router, engine) = router_with_engine();
        register(&engine, REGION, NODE);

        // What the resource holds before the row's put: one item, written through the same
        // operation, so a refusal can be shown to leave it standing.
        let seeded = json!([item(0, 1, 8)]);
        let (status, response) = put(
            &router,
            REGION,
            MANAGED_INSTANCE,
            NODE,
            COMPLIANCE_TYPE,
            seeded,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {}: the seeding put must be served, got {status} {response}",
            row.case
        );
        let before = held_items(&router, row.case).await;

        let items: Vec<Value> = (1..=row.items)
            .map(|id| item(id, row.details, row.value_bytes))
            .collect();
        let (status, response) = put(
            &router,
            REGION,
            MANAGED_INSTANCE,
            NODE,
            COMPLIANCE_TYPE,
            json!(items),
        )
        .await;

        match row.refused_with {
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {}: the put must be refused, got {status} {response}",
                    row.case
                );
                assert_eq!(
                    error_code(&response),
                    expected,
                    "case {}: expected {expected}, got {response}",
                    row.case
                );
                assert_eq!(
                    held_items(&router, row.case).await,
                    before,
                    "case {}: a refused put leaves the compliance the resource held",
                    row.case
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {}: the put must be served, got {status} {response}",
                    row.case
                );
                assert_eq!(
                    held_items(&router, row.case).await.len(),
                    row.items.min(READ_PAGE),
                    "case {}: the resource holds the items the put carried, up to the page the \
                     read serves",
                    row.case
                );
            }
        }
    }
}
