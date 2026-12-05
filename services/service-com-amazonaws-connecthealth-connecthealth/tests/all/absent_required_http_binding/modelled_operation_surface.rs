// SPDX-License-Identifier: CC0-1.0

//! Every operation the refreshed model binds is SERVED by this crate, end to end over
//! HTTP, on the method and URI template the model gives it.
//!
//! Declared as a child module of the suite whose RULE it widens — a request on a route
//! this model binds is that operation's request, never a report that the operation is not
//! implemented — because `tests/all.rs` is this crate's declaration list and the merge
//! gate refuses a fix that edits it; migrating the crate to the `automod` layout removes
//! that file and is a change of its own rather than part of this one.
//!
//! RULE: a service serves exactly the operations its model binds. A request sent on a
//! bound operation's own method and URI, carrying the members the model makes both
//! `@required` and request-observable (`@httpQuery`, `@httpHeader`), is claimed by this
//! service and resolved to one of its own operations, so it is answered by that operation
//! — its modelled success or one of its modelled failures — and never by either signal
//! that stands for "nothing serves this": the framework's unrouted `501 NotImplemented`,
//! whose sentence names the request's METHOD and PATH, and the scaffold channel's `501`
//! (`src/scaffolded.rs`), whose sentence names an operation nobody has written.
//!
//! Neither half of the chain is visible in a compile: the claim matches the request's
//! resolved route key against this service's signing name
//! (`crate::service::EmulatedService::can_handle`) and the resolution matches the method
//! and URI against the generated routing table, which a model update re-renders. A
//! refreshed model that adds an operation nobody wired up builds, and passes every other
//! suite, while answering that operation with one of those two signals — which is what
//! this suite is here to catch.
//!
//! The rows are the model's own bound surface, read out of the model document rather than
//! written here, so a refreshed model extends the table with no edit. They differ along
//! what the rule generalises over: the method (GET, POST, DELETE), the path space, the
//! number of `@httpLabel`s the URI carries, whether the operation's required members are
//! bound to the query string or to headers, and whether the addressed resource exists.
//!
//! That the forbidden signal is reachable at all is pinned by this suite's parent
//! (`only_an_absent_required_member_turns_a_routing_failure_into_a_refusal`), which
//! asserts the unrouted `501 NotImplemented` for four requests that address no route of
//! this service — so a row passing here is not passing because the signal is
//! unobservable.

use serde_json::{json, Value};

use super::{encoded_label, message_of};
use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};

/// This service's Smithy model, so the surface under test is the model's own rather than a
/// copy of it that can drift.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-connecthealth-connecthealth.json"
));

/// The Region every request of this suite is signed for.
const REGION: &str = "us-east-1";

/// How many operations this model is known to bind
/// (`smithy_query(query="list_operations",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`).
/// Asserted as a LOWER bound on what the walk below finds, so a walk that silently stopped
/// finding operations cannot pass for a surface that is served.
const KNOWN_OPERATION_COUNT: usize = 23;

/// A value for one request-observable member. A route is decided on the PRESENCE of a
/// required query key or header, never on its value, and a value the member's own type
/// cannot read is refused after the route resolves — which is still an answer from this
/// service.
const PRESENT: &str = "1";

/// The wire error code the router answers when no registered service claims a request.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The sentence the framework answers a claimed request that matched no entry in the
/// service's routing table with: the operation it names is the request's method and path.
fn unrouted(method: &str, path: &str) -> String {
    format!("operation {method} {path} is not implemented in this emulator")
}

/// The sentence one of this service's own scaffolded operations would answer with
/// (`crate::scaffolded::NotImplemented::new`), split either side of the operation it names.
const SCAFFOLD_PREFIX: &str = "operation ";
/// See [`SCAFFOLD_PREFIX`].
const SCAFFOLD_SUFFIX: &str = " is scaffolded but not implemented in this emulator";

/// The operation a scaffold signal names, or `None` for any other answer.
fn scaffolded_operation(message: &str) -> Option<&str> {
    message
        .strip_prefix(SCAFFOLD_PREFIX)?
        .strip_suffix(SCAFFOLD_SUFFIX)
}

/// One operation the model binds to this service.
#[derive(Debug)]
struct Bound {
    /// The operation's shape name.
    name: String,
    /// Its `@http` method.
    method: String,
    /// Its `@http` URI template, labels unfilled.
    template: String,
    /// The wire names of its input members that are both `@required` and `@httpQuery`.
    required_query: Vec<String>,
    /// The wire names of its input members that are both `@required` and `@httpHeader`.
    required_headers: Vec<String>,
}

/// The wire names of `shape`'s members that are both `@required` and bound to a header, and
/// of those bound to a query parameter.
fn required_bindings(shape: &Value) -> (Vec<String>, Vec<String>) {
    let mut headers = Vec::new();
    let mut query = Vec::new();
    for (member, declared) in shape["members"].as_object().into_iter().flatten() {
        let traits = &declared["traits"];
        if traits.get("smithy.api#required").is_none() {
            continue;
        }
        let wire_name = |trait_id: &str| {
            traits[trait_id]
                .as_str()
                .unwrap_or(member.as_str())
                .to_string()
        };
        if traits.get("smithy.api#httpHeader").is_some() {
            headers.push(wire_name("smithy.api#httpHeader"));
        } else if traits.get("smithy.api#httpQuery").is_some() {
            query.push(wire_name("smithy.api#httpQuery"));
        }
    }
    (headers, query)
}

/// Every operation this model binds to the service, in the order the service shape lists
/// them: that `operations` list is the whole bound surface, because this model declares no
/// resource shapes to bind one through a lifecycle instead.
fn bound_operations() -> Vec<Bound> {
    let model: Value = serde_json::from_str(MODEL).expect("this service's Smithy model parses");
    let shapes = model["shapes"]
        .as_object()
        .expect("the model declares shapes")
        .clone();
    let service = shapes
        .values()
        .find(|shape| shape["type"] == "service")
        .expect("the model declares a service shape");
    assert!(
        shapes
            .values()
            .all(|shape| shape["type"] != json!("resource")),
        "this model declares no resource shape, so the service's own operations list is \
         the whole bound surface"
    );

    service["operations"]
        .as_array()
        .expect("the service shape binds operations")
        .iter()
        .map(|binding| {
            let target = binding["target"]
                .as_str()
                .expect("an operation binding names its target");
            let operation = &shapes[target];
            let http = &operation["traits"]["smithy.api#http"];
            let named = |member: &str| {
                http[member]
                    .as_str()
                    .unwrap_or_else(|| panic!("{target} binds an @http {member}"))
                    .to_string()
            };
            let input = operation["input"]["target"]
                .as_str()
                .unwrap_or_else(|| panic!("{target} names an input shape"));
            let (required_headers, required_query) = required_bindings(&shapes[input]);
            Bound {
                name: target.rsplit('#').next().unwrap_or(target).to_string(),
                method: named("method"),
                template: named("uri"),
                required_query,
                required_headers,
            }
        })
        .collect()
}

/// The resources every row addresses: one live domain, one of its subscriptions, and that
/// domain's ARN.
struct Addressable {
    domain_id: String,
    subscription_id: String,
    domain_arn: String,
}

/// What one `@httpLabel` carries, by the member name the template spells.
///
/// A label is filled with a value of the shape the model declares for that member — a live
/// resource where this suite holds one, and otherwise a well-formed identifier nothing
/// holds, so the request reaches the operation and is answered by it rather than refused at
/// the boundary for a label it could not read. The patterns come from
/// `smithy_query(query="shape",shape="DomainId,SubscriptionId,DatasetId,JobId,ScribeSessionId",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`.
fn label_value(member: &str, addressable: &Addressable) -> String {
    match member {
        "domainId" => addressable.domain_id.clone(),
        "subscriptionId" => addressable.subscription_id.clone(),
        // `resourceArn` is an ARN in one path segment, encoded the way the tagging suites
        // address one.
        "resourceArn" => encoded_label(&addressable.domain_arn),
        // `DatasetId`: length 1..64, pattern `^[a-z0-9]{1,64}$`.
        "datasetId" => "a0".repeat(8),
        // `JobId`: length 1..36, and `ScribeSessionId`: length 36..36 in the 8-4-4-4-12
        // hex form.
        "jobId" | "sessionId" => "00000000-0000-4000-8000-000000000000".to_string(),
        other => panic!("the model binds a label this suite has no value for: {other:?}"),
    }
}

/// `template` with every `@httpLabel` filled in, so the request addresses the route the
/// template describes.
fn request_path(template: &str, addressable: &Addressable) -> String {
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        filled.push_str(&rest[..open]);
        let close = rest[open..]
            .find('}')
            .unwrap_or_else(|| panic!("the label opened in {template:?} is closed"))
            + open;
        let member = rest[open + 1..close].trim_end_matches('+');
        filled.push_str(&label_value(member, addressable));
        rest = &rest[close + 1..];
    }
    filled.push_str(rest);
    filled
}

/// Stand up one emulator and the resources the rows address.
async fn addressable(emulator: &Emulator) -> Addressable {
    let created = emulator.create_domain(&json!({ "name": "clinic" })).await;
    let domain_id = string_at(&created, "domainId");
    let domain_arn = string_at(&created, "arn");
    let subscription_id = emulator.create_subscription(&domain_id).await;
    Addressable {
        domain_id,
        subscription_id,
        domain_arn,
    }
}

#[tokio::test]
async fn every_operation_the_model_binds_is_claimed_and_served_by_this_service() {
    let operations = bound_operations();
    assert!(
        operations.len() >= KNOWN_OPERATION_COUNT,
        "the walk must find every operation the model binds, expected at least \
         {KNOWN_OPERATION_COUNT}, got {} ({:?})",
        operations.len(),
        operations
            .iter()
            .map(|bound| bound.name.as_str())
            .collect::<Vec<_>>()
    );

    let emulator = Emulator::new(REGION);
    let addressable = addressable(&emulator).await;

    for bound in &operations {
        let path = request_path(&bound.template, &addressable);
        let case = format!("{} {} {path}", bound.name, bound.method);

        let mut target = path.clone();
        for key in &bound.required_query {
            let separator = if target.contains('?') { '&' } else { '?' };
            target.push(separator);
            target.push_str(key);
            target.push('=');
            target.push_str(PRESENT);
        }
        let mut headers: Vec<(&str, &str)> = vec![("content-type", "application/json")];
        for name in &bound.required_headers {
            headers.push((name.as_str(), PRESENT));
        }
        // An empty JSON document is the one body that can be built for every operation
        // alike: it names no member, so what comes back is decided by the operation's own
        // modelled input — and whatever that is, it is an answer from this service.
        let body = match bound.method.as_str() {
            "POST" | "PUT" | "PATCH" => b"{}".to_vec(),
            _ => Vec::new(),
        };

        let response = emulator
            .send_bytes(&bound.method, &target, &headers, body)
            .await;
        let status = response.status().as_u16();
        let answer: Value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };

        assert!(
            !(status == 404 && error_code(&answer) == UNKNOWN_SERVICE),
            "case {case:?}: this service must claim a request on a route its model binds, \
             got {status} with {answer}"
        );
        let message = message_of(&answer);
        assert_ne!(
            message,
            unrouted(&bound.method, &path),
            "case {case:?}: the request must resolve to the operation the model binds to \
             this route, got {status} with {answer}"
        );
        assert_eq!(
            scaffolded_operation(&message),
            None,
            "case {case:?}: every operation this model binds is implemented, so none may \
             answer the scaffold channel, got {status} with {answer}"
        );
        assert_ne!(
            status, 501,
            "case {case:?}: a bound operation answers its own result or one of its modelled \
             failures, never a 501, got {status} with {answer}"
        );
    }
}
