// SPDX-License-Identifier: CC0-1.0

//! WHICH messages of a mapped Amazon SQS queue an `exists` filter admits, asserted through
//! the function's own run: the handler of a real deployment package forwards every record it
//! is handed to a second queue, so a body read back off that queue is a message that really
//! reached a running handler and a body missing from it is one no invocation was made for.
//!
//! RULE: `exists` is the one matcher of the event-pattern language that asks about a field's
//! PRESENCE, and it is decided on LEAF nodes alone — "exists matching works on the presence
//! or absence of a field in the JSON of the event ... exists matching only works on leaf
//! nodes. It does not work on intermediate nodes". So a field matches `{"exists": true}`
//! exactly when the event carries a leaf under it — a scalar value, or an array holding one —
//! and matches `{"exists": false}` exactly when it carries none: a field whose value is an
//! object, an array holding nothing but objects, or no value at all is a node the matcher
//! finds nothing at, exactly like a field the event never named.
//!
//! On a QUEUE source the message a record was built for leaves the queue either way: the
//! admitted one when the invocation it was handed to succeeded, the rejected one because
//! nothing else would ever take it — so a rejected message is DELETED without the function
//! ever seeing it.
//!
//! The rows differ along what the rule generalises over: what the named field holds (a string,
//! a boolean, a number, `null`, an object, an array of scalars, an array of objects, an empty
//! array) and whether the field is there at all, each asserted under both `exists: true` and
//! `exists: false` — the two halves of one decision — with the field named one level inside a
//! JSON body, so the clause reaches a member that is itself nested.
//!
//! The harness — the router with Lambda and Amazon SQS on one engine, the queue fixture, the
//! function whose package runs and the reader of the sink queue — is the shared one in
//! `event_source_mappings.rs`, so this suite drives the same wire as every other over this
//! surface.
//!
//! Nothing here waits out a span of its own choosing and nothing races the background poller:
//! this suite takes the store's poll claim and MAKES each pass itself ([`DrivenPolling`]), so a
//! pass has happened when the call that made it answers. The suite RUNS handlers, so it takes
//! this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, create_mapping, create_queue, create_running_function,
    driven_router_with_queues, forwarded_records, queue_held, send_message, DrivenPolling,
    STATE_ENABLED,
};

/// The `VisibilityTimeout` every source queue hides a delivered batch for, and the `Timeout`
/// of the function it maps onto: a queue only maps onto a function it outlasts, so the two are
/// the same span.
const ATTEMPT_SECONDS: i64 = 10;

/// How long this suite gives the sink queue to hand over the records the passes already made:
/// the passes are awaited, so what is left is the receive of messages that are already on the
/// queue. Patience and not a weakened expectation — every assertion below is unchanged.
const SINK_BUDGET: Duration = Duration::from_secs(30);

/// How many passes a row's messages may take to leave their queue, per message sent.
///
/// A count of PASSES and not a span: one pass takes a batch, filters it and hands the admitted
/// messages over, so a row needs one — this is the room above that, for a pass whose
/// invocation had to wait for its share of the run capacity and was retried.
const PASSES_PER_MESSAGE: usize = 4;

/// The one function every mapping of this suite invokes.
const FUNCTION: &str = "esm-exists-fn";

/// The handler that function runs: it forwards each record it is handed, verbatim, to the
/// queue its environment names, so what this suite reads back is the record a running handler
/// was given.
const FORWARDING_HANDLER: &str = r#"
import json
import os

import boto3

SINK_URL = os.environ["SINK_URL"]


def lambda_handler(event, context):
    client = boto3.client("sqs")
    forwarded = []
    for record in event["Records"]:
        client.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(record))
        forwarded.append(record["messageId"])
    return {"forwarded": forwarded}
"#;

/// The member of the body the filters of this suite name, one level inside it.
const FIELD: &str = "leaf";

/// One body: the value the named field holds — `None` for a body that does not name the field
/// at all — and whether the event carries a LEAF under it.
struct Case {
    case: &'static str,
    held: Option<Value>,
    carries_leaf: bool,
}

/// The table. Every body also carries a marker naming its own case, so a forwarded record
/// belongs to exactly one row of exactly one mapping.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a string",
            held: Some(json!("shipped")),
            carries_leaf: true,
        },
        Case {
            // A value a presence test must not read as absence: the field is there, carrying
            // a leaf that happens to be false.
            case: "the boolean false",
            held: Some(json!(false)),
            carries_leaf: true,
        },
        Case {
            case: "the number zero",
            held: Some(json!(0)),
            carries_leaf: true,
        },
        Case {
            case: "the empty string",
            held: Some(json!("")),
            carries_leaf: true,
        },
        Case {
            // A member carrying no value at all: there is no leaf at the path the clause
            // names, so the matcher finds nothing there.
            case: "null",
            held: Some(json!(null)),
            carries_leaf: false,
        },
        Case {
            case: "an array of scalars",
            held: Some(json!(["red", "blue"])),
            carries_leaf: true,
        },
        Case {
            // The intermediate node: the field is a parent of other fields, so there is no
            // leaf at the path the clause names.
            case: "an object",
            held: Some(json!({ "inner": "shipped" })),
            carries_leaf: false,
        },
        Case {
            case: "an array of objects",
            held: Some(json!([{ "inner": "shipped" }])),
            carries_leaf: false,
        },
        Case {
            case: "an empty array",
            held: Some(json!([])),
            carries_leaf: false,
        },
        Case {
            case: "no such field at all",
            held: None,
            carries_leaf: false,
        },
    ]
}

/// The body one case sends to the queue of the mapping whose clause asks for `asked`.
fn body(case: &Case, asked: bool) -> String {
    let mut document = json!({ "row": format!("exists-{asked}-{}", case.case) });
    if let Some(held) = case.held.clone() {
        document[FIELD] = held;
    }
    document.to_string()
}

/// Make passes until every source queue of `sources` is empty, or until `passes` have been
/// made: a message leaves its queue because the filter rejected it or because the invocation
/// it was handed to succeeded, so an empty queue is the whole of what the rule owes.
async fn drain_the_sources(
    router: &MultiServiceRouter,
    driven: &mut DrivenPolling,
    sources: &[String],
    passes: usize,
) -> Vec<u32> {
    let mut held: Vec<u32> = Vec::new();
    for _ in 0..passes {
        driven.poll_once().await;
        held.clear();
        for url in sources {
            held.push(queue_held(router, "the source queues", url).await);
        }
        if held.iter().all(|count| *count == 0) {
            break;
        }
    }
    held
}

/// RULE: `{"exists": true}` admits exactly the messages whose body carries a LEAF under the
/// named field, `{"exists": false}` exactly the messages whose body carries none, and every
/// other message is deleted from the queue without the function being invoked for it.
#[tokio::test]
async fn an_exists_filter_admits_exactly_the_bodies_carrying_a_leaf() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let cases = cases();
    let (router, mut driven) = driven_router_with_queues();
    let (sink_url, _) = create_queue(&router, "the sink", "esm-exists-sink", &json!({})).await;
    create_running_function(
        &router,
        "the forwarding function",
        FUNCTION,
        FORWARDING_HANDLER,
        ATTEMPT_SECONDS,
        &json!({ "SINK_URL": sink_url }),
    )
    .await;

    // One queue and one mapping per half of the decision, each polling for the same function,
    // and every case's body sent to both.
    let mut sources: Vec<String> = Vec::new();
    let mut admitted: BTreeSet<String> = BTreeSet::new();
    let mut sent = 0usize;
    for asked in [true, false] {
        let case = format!("exists: {asked}");
        let (url, arn) = create_queue(
            &router,
            &case,
            &format!("esm-exists-source-{asked}"),
            &json!({ "VisibilityTimeout": ATTEMPT_SECONDS.to_string() }),
        )
        .await;
        let created = create_mapping(
            &router,
            &json!({
                "FunctionName": FUNCTION,
                "EventSourceArn": arn,
                "BatchSize": 10,
                "Enabled": true,
                "FilterCriteria": {
                    "Filters": [{
                        "Pattern": json!({ "body": { FIELD: [{ "exists": asked }] } })
                            .to_string(),
                    }],
                },
            }),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: CreateEventSourceMapping answered {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        await_mapping_state(&router, &case, &uuid, STATE_ENABLED).await;

        for row in &cases {
            let body = body(row, asked);
            send_message(&router, row.case, &url, &body, None).await;
            sent += 1;
            // `exists: true` admits the bodies carrying a leaf; `exists: false` admits
            // exactly the others.
            if row.carries_leaf == asked {
                admitted.insert(body);
            }
        }
        sources.push(url);
    }

    // The passes this suite makes are the whole of what the mappings do: every queue comes to
    // hold nothing, because the filter removed what it rejected and the invocations consumed
    // what it admitted.
    let held = drain_the_sources(
        &router,
        &mut driven,
        &sources,
        sent.saturating_mul(PASSES_PER_MESSAGE),
    )
    .await;
    assert!(
        held.iter().all(|count| *count == 0),
        "every source queue must be left holding nothing — the filter removes what it rejects \
         and an invocation consumes what it admits — got {held:?} message(s) held"
    );

    // And the handler was invoked with exactly the bodies the rule admits: a rejected one
    // reaching it would be a record here, and an admitted one missing would be an invocation
    // never made.
    let records = forwarded_records(&router, &sink_url, admitted.len(), SINK_BUDGET).await;
    let delivered: BTreeSet<String> = records.keys().cloned().collect();
    let leaked: Vec<&String> = delivered.difference(&admitted).collect();
    let missing: Vec<&String> = admitted.difference(&delivered).collect();
    assert!(
        leaked.is_empty() && missing.is_empty(),
        "an exists filter admits exactly the bodies carrying a leaf under the named field: \
         leaked {leaked:?}, missing {missing:?}"
    );
}
