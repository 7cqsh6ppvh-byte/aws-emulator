// SPDX-License-Identifier: CC0-1.0

//! What this service REFUSES about the shape of a request, and what it serves instead, over
//! the input-validation rules this suite pins:
//!
//! 1. **A tag write's clauses state the member and the requirement and nothing of what the
//!    caller sent**, whichever constraint of whichever tag the request broke — while an
//!    operation that quotes its values still quotes them, so the decision belongs to the
//!    operation rather than to the `Tag` shape they both carry.
//! 2. **A `Tags` list past the length the modelled `TagList` admits is refused for that
//!    member's own bound**, whatever the resource it was addressed to — while the documented
//!    number of tags a RESOURCE holds is the merge's own refusal, `TooManyTagsError`, which
//!    writes none of the tags it refused.
//! 3. **A `Context` key outside the band its key shape holds one to is refused for that
//!    band**, naming the map member and the whole band, ahead of everything else the put is
//!    judged by — the inventory TYPE the context was stated for included.
//! 4. **A parameter filter naming a tag key and NO value searches for that key's presence**,
//!    so the parameters carrying that tag key are served; a filter on a property of the
//!    parameter still needs a value to compare.
//! 5. **A `NextToken` the service never issued is refused with the error CODE alone**, over
//!    every paginated read that hands one out — and a token a read DID issue resumes it.
//! 6. **A member the model bounds by its LENGTH is refused at that bound and served inside
//!    it**, over the two members whose bound this issue reported unenforced — the values a
//!    deprecated parameter filter searches for, and the data type a parameter write declares.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — and every resource a case reads was created by a call
//! of this suite, so an answer that is not computed from persisted state cannot pass.
//!
//! The rows of each table span what its rule generalises over — which constraint class the
//! value broke, which member carried it, how far past a bound a count is, which resource type
//! a tag write addresses, which key a filter names, which operation a token was handed to —
//! rather than the single request a recorded unit happened to make.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_inventory::register;
use crate::parameter_store::{
    call, error_code, error_message, router, router_with_engine, REGION,
};

/// How many tags one resource may carry (`AddTagsToResource`'s own doc: "Most resources can
/// have a maximum of 50 tags").
const MAX_TAGS: usize =
    service_com_amazonaws_ssm_amazonssm::state::tagging::MAX_TAGS_PER_RESOURCE;

/// How many tags an AUTOMATION may carry (the same doc's one exception: "Automations can have
/// a maximum of 5 tags").
#[allow(dead_code)]
const MAX_AUTOMATION_TAGS: usize =
    service_com_amazonaws_ssm_amazonssm::state::automation::MAX_TAGS_PER_AUTOMATION;

/// The longest `Tags` list the model admits for a tag write
/// (`smithy_query(query="shape", shape="TagList")`: `length 0..1000`), written out here
/// rather than read from the crate so the bound itself is what the assertions check.
const MAX_TAG_LIST: usize = 1000;

/// The band `InventoryItemContentContext`'s KEY shape is held to
/// (`smithy_query(query="shape", shape="InventoryItemContentContext")`: the key targets
/// `AttributeName`, `length 1..64`), written out here rather than read from the crate so the
/// bounds themselves are what the assertions check.
const MIN_CONTEXT_KEY: usize = 1;

/// See [`MIN_CONTEXT_KEY`].
const MAX_CONTEXT_KEY: usize = 64;

/// A managed node id of the 17-character EC2 form the modelled `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// The whole message a refusal over ONE broken constraint carries.
fn one_violation(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// `n` tags whose keys and values are legal, so a case about the COUNT breaks nothing else.
fn tags(n: usize) -> Value {
    tags_named("key", n)
}

/// The same, under a key prefix of the caller's choosing, so one case's tags are keys another
/// case's resource does not already hold.
fn tags_named(prefix: &str, n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|index| json!({ "Key": format!("{prefix}{index:05}"), "Value": "held" }))
            .collect(),
    )
}

/// `PutParameter` of a `String` parameter carrying `tags`.
async fn put_parameter(router: &MultiServiceRouter, name: &str, tags: &Value) {
    let (status, response) = call(
        router,
        "PutParameter",
        &json!({ "Name": name, "Type": "String", "Value": "a value", "Tags": tags }),
    )
    .await;
    assert_eq!(
        status, 200,
        "PutParameter {name} must succeed, got {status} {response}"
    );
}

/// RULE 1: every clause of a tag write states the member and the requirement alone, whichever
/// constraint of whichever tag of the list was broken — and the sibling `PutParameter`, which
/// carries the SAME `Tag` shape, quotes what it refused.
#[tokio::test]
async fn a_tag_writes_clauses_state_no_value() {
    let router = router();
    put_parameter(&router, "/Rules/Tagged", &json!([])).await;

    let long_key = "k".repeat(129);
    let long_value = "v".repeat(257);
    // (case, the tags the write carries, the clause the refusal states)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a key carrying a character the tag character set does not admit",
            json!([{ "Key": "cost#centre", "Value": "v" }]),
            "Value at 'tags.1.member.key' failed to satisfy constraint: Member must satisfy \
             regular expression pattern: ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$"
                .to_string(),
        ),
        (
            "the same character in the VALUE of a later tag",
            json!([
                { "Key": "owner", "Value": "dba" },
                { "Key": "cost", "Value": "cost#42" },
            ]),
            "Value at 'tags.2.member.value' failed to satisfy constraint: Member must satisfy \
             regular expression pattern: ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$"
                .to_string(),
        ),
        (
            "a key short of its floor",
            json!([{ "Key": "", "Value": "v" }]),
            "Value at 'tags.1.member.key' failed to satisfy constraint: Member must have \
             length greater than or equal to 1"
                .to_string(),
        ),
        (
            "a key past its ceiling",
            json!([{ "Key": long_key, "Value": "v" }]),
            "Value at 'tags.1.member.key' failed to satisfy constraint: Member must have \
             length less than or equal to 128"
                .to_string(),
        ),
        (
            "a value past its ceiling",
            json!([{ "Key": "owner", "Value": long_value }]),
            "Value at 'tags.1.member.value' failed to satisfy constraint: Member must have \
             length less than or equal to 256"
                .to_string(),
        ),
    ];

    for (case, carried, clause) in rows {
        let (status, response) = call(
            &router,
            "AddTagsToResource",
            &json!({
                "ResourceType": "Parameter",
                "ResourceId": "/Rules/Tagged",
                "Tags": carried,
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let expected = one_violation(&clause);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The SAME tag shape on an operation that quotes its values: the decision belongs to the
    // operation, so a parameter write states the value it refused.
    let (status, response) = call(
        &router,
        "PutParameter",
        &json!({
            "Name": "/Rules/Quoting",
            "Type": "String",
            "Value": "a value",
            "Tags": [{ "Key": "cost#centre", "Value": "v" }],
        }),
    )
    .await;
    let stated = error_message(&response);
    let expected = one_violation(
        "Value 'cost#centre' at 'tags.1.member.key' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$",
    );
    assert_eq!(
        (status, stated.as_str()),
        (400, expected.as_str()),
        "case \"the same shape on an operation that quotes\": expected {expected:?}, got \
         {status} {response}"
    );
}

/// RULE 2: the `Tags` a write carries are held to the length the MODELLED `TagList` admits,
/// stated as that member's own bound by the boundary walk, while the documented number of tags
/// a RESOURCE holds is the merge's own refusal — `TooManyTagsError`, which writes none of the
/// tags it refused.
#[tokio::test]
async fn one_request_carries_at_most_the_tags_a_resource_holds() {
    let router = router();

    // The clause a list past the modelled bound is refused with: the member, that bound, and
    // nothing of what the caller sent.
    let expected = one_violation(&format!(
        "Value at 'tags' failed to satisfy constraint: Member must have length less than or \
         equal to {MAX_TAG_LIST}"
    ));

    // (case, the resource type, the id to tag, how many tags the request carries)
    let rows: Vec<(&str, &str, &str, usize)> = vec![
        (
            "one past the modelled bound, on a parameter",
            "Parameter",
            "/Rules/Bulk",
            MAX_TAG_LIST + 1,
        ),
        (
            "far past it, on the same type",
            "Parameter",
            "/Rules/Bulk",
            MAX_TAG_LIST + 37,
        ),
        (
            "one past it, on an automation",
            "Automation",
            "example-c160-4567-8519-012345abcde",
            MAX_TAG_LIST + 1,
        ),
        (
            "one past it, on a document nobody created",
            "Document",
            "ADocumentNobodyCreated",
            MAX_TAG_LIST + 1,
        ),
    ];

    for (case, resource_type, resource_id, carried) in rows {
        // Refused whatever the resource holds: none of these ids has anything tagged under it,
        // and none of them names a resource at all, because the member is judged before the
        // resource is resolved.
        let (status, response) = call(
            &router,
            "AddTagsToResource",
            &json!({
                "ResourceType": resource_type,
                "ResourceId": resource_id,
                "Tags": tags(carried),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: past the member's bound is refused for the member, got {status} \
             {response}"
        );
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // Exactly the documented maximum a resource holds is SERVED, and the resource then carries
    // them — the member's own bound is the modelled one, well past it.
    put_parameter(&router, "/Rules/AtTheBound", &json!([])).await;
    let (status, response) = call(
        &router,
        "AddTagsToResource",
        &json!({
            "ResourceType": "Parameter",
            "ResourceId": "/Rules/AtTheBound",
            "Tags": tags(MAX_TAGS),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"exactly the maximum\": must be served, got {status} {response}"
    );
    let (status, listed) = call(
        &router,
        "ListTagsForResource",
        &json!({ "ResourceType": "Parameter", "ResourceId": "/Rules/AtTheBound" }),
    )
    .await;
    assert_eq!(
        (status, listed["TagList"].as_array().map(Vec::len)),
        (200, Some(MAX_TAGS)),
        "case \"exactly the maximum\": the resource must carry them, got {listed}"
    );

    // And a request INSIDE the member's bound that would take a resource past the maximum its
    // own TYPE holds is the other refusal — the merge's, which writes nothing.
    for (case, carried) in [
        ("one tag past the maximum the resource already holds", 1),
        ("a request of its own past that maximum", MAX_TAGS + 1),
    ] {
        let (status, response) = call(
            &router,
            "AddTagsToResource",
            &json!({
                "ResourceType": "Parameter",
                "ResourceId": "/Rules/AtTheBound",
                "Tags": tags_named("more", carried),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "TooManyTagsError"),
            "case {case:?}: expected the merge's own refusal, got {status} {response}"
        );
        let (status, listed) = call(
            &router,
            "ListTagsForResource",
            &json!({ "ResourceType": "Parameter", "ResourceId": "/Rules/AtTheBound" }),
        )
        .await;
        assert_eq!(
            (status, listed["TagList"].as_array().map(Vec::len)),
            (200, Some(MAX_TAGS)),
            "case {case:?}: a refused merge writes none of its tags, got {listed}"
        );
    }
}

/// RULE 3: a `Context` key outside the band its key shape holds one to is refused for that
/// band, naming the map member and the whole band — ahead of the inventory TYPE the context
/// was stated for, and of the node the put was addressed to.
#[tokio::test]
async fn a_context_key_outside_its_band_is_refused_for_that_band() {
    let (router, engine) = router_with_engine();
    // No call of this service registers a managed node, so the one the puts below are
    // addressed to is seeded through the engine the router reads.
    register(&engine, REGION, NODE);

    let item = |context: Value| {
        json!({
            "InstanceId": NODE,
            "Items": [{
                "TypeName": "Custom:RackLocation",
                "SchemaVersion": "1.0",
                "CaptureTime": "2026-11-24T08:15:30Z",
                "Content": [{ "RackLocation": "Bay B/Row 4" }],
                "Context": context,
            }],
        })
    };
    let keyed = |key: String| -> Value {
        let mut context = serde_json::Map::new();
        context.insert(key, json!("v"));
        Value::Object(context)
    };

    let expected = one_violation(&format!(
        "Value at 'items.1.member.context' failed to satisfy constraint: Map keys must \
         satisfy constraint: [Member must have length less than or equal to {MAX_CONTEXT_KEY}, \
         Member must have length greater than or equal to {MIN_CONTEXT_KEY}]"
    ));

    // (case, the context the item carries)
    let rows: Vec<(&str, Value)> = vec![
        (
            "a key one character past the ceiling",
            keyed("k".repeat(MAX_CONTEXT_KEY + 1)),
        ),
        (
            "a key far past the ceiling",
            keyed("k".repeat(MAX_CONTEXT_KEY * 4)),
        ),
        (
            "a key short of the floor",
            keyed(String::new()),
        ),
    ];
    for (case, context) in rows {
        let (status, response) = call(&router, "PutInventory", &item(context)).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {response}"
        );
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // A key AT either published bound is inside the band, so the put is judged by what it
    // states next — the type's own refusal of a context, which is the claim about the
    // inventory TYPE rather than about the key's length.
    for (case, key) in [
        ("a key at the ceiling", "k".repeat(MAX_CONTEXT_KEY)),
        ("a key at the floor", "k".repeat(MIN_CONTEXT_KEY)),
    ] {
        let (status, response) = call(&router, "PutInventory", &item(keyed(key))).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "UnsupportedInventoryItemContextException"),
            "case {case:?}: a key inside the band is judged by the inventory type instead, \
             got {status} {response}"
        );
    }
}

/// RULE 4: a parameter filter naming a tag KEY and no value searches for that key's presence,
/// so every parameter carrying that tag key is served whatever its value — while a filter on a
/// property of the parameter still needs a value to compare against.
#[tokio::test]
async fn a_tag_filter_with_no_value_searches_for_the_keys_presence() {
    let router = router();
    put_parameter(
        &router,
        "/Rules/Released",
        &json!([{ "Key": "release", "Value": "2024" }]),
    )
    .await;
    put_parameter(
        &router,
        "/Rules/ReleasedToo",
        &json!([{ "Key": "release", "Value": "" }]),
    )
    .await;
    put_parameter(
        &router,
        "/Rules/Unreleased",
        &json!([{ "Key": "owner", "Value": "dba" }]),
    )
    .await;

    // (case, the filters, the parameter names the read must report)
    let rows: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "a tag key carrying no value at all",
            json!([{ "Key": "tag:release" }]),
            vec!["/Rules/Released", "/Rules/ReleasedToo"],
        ),
        (
            "a tag key nothing carries",
            json!([{ "Key": "tag:nobody" }]),
            vec![],
        ),
        (
            "the other tag key, which another parameter carries",
            json!([{ "Key": "tag:owner" }]),
            vec!["/Rules/Unreleased"],
        ),
        (
            "the same key WITH the value it carries, which still narrows by the value",
            json!([{ "Key": "tag:release", "Values": ["2024"] }]),
            vec!["/Rules/Released"],
        ),
    ];

    for (case, filters, expected) in rows {
        let (status, response) = call(
            &router,
            "DescribeParameters",
            &json!({ "ParameterFilters": filters }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a tag-key filter is served, got {status} {response}"
        );
        let mut reported: Vec<String> = response["Parameters"]
            .as_array()
            .map(|parameters| {
                parameters
                    .iter()
                    .filter_map(|parameter| parameter["Name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        reported.sort();
        let mut wanted: Vec<String> = expected.iter().map(|name| (*name).to_string()).collect();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected {wanted:?}, got {reported:?}"
        );
    }

    // A filter on a PROPERTY of the parameter has nothing to compare without a value, so it
    // is still refused.
    for (case, key) in [
        ("the name of a parameter", "Name"),
        ("its type", "Type"),
        ("its tier", "Tier"),
    ] {
        let (status, response) = call(
            &router,
            "DescribeParameters",
            &json!({ "ParameterFilters": [{ "Key": key }] }),
        )
        .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "InvalidFilterValue"),
            "case {case:?}: a property filter carrying no value is refused, got {status} \
             {response}"
        );
    }

    // An ABSENT value list states a predicate; an EMPTY one is a list shorter than the modelled
    // floor of the member it was sent for, which is a different claim and the shape's own
    // refusal.
    let (status, response) = call(
        &router,
        "DescribeParameters",
        &json!({ "ParameterFilters": [{ "Key": "tag:release", "Values": [] }] }),
    )
    .await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case \"an empty value list\": expected the member's own floor to refuse it, got \
         {status} {response}"
    );
}

/// RULE 5: a `NextToken` the service never issued is refused with the error CODE alone — the
/// message carries no sentence — over every paginated read that hands one out, and a token a
/// read DID hand out resumes that read.
#[tokio::test]
async fn an_unissued_next_token_is_refused_with_the_code_alone() {
    let router = router();

    // (case, the operation, the rest of its request, the code it refuses with)
    let reads: Vec<(&str, &str, Value, &str)> = vec![
        (
            "the document listing",
            "ListDocuments",
            json!({}),
            "InvalidNextToken",
        ),
        (
            "the automation execution report",
            "DescribeAutomationExecutions",
            json!({}),
            "InvalidNextToken",
        ),
        (
            "the automation step report",
            "DescribeAutomationStepExecutions",
            json!({ "AutomationExecutionId": "99999999-8888-7777-6666-555555555555" }),
            "InvalidNextToken",
        ),
        (
            "the maintenance window listing, whose refusal travels through the shape channel",
            "DescribeMaintenanceWindows",
            json!({}),
            "ValidationException",
        ),
        (
            "the maintenance window execution listing",
            "DescribeMaintenanceWindowExecutions",
            json!({ "WindowId": "mw-00000000000000000" }),
            "ValidationException",
        ),
    ];

    // One row per way a value is not a token this service minted: a word, a value shaped like
    // a name this service's own positions are spelled with, hexadecimal text of a plausible
    // length, and a token of another read's scope.
    let unissued = [
        ("a word", "halfway"),
        ("a name of the form a position carries", "AWS-RunShellScript"),
        ("hexadecimal text nothing minted", &"ab".repeat(32)),
        ("a value of no shape at all", "page 2 please"),
    ];

    for (case, operation, request, code) in &reads {
        for (token_case, token) in &unissued {
            let mut body = request.clone();
            body["NextToken"] = json!(token);
            let (status, response) = call(&router, operation, &body).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, *code),
                "case {case:?} with {token_case:?}: expected 400 {code}, got {status} \
                 {response}"
            );
            let stated = error_message(&response);
            assert_eq!(
                stated, "",
                "case {case:?} with {token_case:?}: the refusal states the code alone, got \
                 {stated:?}"
            );
        }
    }

    // The token the document listing DOES hand out resumes it: the page after the first
    // reports the documents the first did not, and nothing it did.
    let (status, first) = call(&router, "ListDocuments", &json!({ "MaxResults": 1 })).await;
    assert_eq!(
        status, 200,
        "case \"the first page\": must be served, got {status} {first}"
    );
    let token = first["NextToken"]
        .as_str()
        .expect("a listing with more documents behind it hands out a token")
        .to_string();
    let first_names: Vec<String> = reported_documents(&first);
    let (status, second) = call(
        &router,
        "ListDocuments",
        &json!({ "MaxResults": 1, "NextToken": token }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the page the token resumes\": must be served, got {status} {second}"
    );
    let second_names = reported_documents(&second);
    assert_eq!(
        second_names.len(),
        1,
        "case \"the page the token resumes\": one document per page, got {second:?}"
    );
    assert!(
        second_names.iter().all(|name| !first_names.contains(name)),
        "case \"the page the token resumes\": expected the documents the first page did not \
         report, got {second_names:?} after {first_names:?}"
    );
}

/// RULE 6: a member the model bounds by its LENGTH is refused one past that bound, with the
/// bound stated, and served at it — over the deprecated parameter filter's value COUNT and the
/// data type a parameter write declares, the two members this issue reported unenforced.
#[tokio::test]
async fn a_length_bounded_member_is_refused_past_its_bound_and_served_at_it() {
    let router = router();

    /// The count bound the model declares for the values a filter searches for
    /// (`smithy_query(query="shape", shape="ParametersFilterValueList")`: `length 1..50`).
    const MAX_FILTER_VALUES: usize = 50;

    /// The length bound the model declares for a parameter's data type
    /// (`smithy_query(query="shape", shape="ParameterDataType")`: `length 0..128`).
    const MAX_DATA_TYPE: usize = 128;

    let values = |count: usize| -> Value {
        Value::Array((0..count).map(|index| json!(format!("v{index}"))).collect())
    };

    // One past the COUNT bound of the deprecated filter's values, and one past the CURRENT
      // filter's, since the two carry the same bound under value shapes of their own.
    for (case, member, body) in [
        (
            "the deprecated filter's values",
            "filters",
            json!({ "Filters": [{ "Key": "Name", "Values": values(MAX_FILTER_VALUES + 1) }] }),
        ),
        (
            "the current filter's values",
            "parameterFilters",
            json!({
                "ParameterFilters": [
                    { "Key": "Name", "Values": values(MAX_FILTER_VALUES + 1) },
                ],
            }),
        ),
    ] {
        let (status, response) = call(&router, "DescribeParameters", &body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: one value past the count bound is refused, got {status} {response}"
        );
        let stated = error_message(&response);
        let tail = format!(
            "at '{member}.1.member.values' failed to satisfy constraint: Member must have \
             length less than or equal to {MAX_FILTER_VALUES}"
        );
        assert!(
            stated.ends_with(&tail),
            "case {case:?}: expected a clause ending {tail:?}, got {stated:?}"
        );
    }

    // At the bound the read is served, so the refusal is about the count rather than about
    // the member.
    let (status, response) = call(
        &router,
        "DescribeParameters",
        &json!({ "Filters": [{ "Key": "Name", "Values": values(MAX_FILTER_VALUES) }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the count at the bound\": must be served, got {status} {response}"
    );

    // The data type a parameter write declares: one character past its ceiling is refused
    // naming that member and that bound, and the value AT the ceiling is stored.
    let (status, response) = call(
        &router,
        "PutParameter",
        &json!({
            "Name": "/Rules/DataTypePast",
            "Type": "String",
            "Value": "a value",
            "DataType": "d".repeat(MAX_DATA_TYPE + 1),
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case \"a data type past its ceiling\": must be refused, got {status} {response}"
    );
    let stated = error_message(&response);
    let tail = format!(
        "at 'dataType' failed to satisfy constraint: Member must have length less than or \
         equal to {MAX_DATA_TYPE}"
    );
    assert!(
        stated.ends_with(&tail),
        "case \"a data type past its ceiling\": expected a clause ending {tail:?}, got \
         {stated:?}"
    );
    let at_the_bound = "d".repeat(MAX_DATA_TYPE);
    let (status, response) = call(
        &router,
        "PutParameter",
        &json!({
            "Name": "/Rules/DataTypeAtTheBound",
            "Type": "String",
            "Value": "a value",
            "DataType": at_the_bound,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a data type at its ceiling\": must be served, got {status} {response}"
    );
    // And what the write stored is what a later read reports, so the bound is about the length
    // rather than about the member being there at all.
    let (status, described) = call(
        &router,
        "DescribeParameters",
        &json!({
            "ParameterFilters": [
                { "Key": "Name", "Values": ["/Rules/DataTypeAtTheBound"] },
            ],
        }),
    )
    .await;
    assert_eq!(
        (status, described["Parameters"][0]["DataType"].as_str()),
        (200, Some(at_the_bound.as_str())),
        "case \"a data type at its ceiling\": the read must report what was stored, got \
         {described}"
    );
    // The parameter the refused write named was never created.
    let (status, refused) = call(
        &router,
        "GetParameter",
        &json!({ "Name": "/Rules/DataTypePast" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ParameterNotFound"),
        "case \"a data type past its ceiling\": the refused write must store nothing, got \
         {status} {refused}"
    );
}

/// The names one `ListDocuments` page reports.
fn reported_documents(page: &Value) -> Vec<String> {
    page["DocumentIdentifiers"]
        .as_array()
        .map(|reported| {
            reported
                .iter()
                .filter_map(|document| document["Name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
