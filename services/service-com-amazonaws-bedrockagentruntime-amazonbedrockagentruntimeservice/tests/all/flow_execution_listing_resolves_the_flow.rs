// SPDX-License-Identifier: CC0-1.0

//! What `ListFlowExecutions` (`GET /flows/{flowIdentifier}/executions`) resolves before it
//! reads this plane's execution index.
//!
//! THE RULE UNDER TEST: an index of a flow's executions exists only for a flow that EXISTS, so
//! this listing resolves the flow its path addresses — and the alias of that flow its
//! `flowAliasIdentifier` narrows to, when the request carries one — in the plane that OWNS
//! them, before it reads any execution. A request naming one that plane does not hold is the
//! modelled `ResourceNotFoundException` (HTTP 404,
//! `smithy_query(query="operation",operation="ListFlowExecutions")`) whose message names the
//! TYPE of resource whose lookup failed, and never a successful page: the empty page is the
//! answer for a flow that exists and has started nothing, which is what lets a client tell
//! "this flow does not exist" from "this flow has no executions yet".
//!
//! The table spans what the rule generalises over: which link of the chain does not resolve
//! (the flow, the alias of a flow that does), the FORM each identifier is submitted in (a bare
//! id, the resource's own ARN, an ARN of another account, an alias ARN of another flow),
//! whether the request narrows to an alias at all, whether the flow went missing after its
//! executions were started, and — the contrast every row is read against — a flow that resolves
//! with no executions, with executions over two aliases, and narrowed to each of them.

use serde_json::json;

use crate::agent_and_flow_invocations::{passthrough_definition, DRAFT_VERSION};
use crate::agent_memory::{Emulator, ACCOUNT_KEY, REGION};
// The listing's URI and the accessor for its summaries have ONE owner in this crate
// (`tests/all/flow_node_execution.rs`), so every suite driving `ListFlowExecutions` addresses
// it identically and reads the page out of the same member.
use crate::flow_node_execution::summaries;

/// The resource types this plane's flow surface names in a not-found, spelled the way the
/// build-time model spells the resources themselves (`GetFlow`, `GetFlowAlias`). Spelled here
/// rather than read from the crate, so this suite pins the wire text.
const FLOW: &str = "Flow";

/// See [`FLOW`]: the alias of a flow, which `flowAliasIdentifier` narrows the listing to.
const FLOW_ALIAS: &str = "FlowAlias";

/// The sentence this plane states for a resource a request addressed and nothing resolved.
fn flow_resource_not_found(resource_type: &str) -> String {
    format!("Resource not found, type: {resource_type}")
}

/// A `flowIdentifier` of the modelled bare form (`^[0-9a-zA-Z]{10}$`) this emulator holds no
/// flow for.
const UNHELD_FLOW: &str = "ABCDEFGHIJ";

/// A `flowAliasIdentifier` of the same form no flow here carries.
const UNHELD_ALIAS: &str = "ZYXWVUTSRQ";

/// An account other than the one every ARN this emulator mints carries.
const ANOTHER_ACCOUNT: &str = "210987654321";

/// The ARN form of `flowIdentifier` the modelled pattern admits, in `account`.
fn flow_arn(account: &str, flow_id: &str) -> String {
    format!("arn:aws:bedrock:{REGION}:{account}:flow/{flow_id}")
}

/// The ARN form of `flowAliasIdentifier` the modelled pattern admits, in `account`.
fn alias_arn(account: &str, flow_id: &str, alias_id: &str) -> String {
    format!("arn:aws:bedrock:{REGION}:{account}:flow/{flow_id}/alias/{alias_id}")
}

/// What one row of the table expects of the listing.
#[derive(Debug)]
enum Expected {
    /// The listing is refused as a not-found naming this resource type.
    NotFound(&'static str),
    /// The listing is served, carrying this many summaries.
    Page(usize),
}

/// RULE: the flow — and the alias the request narrows to — is resolved in the plane that owns
/// it before any execution is read, so an unheld one is the modelled 404 naming that resource
/// type while a flow that resolves is served its own executions, an empty page included.
#[tokio::test]
async fn a_listing_resolves_the_flow_before_it_reads_the_execution_index() {
    let emulator = Emulator::new();
    let setup = "the chain a listing resolves";

    // A flow with executions, over two of its aliases.
    let (held_flow, _, held_alias, held_alias_arn) = emulator
        .executable_flow(setup, "listing-resolution-flow", passthrough_definition())
        .await;
    let (sibling_alias, _) = emulator
        .create_named_flow_alias(setup, &held_flow, "sibling-alias", DRAFT_VERSION)
        .await;
    for (on_alias, name) in [
        (&held_alias, "first-run"),
        (&held_alias, "second-run"),
        (&sibling_alias, "sibling-run"),
    ] {
        let reply = emulator
            .start_flow_execution(
                &held_flow,
                on_alias,
                "FlowInput",
                json!({ "data": name }),
                Some(name),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup: the start of {name:?} must be served, got {} {}",
            reply.status,
            reply.json(setup)
        );
    }

    // A flow that resolves and has started nothing: the empty page belongs to it.
    let (empty_flow, _, empty_alias, _) = emulator
        .executable_flow(setup, "listing-empty-flow", passthrough_definition())
        .await;

    // A flow whose executions were started and whose flow was then DELETED through the
    // build-time plane's own `DeleteFlow`: the executions are still in this plane's store, so
    // this row is what shows the listing resolves the flow in state at the instant of the call
    // rather than trusting the shape of the identifier.
    let (gone_flow, _, gone_alias, _) = emulator
        .executable_flow(setup, "listing-deleted-flow", passthrough_definition())
        .await;
    let reply = emulator
        .start_flow_execution(
            &gone_flow,
            &gone_alias,
            "FlowInput",
            json!({ "data": "orphaned" }),
            Some("orphaned-run"),
        )
        .await;
    assert_eq!(
        reply.status,
        200,
        "setup: the start on the flow to be deleted must be served, got {} {}",
        reply.status,
        reply.json(setup)
    );
    let deleted = emulator
        .bedrock(
            ACCOUNT_KEY,
            "DELETE",
            &format!("/flows/{gone_flow}/?skipResourceInUseCheck=true"),
            None,
        )
        .await;
    assert_eq!(
        deleted.status,
        200,
        "setup: DeleteFlow must answer 200, got {} {}",
        deleted.status,
        deleted.json(setup)
    );

    // (case, flowIdentifier, the alias the listing narrows to, what the listing owes)
    let rows: Vec<(&str, String, Option<String>, Expected)> = vec![
        (
            "a bare flow id nothing created",
            UNHELD_FLOW.to_string(),
            None,
            Expected::NotFound(FLOW),
        ),
        (
            "that same flow id, narrowed to an alias another flow does carry",
            UNHELD_FLOW.to_string(),
            Some(held_alias.clone()),
            Expected::NotFound(FLOW),
        ),
        (
            "a flow ARN naming a flow nothing created",
            flow_arn(engine::EMULATOR_ACCOUNT_ID, UNHELD_FLOW),
            None,
            Expected::NotFound(FLOW),
        ),
        (
            "a flow ARN of another account, for a flow this one holds",
            flow_arn(ANOTHER_ACCOUNT, &held_flow),
            None,
            Expected::NotFound(FLOW),
        ),
        (
            "a flow deleted after its executions were started",
            gone_flow.clone(),
            None,
            Expected::NotFound(FLOW),
        ),
        (
            "that deleted flow, narrowed to the alias its executions ran on",
            gone_flow.clone(),
            Some(gone_alias.clone()),
            Expected::NotFound(FLOW),
        ),
        (
            "a flow the plane holds, narrowed to an alias it does not carry",
            held_flow.clone(),
            Some(UNHELD_ALIAS.to_string()),
            Expected::NotFound(FLOW_ALIAS),
        ),
        (
            "an alias ARN naming another flow than the path does",
            empty_flow.clone(),
            Some(held_alias_arn.clone()),
            Expected::NotFound(FLOW_ALIAS),
        ),
        (
            "an alias ARN of another account, for an alias this one holds",
            held_flow.clone(),
            Some(alias_arn(ANOTHER_ACCOUNT, &held_flow, &held_alias)),
            Expected::NotFound(FLOW_ALIAS),
        ),
        (
            "a flow the plane holds that has started nothing",
            empty_flow.clone(),
            None,
            Expected::Page(0),
        ),
        (
            "that flow, narrowed to an alias it does carry",
            empty_flow.clone(),
            Some(empty_alias.clone()),
            Expected::Page(0),
        ),
        (
            "a flow whose executions ran over two of its aliases",
            held_flow.clone(),
            None,
            Expected::Page(3),
        ),
        (
            "that flow, narrowed to the alias two of them ran on",
            held_flow.clone(),
            Some(held_alias.clone()),
            Expected::Page(2),
        ),
        (
            "that flow, narrowed to its sibling alias",
            held_flow.clone(),
            Some(sibling_alias.clone()),
            Expected::Page(1),
        ),
        (
            "that flow by its own alias ARN",
            held_flow.clone(),
            Some(held_alias_arn.clone()),
            Expected::Page(2),
        ),
    ];

    for (case, flow, alias, expected) in rows {
        let listed = emulator
            .list_flow_executions(&flow, alias.as_deref(), "")
            .await;
        match expected {
            Expected::NotFound(resource_type) => {
                assert_eq!(
                    (
                        listed.status,
                        listed.error_code(case),
                        listed.message(case)
                    ),
                    (
                        404,
                        "ResourceNotFoundException".to_string(),
                        flow_resource_not_found(resource_type)
                    ),
                    "case {case:?} ({flow}, {alias:?}): expected the not-found naming the \
                     {resource_type} the lookup failed on, got {} {}",
                    listed.status,
                    listed.json(case)
                );
            }
            Expected::Page(size) => {
                let body = listed.json(case);
                assert_eq!(
                    (listed.status, summaries(case, &body).len()),
                    (200, size),
                    "case {case:?} ({flow}, {alias:?}): expected the {size} execution(s) this \
                     listing reports, got {} {body}",
                    listed.status
                );
            }
        }
    }
}

/// RULE: what the REQUEST has to satisfy on its own is decided before the flow is resolved, so
/// a page size past the one this listing accepts is the modelled `ValidationException` (400)
/// even for a flow nothing created — while a cursor, which only this plane's own execution
/// index can have issued, is decoded after the flow resolves, so an unheld flow is still the
/// 404 whatever token the request carries.
///
/// The rows span both sides of each ordering: the same query against a flow the plane holds and
/// against one it does not.
#[tokio::test]
async fn a_request_fault_is_decided_before_the_flow_and_a_cursor_after_it() {
    let emulator = Emulator::new();
    let setup = "the order a listing judges one request in";
    let (held_flow, _, held_alias, _) = emulator
        .executable_flow(setup, "listing-order-flow", passthrough_definition())
        .await;

    /// The sentence a `maxResults` past the page size this listing accepts is refused with,
    /// as the suite pinning that bound spells it
    /// (`tests/all/flow_execution_listing_page_size.rs`).
    fn above_the_accepted_page_size(requested: i32, maximum: i32) -> String {
        format!(
            "1 validation error detected: Value '{requested}' at 'maxResults' failed to satisfy \
             constraint: Member must have value less than or equal to {maximum}"
        )
    }

    /// The largest `maxResults` this listing accepts.
    const ACCEPTED_CEILING: i32 = 50;

    /// The one sentence every listing of this service states for a cursor it did not issue
    /// (`tests/all/invalid_pagination_token.rs`).
    const INVALID_NEXT_TOKEN: &str = "Next token for pagination is invalid";

    /// One listing this suite drives, and the refusal the rule requires of it.
    struct Row {
        case: &'static str,
        /// The flow the listing addresses.
        flow: String,
        /// The alias it narrows to, where it narrows to one.
        narrowing: Option<String>,
        /// The query members it carries beside the narrowing.
        query: String,
        status: u16,
        code: &'static str,
        /// The whole message, which is fixed text for the class in every row.
        message: String,
    }

    let past_the_page_size = format!("&maxResults={}", ACCEPTED_CEILING + 1);
    let unissued_cursor = "&nextToken=not-a-cursor-this-listing-issued".to_string();
    let above = above_the_accepted_page_size(ACCEPTED_CEILING + 1, ACCEPTED_CEILING);
    let rows = vec![
        Row {
            case: "a page size past the accepted maximum, on a flow nothing created",
            flow: UNHELD_FLOW.to_string(),
            narrowing: None,
            query: past_the_page_size.clone(),
            status: 400,
            code: "ValidationException",
            message: above.clone(),
        },
        Row {
            case: "the same page size on a flow the plane holds",
            flow: held_flow.clone(),
            narrowing: None,
            query: past_the_page_size.clone(),
            status: 400,
            code: "ValidationException",
            message: above.clone(),
        },
        Row {
            case: "that page size beside an alias the flow does not carry",
            flow: held_flow.clone(),
            narrowing: Some(UNHELD_ALIAS.to_string()),
            query: past_the_page_size.clone(),
            status: 400,
            code: "ValidationException",
            message: above.clone(),
        },
        Row {
            case: "a cursor this listing never issued, on a flow nothing created",
            flow: UNHELD_FLOW.to_string(),
            narrowing: None,
            query: unissued_cursor.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            message: flow_resource_not_found(FLOW),
        },
        Row {
            case: "that cursor beside an alias the flow does not carry",
            flow: held_flow.clone(),
            narrowing: Some(UNHELD_ALIAS.to_string()),
            query: unissued_cursor.clone(),
            status: 404,
            code: "ResourceNotFoundException",
            message: flow_resource_not_found(FLOW_ALIAS),
        },
        Row {
            case: "that cursor on a flow the plane holds",
            flow: held_flow.clone(),
            narrowing: None,
            query: unissued_cursor.clone(),
            status: 400,
            code: "ValidationException",
            message: INVALID_NEXT_TOKEN.to_string(),
        },
    ];

    for Row {
        case,
        flow,
        narrowing,
        query,
        status,
        code,
        message,
    } in rows
    {
        let listed = emulator
            .list_flow_executions(&flow, narrowing.as_deref(), &query)
            .await;
        assert_eq!(
            (
                listed.status,
                listed.error_code(case),
                listed.message(case)
            ),
            (status, code.to_string(), message),
            "case {case:?}: expected the {code} of this class, got {} {}",
            listed.status,
            listed.json(case)
        );
    }

    // The control: the same listing with neither fault is served, so the refusals above are
    // about what each row carried and not about the listing refusing every call.
    let listed = emulator
        .list_flow_executions(&held_flow, Some(&held_alias), "")
        .await;
    let body = listed.json(setup);
    assert_eq!(
        (listed.status, summaries(setup, &body).len()),
        (200, 0),
        "case {setup:?}: a flow that resolves and has started nothing is an empty page, got {} \
         {body}",
        listed.status
    );
}
