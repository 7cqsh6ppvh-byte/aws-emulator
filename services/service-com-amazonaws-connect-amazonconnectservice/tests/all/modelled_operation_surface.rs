// SPDX-License-Identifier: CC0-1.0

//! Every operation the model snapshot binds is REACHABLE: the emulator claims the
//! request and resolves it to one of this service's own operations.
//!
//! RULE: a service serves exactly the operations its model binds — a request sent on a
//! bound operation's own HTTP method and URI, carrying the members the model makes both
//! `@required` and request-observable (`@httpQuery`, `@httpHeader`), is claimed by that
//! service and resolved to one of the operations that route names, so it is answered by an
//! operation of this service (its own `NotImplemented` for one that is still a scaffold,
//! or whatever its handler answers) and never by one of the two signals that stand for
//! "nothing serves this": the router's `404 UnknownService`, returned when no registered
//! service claims the request, and the framework's unrouted `501 NotImplemented`, whose
//! sentence names the request's METHOD and PATH rather than an operation.
//!
//! The rule is worth a suite of its own because both halves of the reachability chain are
//! rendered from the model and neither is visible in a compile: the claim is a match of
//! the request's first URI path segment against the segments the model publishes
//! (`crate::service::EmulatedService::can_handle`), and the resolution is a match of the
//! method and URI against the generated routing table. A snapshot that adds an operation
//! in a path space the claim does not cover, or that leaves an operation out of the
//! routing table, builds and passes every other suite while answering that operation with
//! one of those two signals.
//!
//! The rows come from the snapshot itself rather than from a list written here, so the
//! table spans the whole bound surface and a refreshed snapshot extends it with no edit:
//! every operation, on every method and URI template the model gives it.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::harness::Connect;

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the table is taken from the model rather than from a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-connect-amazonconnectservice.json"
));

/// What one `@httpLabel` carries in the rows below.
///
/// The `8-4-4-4-12` hex form this service's identifiers take, which satisfies the
/// identifier patterns the model puts on most labels and collides with no static URI
/// segment, so a row addresses the route its own template describes. A label the model
/// constrains otherwise is refused at the request boundary — which is an answer from this
/// service, so the rule still holds for it.
const LABEL: &str = "11111111-2222-3333-4444-555555555555";

/// The `x-amzn-errortype` the ROUTER answers when no registered service claims a request.
const UNKNOWN_SERVICE: &str = "UnknownService";

/// The sentence the framework answers a claimed request that matched no entry in the
/// service's routing table with: the operation it names is the request's method and path.
fn unrouted(method: &str, path: &str) -> String {
    format!("operation {method} {path} is not implemented in this emulator")
}

/// The sentence one of this service's own scaffolded operations answers with
/// (`crate::scaffolded::NotImplemented`), split either side of the operation it names.
const SCAFFOLD_PREFIX: &str = "operation ";
/// See [`SCAFFOLD_PREFIX`].
const SCAFFOLD_SUFFIX: &str = " is scaffolded but not implemented in this emulator";

/// The operation a scaffold signal names, or `None` for any other answer.
fn scaffolded_operation(message: &str) -> Option<&str> {
    message
        .strip_prefix(SCAFFOLD_PREFIX)?
        .strip_suffix(SCAFFOLD_SUFFIX)
}

/// The explanatory text of an answered error, under either spelling of the member this
/// service's shapes and the framework's synthetic ones use.
fn message_of(body: &Value) -> String {
    for key in ["message", "Message"] {
        if let Some(text) = body.get(key).and_then(Value::as_str) {
            return text.to_string();
        }
    }
    String::new()
}

/// One operation the model binds to the service: the HTTP method and URI template it
/// carries, and the request-observable members the router needs on the wire before the
/// route is a legal target for the request at all — the input members that are both
/// `@required` and bound to a query parameter or a header
/// (`vendor/smithy-schema-server`'s `RequiredBinding`).
struct Bound {
    name: String,
    method: String,
    template: String,
    required_query: Vec<String>,
    required_headers: Vec<String>,
}

/// The wire names of `shape`'s members that are both `@required` and bound to a header,
/// and of those bound to a query parameter. A member carrying both binds as a header, as
/// the generated routing table reads it.
fn required_bindings(shape: &Value) -> (Vec<String>, Vec<String>) {
    let mut headers = Vec::new();
    let mut query = Vec::new();
    let Some(members) = shape["members"].as_object() else {
        return (headers, query);
    };
    for (member, declared) in members {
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

/// Every operation the snapshot's service shape binds, read off the model: the service's
/// `operations` list, and each named operation's `@http` method and URI. This model
/// declares no resource shapes, so that list is the whole bound surface.
fn bound_operations(model: &Value) -> Vec<Bound> {
    let shapes = model["shapes"]
        .as_object()
        .expect("the snapshot carries a shapes object");
    let service = shapes
        .values()
        .find(|shape| shape["type"] == "service")
        .expect("the snapshot declares a service shape");
    service["operations"]
        .as_array()
        .expect("the service shape binds operations")
        .iter()
        .map(|binding| {
            let target = binding["target"]
                .as_str()
                .expect("an operation binding names its target");
            let http = &shapes[target]["traits"]["smithy.api#http"];
            let named = |member: &str| {
                http[member]
                    .as_str()
                    .unwrap_or_else(|| panic!("{target} binds an @http {member}"))
                    .to_string()
            };
            let input = shapes[target]["input"]["target"]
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

/// The URI template with every `@httpLabel` — greedy or not — filled in, so the request
/// addresses the route the template describes. Any literal query string the template
/// carries is left as the model wrote it.
fn request_uri(template: &str) -> String {
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        filled.push_str(&rest[..open]);
        let close = rest[open..]
            .find('}')
            .unwrap_or_else(|| panic!("the label opened in {template:?} is closed"))
            + open;
        filled.push_str(LABEL);
        rest = &rest[close + 1..];
    }
    filled.push_str(rest);
    filled
}

/// A value for one request-observable member. The router decides a route on the PRESENCE
/// of a required query key or header, never on its value, and a value the member's own
/// type cannot read is refused after the route is resolved — which is still an answer from
/// this service.
const PRESENT: &str = "1";

/// The operations sharing one method and URI template. The snapshot suppresses
/// `HttpUriConflict`, so two operations may describe the same route; a request on that
/// route resolves to one of them, and which one is the routing table's business rather
/// than this rule's.
fn by_route(operations: &[Bound]) -> BTreeMap<(&str, &str), Vec<&str>> {
    let mut routes: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for bound in operations {
        routes
            .entry((bound.method.as_str(), bound.template.as_str()))
            .or_default()
            .push(bound.name.as_str());
    }
    routes
}

/// RULE: every operation the model binds is claimed by this service and resolved to one of
/// its own operations — never answered with `404 UnknownService` and never with the
/// framework's unrouted `501`, whose sentence names a method and a path instead of an
/// operation.
///
/// The rows are the whole bound surface, read off the snapshot: they differ along the
/// method, the URI path space, the number of labels the URI carries and whether the
/// operation is implemented or still a scaffold.
#[tokio::test]
async fn every_modelled_operation_is_claimed_and_routed() {
    let model: Value = serde_json::from_str(SNAPSHOT).expect("the model snapshot parses");
    let operations = bound_operations(&model);
    assert!(
        operations.len() > 1,
        "the snapshot binds a surface to walk, got {} operations",
        operations.len()
    );
    let routes = by_route(&operations);
    let connect = Connect::new();

    for bound in &operations {
        let case = format!("{} {} {}", bound.name, bound.method, bound.template);
        let filled = request_uri(&bound.template);
        let path = filled.split('?').next().unwrap_or(filled.as_str()).to_string();
        let mut uri = filled;
        for key in &bound.required_query {
            let separator = if uri.contains('?') { '&' } else { '?' };
            uri.push(separator);
            uri.push_str(key);
            uri.push('=');
            uri.push_str(PRESENT);
        }
        let headers: Vec<(String, String)> = bound
            .required_headers
            .iter()
            .map(|name| (name.clone(), PRESENT.to_string()))
            .collect();
        let body = matches!(bound.method.as_str(), "POST" | "PUT" | "PATCH").then(|| json!({}));
        let answer = connect
            .send_answer_with_headers(&bound.method, &uri, &headers, body)
            .await;

        assert!(
            !(answer.status == 404 && answer.error_code == UNKNOWN_SERVICE),
            "case {case:?}: expected this service to claim the request, got {} {} {}",
            answer.status,
            answer.error_code,
            answer.body
        );
        let message = message_of(&answer.body);
        assert_ne!(
            message,
            unrouted(&bound.method, &path),
            "case {case:?}: expected the request to resolve to a modelled operation, got \
             {} {} {}",
            answer.status,
            answer.error_code,
            answer.body
        );
        if let Some(routed) = scaffolded_operation(&message) {
            let siblings = &routes[&(bound.method.as_str(), bound.template.as_str())];
            assert!(
                siblings.contains(&routed),
                "case {case:?}: expected the route to resolve to one of {siblings:?}, got \
                 {routed:?}"
            );
        }
    }
}

/// The discriminator for the rule above: both signals it forbids are reachable, so a row
/// that passes cannot be passing because the signal is unobservable.
///
/// The rows differ along WHICH half of the reachability chain the request leaves: a first
/// path segment the model publishes no operation under is claimed by no service at all
/// (`404 UnknownService`), while a path inside a published segment that names no modelled
/// route is claimed and then answered with the framework's unrouted `501`, whose sentence
/// names the method and the path.
#[tokio::test]
async fn both_unreachable_signals_are_observable() {
    let connect = Connect::new();

    for (case, method, path) in [
        ("a path space this service publishes nothing under", "GET", "/not-a-connect-path"),
        ("a second one", "POST", "/zzz-nothing-here/child"),
    ] {
        let answer = connect.send_answer(method, path, None).await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, UNKNOWN_SERVICE,
            "case {case:?}: expected error code {UNKNOWN_SERVICE}, got {:?}",
            answer.error_code
        );
    }

    for (case, method, path) in [
        (
            "an unmodelled child of a published segment",
            "GET",
            "/instance/11111111-2222-3333-4444-555555555555/no-such-thing",
        ),
        ("an unmodelled method on a published segment", "PATCH", "/instance"),
    ] {
        let answer = connect.send_answer(method, path, None).await;
        let actual = message_of(&answer.body);
        assert_eq!(
            answer.status, 501,
            "case {case:?}: expected HTTP 501, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            actual,
            unrouted(method, path),
            "case {case:?}: expected the unrouted sentence, got {actual:?}"
        );
        assert!(
            scaffolded_operation(&actual).is_none(),
            "case {case:?}: the unrouted sentence names no operation, got {actual:?}"
        );
    }
}
