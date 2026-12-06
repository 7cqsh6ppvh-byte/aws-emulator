// SPDX-License-Identifier: CC0-1.0

//! What a REFUSAL of this service states: the words Systems Manager answers for the
//! CONDITION it detected.
//!
//! RULE: a refusal's status, its error code and its message are the service's own for the
//! condition the call ran into — the shape chosen is the one that names that condition, and
//! the message is the text the service states for it, which is the EMPTY string where it
//! sends none. The documentation a modelled error shape carries describes its CLASS and is
//! not a message the service sends, so no refusal is worded from it, and a sentence that
//! states a rule states the rule alone rather than echoing the value it rejected.
//!
//! The same rule decides what a request is held to at all: a bound the service does not
//! enforce refuses nothing, so a page size above the ceiling its member's modelled range
//! publishes is SERVED while one below that range's floor is refused with the clause stating
//! that floor.
//!
//! Each test below drives one condition across a TABLE of inputs — the member that differs
//! under a reused token, the severity a write carries, how an upload's bytes are carried, the
//! page size a read asks for — and both writes of an OpsItem, because a condition belongs to
//! the rule rather than to one request.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router. The ONE thing seeded through the engine is a registered
//! managed node, because no call of this model registers one; every baseline, inventory item
//! and compliance item is written through this service's own operations.

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::compliance_items::{
    MAX_COMPLIANCE_ITEMS_PER_PUT, MAX_COMPLIANCE_PUT_BYTES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::compliance_items::{
    put as put_compliance, register as register_node, MANAGED_INSTANCE,
};
use crate::custom_inventory::{item as inventory_item, put as put_inventory, CUSTOM_TYPE};
use crate::parameter_store::{call, error_code, error_message, router, router_with_engine, REGION};

/// The node the inventory and compliance cases write about: an EC2 node id of the
/// 17-character form the modelled `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// The compliance type the cases report under, in the caller's own namespace ("specify
/// `Association` (for a State Manager association), `Patch`, or `Custom:string`",
/// `PutComplianceItemsRequest$ComplianceType`).
const COMPLIANCE_TYPE: &str = "Custom:Sim2RealConditions";

/// The error class a reused idempotency token carrying other parameters is refused with
/// (`smithy_query(query="shape", shape="IdempotentParameterMismatch")`: httpError 400).
const MISMATCH: &str = "IdempotentParameterMismatch";

/// The error class a `DeleteInventory` reusing one is refused with
/// (`smithy_query(query="shape", shape="InvalidDeleteInventoryParametersException")`:
/// httpError 400).
const INVALID_DELETE_PARAMETERS: &str = "InvalidDeleteInventoryParametersException";

/// The words that delete's token conflict carries: the whole string is fixed text, naming the
/// condition — one token used with other parameters — rather than the class of a malformed
/// delete.
const TOKEN_PARAMETERS_DIFFER: &str = "The client token is used with different request \
                                       parameters than original request. You must specify \
                                       same parameters";

/// The error class a write of an OpsItem reports a member it may not carry under
/// (`smithy_query(query="operation", operation="CreateOpsItem")`: httpError 400).
const OPS_ITEM_INVALID_PARAMETER: &str = "OpsItemInvalidParameterException";

/// The sentence OpsCenter states for a `Severity` outside the numbers it supports: fixed
/// text stating the rule, carrying nothing of the submitted value.
const SEVERITY_SENTENCE: &str = "Severity should be a number from 1 to 4.";

/// Where the SDK envelope that trails a refusal OpsCenter words itself closes.
const ENVELOPE_TAIL: &str = "; Proxy: null)";

/// The error class a compliance write that is too BIG is refused with
/// (`smithy_query(query="operation", operation="PutComplianceItems")`: httpError 400).
const ITEM_SIZE_LIMIT: &str = "ItemSizeLimitExceededException";

/// The sibling class, which reports a count the plane has no room for rather than one write
/// being too big.
const TOTAL_SIZE_LIMIT: &str = "TotalSizeLimitExceededException";

/// The read whose page size the floor-only rule is pinned on.
const AVAILABLE_PATCHES: &str = "DescribeAvailablePatches";

/// The floor of that read's `MaxResults`, which is the one bound it enforces
/// (`smithy_query(query="operation", operation="DescribeAvailablePatches")`: range 1..100).
const PAGE_SIZE_FLOOR: i64 = 1;

/// The ceiling that member's modelled range publishes, which the read does NOT enforce.
const PAGE_SIZE_PUBLISHED_CEILING: i64 = 100;

/// A Windows product the patch filter's own doc names
/// (`DescribeAvailablePatchesRequest$Filters`: `PRODUCT` sample values `WindowsServer2012 |
/// Office 2010 | MicrosoftDefenderAntivirus`), whose published catalogue holds more patches
/// than the ceiling above — which is what lets a page past that ceiling be a page of patches.
const PRODUCT: &str = "WindowsServer2019";

/// A `CreatePatchBaseline` body: a name, one explicitly approved patch (a baseline that
/// approves nothing at all is refused whatever token it carries) and whatever the row varies.
fn baseline(name: &str, token: &str, members: &[(&str, Value)]) -> Value {
    let mut body = json!({
        "Name": name,
        "ClientToken": token,
        "ApprovedPatches": ["KB5000001"],
    });
    for (member, value) in members {
        body[*member] = value.clone();
    }
    body
}

/// One row of the create's table: the member that differs under the reused token.
struct BaselineRow<'a> {
    case: &'a str,
    /// The idempotency token both creates carry.
    token: &'a str,
    /// The members the FIRST create names beside its name.
    first: &'a [(&'a str, Value)],
    /// The members the second create names instead.
    second: &'a [(&'a str, Value)],
}

/// RULE: the token conflict of a create is answered with the code alone — Patch Manager
/// states no message for it — and the token conflict of a delete with the sentence that
/// condition carries, which is not the class's own account of a malformed delete.
///
/// The rows span the member that differs under the reused token.
#[tokio::test]
async fn a_reused_token_is_refused_in_the_words_of_its_own_condition() {
    let (router, engine) = router_with_engine();

    let rows = [
        BaselineRow {
            case: "another description",
            token: "a1111111-1111-4111-8111-111111111111",
            first: &[("Description", json!("the first description"))],
            second: &[("Description", json!("another description"))],
        },
        BaselineRow {
            case: "a description where the first create carried none",
            token: "a2222222-2222-4222-8222-222222222222",
            first: &[],
            second: &[("Description", json!("a description"))],
        },
        BaselineRow {
            case: "another operating system",
            token: "a3333333-3333-4333-8333-333333333333",
            first: &[("OperatingSystem", json!("WINDOWS"))],
            second: &[("OperatingSystem", json!("AMAZON_LINUX_2"))],
        },
        BaselineRow {
            case: "another compliance level",
            token: "a4444444-4444-4444-8444-444444444444",
            first: &[("ApprovedPatchesComplianceLevel", json!("LOW"))],
            second: &[("ApprovedPatchesComplianceLevel", json!("CRITICAL"))],
        },
    ];

    for (number, row) in rows.iter().enumerate() {
        let BaselineRow {
            case,
            token,
            first,
            second,
        } = row;
        let name = format!("condition-baseline-{number}");
        let (status, created) = call(&router, "CreatePatchBaseline", &baseline(&name, token, first)).await;
        assert_eq!(
            status, 200,
            "case {case}: the first create must be served, got {status} {created}"
        );

        let (status, response) =
            call(&router, "CreatePatchBaseline", &baseline(&name, token, second)).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, MISMATCH),
            "case {case}: expected 400 {MISMATCH}, got {status} {response}"
        );
        let message = error_message(&response);
        assert!(
            message.is_empty(),
            "case {case}: this refusal states no message at all, got {message:?}"
        );
    }

    // The same condition on the inventory plane, which states a sentence of its own.
    register_node(&engine, REGION, NODE);
    let (status, written) = put_inventory(
        &router,
        REGION,
        NODE,
        json!([inventory_item(CUSTOM_TYPE, json!([{ "RackLocation": "Bay B/Row 4" }]))]),
    )
    .await;
    assert_eq!(
        status, 200,
        "the inventory must be written, got {status} {written}"
    );

    let token = "b5555555-5555-4555-8555-555555555555";
    let (status, deleted) = call(
        &router,
        "DeleteInventory",
        &json!({ "TypeName": CUSTOM_TYPE, "ClientToken": token }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the first delete must be served, got {status} {deleted}"
    );

    for (case, members) in [
        ("another schema option", json!({ "SchemaDeleteOption": "DeleteSchema" })),
        ("a dry run the first delete was not", json!({ "DryRun": true })),
    ] {
        let mut body = json!({ "TypeName": CUSTOM_TYPE, "ClientToken": token });
        for (member, value) in members.as_object().expect("the row names members") {
            body[member.as_str()] = value.clone();
        }
        let (status, response) = call(&router, "DeleteInventory", &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, INVALID_DELETE_PARAMETERS),
            "case {case}: expected 400 {INVALID_DELETE_PARAMETERS}, got {status} {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message, TOKEN_PARAMETERS_DIFFER,
            "case {case}: expected {TOKEN_PARAMETERS_DIFFER:?}, got {message:?}"
        );
    }
}

/// RULE: a `Severity` outside the numbers OpsCenter supports is refused by BOTH writes of an
/// OpsItem with the sentence stating the rule — the same words whatever value was rejected,
/// and the value itself nowhere in them — followed by the envelope this service trails a
/// refusal it words itself with.
///
/// The rows span what the rule generalises over: a number below the range, numbers above it,
/// a decimal and a padded spelling of an accepted value, and a word of the longest length the
/// member admits (`OpsItemSeverity`, length 1..64).
#[tokio::test]
async fn an_opsitem_severity_refusal_states_the_rule_and_not_the_value() {
    let router = router();
    let (status, held) = call(
        &router,
        "CreateOpsItem",
        &json!({
            "Title": "an OpsItem the edits are held against",
            "Description": "what the edits are held against",
            "Source": "emulator-tests",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the OpsItem the edits are held against must be created, got {status} {held}"
    );
    let ops_item_id = held["OpsItemId"]
        .as_str()
        .unwrap_or_else(|| panic!("the create reports an OpsItemId, got {held}"))
        .to_string();

    let longest = "S".repeat(64);
    for severity in ["0", "5", "40", "1.0", "01", " 1", longest.as_str()] {
        for (operation, body) in [
            (
                "CreateOpsItem",
                json!({
                    "Title": format!("an OpsItem at severity {severity}"),
                    "Description": "what it is about",
                    "Source": "emulator-tests",
                    "Severity": severity,
                }),
            ),
            (
                "UpdateOpsItem",
                json!({ "OpsItemId": ops_item_id, "Severity": severity }),
            ),
        ] {
            let case = format!("{operation} at severity {severity:?}");
            let (status, response) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, OPS_ITEM_INVALID_PARAMETER),
                "case {case}: expected 400 {OPS_ITEM_INVALID_PARAMETER}, got {status} \
                 {response}"
            );
            assert_eq!(
                response["ParameterNames"],
                json!(["Severity"]),
                "case {case}: the refusal names the member at fault, got {response}"
            );
            let message = error_message(&response);
            let head = format!(
                "{SEVERITY_SENTENCE} (Service: AmazonSSM; Status Code: 400; Error Code: \
                 {OPS_ITEM_INVALID_PARAMETER}; Request ID: "
            );
            assert!(
                message.starts_with(head.as_str()) && message.ends_with(ENVELOPE_TAIL),
                "case {case}: expected {head:?}<request id>{ENVELOPE_TAIL:?}, got {message:?}"
            );
        }
    }
}

/// One compliance item carrying a title of `title_bytes` characters and `details` detail
/// pairs whose values are `value_bytes` characters each — the two members a caller's own
/// content reaches this store through, each inside the length its own modelled shape admits
/// (`ComplianceItemTitle` length 0..500, `AttributeValue` length 0..4096).
fn sized_item(id: usize, title_bytes: usize, details: usize, value_bytes: usize) -> Value {
    let mut entry = json!({
        "Id": format!("item-{id}"),
        "Title": "t".repeat(title_bytes),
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

/// One row of the upload table: the write it makes, and the class it must be refused with.
struct UploadRow<'a> {
    case: &'a str,
    /// How many items the put carries.
    items: usize,
    /// How long each item's title is.
    title_bytes: usize,
    /// How many detail pairs each item carries.
    details: usize,
    /// How long each detail value is.
    value_bytes: usize,
    /// The error class the put must be refused with, or `None` for a write that is served.
    refused_with: Option<&'a str>,
}

/// RULE: an upload carrying more content than the service publishes for ONE upload is refused
/// `ItemSizeLimitExceededException` — the class that says this write is too big — with the
/// sentence naming that published limit, and that bound is decided BEFORE how many items the
/// put carries, which is the emulator's own ceiling and the sibling class.
///
/// The rows span what the rule generalises over: how the bytes are carried (titles at the
/// longest the model admits, or detail values), an upload well inside the limit and one at the
/// largest count one call writes, uploads just past the limit and far past it, and a count
/// past what one call writes with nothing oversized about it.
#[tokio::test]
async fn an_oversized_compliance_upload_is_refused_as_one_write_too_big() {
    let sentence = format!(
        "Compliance item can have up to {} KB in total.",
        MAX_COMPLIANCE_PUT_BYTES / 1024
    );

    let rows = [
        UploadRow {
            case: "an upload well inside the published limit",
            items: 100,
            title_bytes: 500,
            details: 0,
            value_bytes: 0,
            refused_with: None,
        },
        UploadRow {
            case: "as many titles as one call writes, still inside the published limit",
            items: MAX_COMPLIANCE_ITEMS_PER_PUT,
            title_bytes: 500,
            details: 0,
            value_bytes: 0,
            refused_with: None,
        },
        UploadRow {
            case: "an upload of titles just past the published limit",
            items: MAX_COMPLIANCE_PUT_BYTES / 500 + 2,
            title_bytes: 500,
            details: 0,
            value_bytes: 0,
            refused_with: Some(ITEM_SIZE_LIMIT),
        },
        UploadRow {
            case: "about a megabyte of titles, well past it",
            items: 2000,
            title_bytes: 500,
            details: 0,
            value_bytes: 0,
            refused_with: Some(ITEM_SIZE_LIMIT),
        },
        UploadRow {
            case: "the same bytes carried by detail values instead of titles",
            items: MAX_COMPLIANCE_PUT_BYTES / 4000 + 2,
            title_bytes: 0,
            details: 4,
            value_bytes: 1000,
            refused_with: Some(ITEM_SIZE_LIMIT),
        },
        UploadRow {
            case: "more items than one call writes, with nothing oversized about them",
            items: MAX_COMPLIANCE_ITEMS_PER_PUT + 1,
            title_bytes: 1,
            details: 0,
            value_bytes: 0,
            refused_with: Some(TOTAL_SIZE_LIMIT),
        },
    ];

    for row in &rows {
        let case = row.case;
        // A store of its own per row: a served put overwrites the compliance of its type.
        let (router, engine) = router_with_engine();
        register_node(&engine, REGION, NODE);
        let body: Vec<Value> = (1..=row.items)
            .map(|id| sized_item(id, row.title_bytes, row.details, row.value_bytes))
            .collect();
        let (status, response) = put_compliance(
            &router,
            REGION,
            MANAGED_INSTANCE,
            NODE,
            COMPLIANCE_TYPE,
            json!(body),
        )
        .await;

        match row.refused_with {
            None => assert_eq!(
                status, 200,
                "case {case}: the write must be served, got {status} {response}"
            ),
            Some(ITEM_SIZE_LIMIT) => {
                assert_eq!(
                    (status, error_code(&response).as_str()),
                    (400, ITEM_SIZE_LIMIT),
                    "case {case}: expected 400 {ITEM_SIZE_LIMIT}, got {status} {response}"
                );
                let message = error_message(&response);
                assert_eq!(
                    message, sentence,
                    "case {case}: expected {sentence:?}, got {message:?}"
                );
            }
            Some(expected) => {
                assert_eq!(
                    (status, error_code(&response).as_str()),
                    (400, expected),
                    "case {case}: expected 400 {expected}, got {status} {response}"
                );
                let message = error_message(&response);
                assert!(
                    message.contains(&MAX_COMPLIANCE_ITEMS_PER_PUT.to_string()),
                    "case {case}: the count refusal names the ceiling it stands at, got \
                     {message:?}"
                );
            }
        }
    }
}

/// The patches `DescribeAvailablePatches` reports for `max_results`, and the token it hands
/// out, asserting the read was served.
async fn page(
    router: &MultiServiceRouter,
    case: &str,
    max_results: Option<i64>,
) -> (Vec<Value>, Option<String>) {
    let mut body = json!({ "Filters": [{ "Key": "PRODUCT", "Values": [PRODUCT] }] });
    if let Some(max_results) = max_results {
        body["MaxResults"] = json!(max_results);
    }
    let (status, response) = call(router, AVAILABLE_PATCHES, &body).await;
    assert_eq!(
        status, 200,
        "case {case}: the read must be served, got {status} {response}"
    );
    (
        response["Patches"].as_array().cloned().unwrap_or_default(),
        response["NextToken"].as_str().map(str::to_string),
    )
}

/// RULE: this read enforces only the FLOOR of its page size — a `MaxResults` above the
/// ceiling its member's modelled range publishes is served, at the size it asked for, while
/// one below the floor is refused with the clause stating that floor.
///
/// The rows span the floor itself, the published ceiling, one past that ceiling, a page far
/// past it, and the request naming no page size at all; the refused rows are one below the
/// floor and a negative page size.
#[tokio::test]
async fn the_available_patch_page_size_enforces_only_its_floor() {
    let router = router();

    // How many patches the product's published catalogue holds, walked through the pages the
    // read itself serves — so what "a page past the catalogue" means is read off the service.
    let mut total = 0usize;
    let mut token: Option<String> = None;
    loop {
        let mut body = json!({
            "Filters": [{ "Key": "PRODUCT", "Values": [PRODUCT] }],
            "MaxResults": PAGE_SIZE_PUBLISHED_CEILING,
        });
        if let Some(resume) = token.as_deref() {
            body["NextToken"] = json!(resume);
        }
        let (status, response) = call(&router, AVAILABLE_PATCHES, &body).await;
        assert_eq!(
            status, 200,
            "case walking the catalogue: the read must be served, got {status} {response}"
        );
        total += response["Patches"].as_array().map(Vec::len).unwrap_or_default();
        token = response["NextToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert!(
        total > usize::try_from(PAGE_SIZE_PUBLISHED_CEILING).expect("the ceiling fits a usize"),
        "the product's catalogue must hold more patches than the published ceiling, got \
         {total}"
    );

    for (case, max_results) in [
        ("the floor itself", Some(PAGE_SIZE_FLOOR)),
        ("the published ceiling", Some(PAGE_SIZE_PUBLISHED_CEILING)),
        ("one past the published ceiling", Some(PAGE_SIZE_PUBLISHED_CEILING + 1)),
        ("far past the published ceiling", Some(10_000)),
        ("no page size at all", None),
    ] {
        let (patches, next) = page(&router, case, max_results).await;
        let asked = usize::try_from(max_results.unwrap_or(PAGE_SIZE_PUBLISHED_CEILING))
            .expect("a page size of a served row fits a usize");
        assert_eq!(
            patches.len(),
            asked.min(total),
            "case {case}: the page is the size it asked for, up to the catalogue, got \
             {} patches of {total}",
            patches.len()
        );
        assert_eq!(
            next.is_some(),
            asked < total,
            "case {case}: a token is handed out exactly while a patch is still waiting, got \
             {next:?}"
        );
    }

    for (case, max_results) in [
        ("one below the floor", PAGE_SIZE_FLOOR - 1),
        ("a negative page size", -7),
    ] {
        let mut body = json!({ "Filters": [{ "Key": "PRODUCT", "Values": [PRODUCT] }] });
        body["MaxResults"] = json!(max_results);
        let (status, response) = call(&router, AVAILABLE_PATCHES, &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected 400 ValidationException, got {status} {response}"
        );
        let message = error_message(&response);
        assert_eq!(
            message,
            format!(
                "1 validation error detected: Value '{max_results}' at 'maxResults' failed to \
                 satisfy constraint: Member must have value greater than or equal to \
                 {PAGE_SIZE_FLOOR}"
            ),
            "case {case}: the refusal states the floor, got {message:?}"
        );
        assert!(
            response["Patches"].is_null(),
            "case {case}: a refusal reports no patches, got {response}"
        );
    }
}
