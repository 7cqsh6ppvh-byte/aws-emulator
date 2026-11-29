// SPDX-License-Identifier: CC0-1.0

//! End-to-end restJson1 tests for the STATUS LINE and the ENTITY of a success
//! on this service's surface, driven through the real `MultiServiceRouter` so
//! every assertion goes over the wire the SDK speaks.
//!
//! The rule under test: a success is answered from the operation's OUTPUT
//! SHAPE, never from what the call happened to change — an operation whose
//! output targets `smithy.api#Unit` has no output structure to serialize, so it
//! answers HTTP 204 and carries NO entity at all, while an operation with a
//! modelled output structure answers HTTP 200 with that structure serialized,
//! even when the structure declares no members and therefore serializes to an
//! empty JSON object.
//!
//! The rows span that class rather than one recorded call. The Unit-output side
//! is every operation this service models with that output —
//! `smithy_query(query="digest")` reports `TagResource` and `UntagResource` as
//! the only two — each against resources of every kind an ARN of this service
//! addresses, with inputs differing along what the call writes or removes: new
//! pairs, an overwrite of a stored pair, a single pair, several at once, a key
//! the resource carries, a key it does not, and the same call repeated. The
//! structure-output side is the operations whose output structure declares NO
//! members (`smithy_query(query="shape",shape="DeleteLayoutResponse,DeleteTemplateResponse,DeleteFieldResponse,DeleteDomainResponse")`
//! — each a `structure` with an empty member map), which is the nearest case to
//! a Unit output there is, plus the one-member `ListTagsForResourceResponse`.
//!
//! These rows read the response ENTITY — its body BYTES — rather than a parsed
//! body: that is the only way to tell content which is ABSENT from content
//! which is an empty JSON object, and the absence of the body is half of what a
//! no-content answer is.

use serde_json::{json, Value};

use crate::harness::{
    create_case, domain, label, string_at, tags_path, template, Emulator, RawResponse, NO_CONTENT,
};
use crate::layout_lifecycle::{create_layout, text_fields};

/// The status an operation with a modelled output structure answers on success,
/// whatever that structure's members are.
const WITH_BODY: u16 = 200;

/// The region and account every ARN this emulator mints is scoped to: the
/// harness signs for `us-east-1`.
const HOME_REGION: &str = "us-east-1";
const ACCOUNT: &str = "000000000000";

/// A Cases ARN addressing `resource_path` in the home region and account, in
/// the form every create of this service answers.
fn arn_in(resource_path: &str) -> String {
    format!("arn:aws:cases:{HOME_REGION}:{ACCOUNT}:{resource_path}")
}

/// `UntagResource` takes its keys in the query string — `tagKeys` is
/// `@httpQuery("tagKeys")`
/// (`smithy_query(query="operation",operation="UntagResource")`) — one
/// `tagKeys=` parameter per key, and the call is a `DELETE` with no body.
fn untag_path(arn: &str, tag_keys: &[&str]) -> String {
    let mut path = tags_path(arn);
    for (index, key) in tag_keys.iter().enumerate() {
        path.push(if index == 0 { '?' } else { '&' });
        path.push_str("tagKeys=");
        path.push_str(&label(key));
    }
    path
}

/// A tag map as a JSON object, which is how a `Tags` map travels on the wire.
fn tag_body(pairs: &[(&str, &str)]) -> Value {
    let map: serde_json::Map<String, Value> = pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
        .collect();
    json!({ "tags": Value::Object(map) })
}

/// Assert the no-content answer on `response`: the status line and the absence
/// of an entity, which is what a caller branching on a Unit-output success
/// reads.
fn is_no_content(response: &RawResponse, case: &str) {
    assert_eq!(
        response.status, NO_CONTENT,
        "case {case:?}: an operation whose output is Unit must answer HTTP {NO_CONTENT}, got \
         {} with body {:?}",
        response.status,
        String::from_utf8_lossy(&response.body)
    );
    assert!(
        response.body.is_empty(),
        "case {case:?}: a no-content answer carries no entity, got {} byte(s): {:?}",
        response.body.len(),
        String::from_utf8_lossy(&response.body)
    );
}

/// The JSON object an answer with a modelled output structure carries, asserting
/// its status line and that the structure really reached the wire.
fn body_of(response: &RawResponse, case: &str) -> Value {
    assert_eq!(
        response.status, WITH_BODY,
        "case {case:?}: an operation with a modelled output structure must answer HTTP \
         {WITH_BODY}, got {} with body {:?}",
        response.status,
        String::from_utf8_lossy(&response.body)
    );
    assert!(
        !response.body.is_empty(),
        "case {case:?}: a modelled output structure must reach the wire, got an empty entity"
    );
    let parsed: Value = serde_json::from_slice(&response.body).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the entity must be the serialized output structure, got {:?}: {error}",
            String::from_utf8_lossy(&response.body)
        )
    });
    assert!(
        parsed.is_object(),
        "case {case:?}: the entity must be a JSON object, got {parsed:?}"
    );
    parsed
}

/// Every kind of resource an ARN of this service addresses, so a row per kind
/// covers the whole class a tagging call can reach.
struct EveryKind {
    domain_id: String,
    arns: Vec<(&'static str, String)>,
}

/// Create one resource of every kind in a fresh domain and hand back the ARN of
/// each, in the ARN forms the creates answer.
async fn one_of_every_kind(emulator: &Emulator, name: &str) -> EveryKind {
    let domain_id = domain(emulator, name).await;
    let fields = text_fields(emulator, &domain_id, 1).await;
    let field_id = fields[0].clone();
    let template_id = template(
        emulator,
        &domain_id,
        &format!("{name}-template"),
        std::slice::from_ref(&field_id),
    )
    .await;
    let (layout_id, _) = create_layout(
        emulator,
        name,
        &domain_id,
        &format!("{name}-layout"),
        &json!({ "basic": {} }),
    )
    .await;
    let case_id = create_case(emulator, name, &domain_id, &template_id, &field_id).await;
    let related_item = emulator
        .ok(
            name,
            "POST",
            &format!("/domains/{domain_id}/cases/{case_id}/related-items/"),
            json!({ "type": "Comment", "content": { "comment": { "body": "a note", "contentType": "Text/Plain" } } }),
        )
        .await;
    let related_item_id = string_at(&related_item, "relatedItemId", name);

    let arns = vec![
        ("domain", arn_in(&format!("domain/{domain_id}"))),
        (
            "field",
            arn_in(&format!("domain/{domain_id}/field/{field_id}")),
        ),
        (
            "template",
            arn_in(&format!("domain/{domain_id}/template/{template_id}")),
        ),
        (
            "layout",
            arn_in(&format!("domain/{domain_id}/layout/{layout_id}")),
        ),
        ("case", arn_in(&format!("domain/{domain_id}/case/{case_id}"))),
        (
            "related item",
            arn_in(&format!(
                "domain/{domain_id}/case/{case_id}/related-item/{related_item_id}"
            )),
        ),
    ];
    EveryKind { domain_id, arns }
}

#[tokio::test]
async fn every_unit_output_operation_answers_no_content_with_no_entity_whatever_it_changed() {
    let emulator = Emulator::new();
    let resources = one_of_every_kind(&emulator, "success-status-kinds").await;

    for (kind, arn) in &resources.arns {
        // (case, method, path, body) — the two Unit-output operations, with
        // rows differing along what the call changes: a first write, a write
        // that overwrites a stored pair, a write of several pairs at once, a
        // removal of a key the resource carries, of one it does not, of several
        // at once, and of exactly what the row before it already removed.
        let rows: Vec<(&str, &str, String, Option<Value>)> = vec![
            (
                "TagResource writing one new pair",
                "POST",
                tags_path(arn),
                Some(tag_body(&[("team", "support")])),
            ),
            (
                "TagResource overwriting a stored pair",
                "POST",
                tags_path(arn),
                Some(tag_body(&[("team", "platform")])),
            ),
            (
                "TagResource writing several pairs at once",
                "POST",
                tags_path(arn),
                Some(tag_body(&[("env", "prod"), ("owner", "cases"), ("note", "")])),
            ),
            (
                "UntagResource naming a key the resource carries",
                "DELETE",
                untag_path(arn, &["owner"]),
                None,
            ),
            (
                "UntagResource naming a key the resource does not carry",
                "DELETE",
                untag_path(arn, &["never-written"]),
                None,
            ),
            (
                "UntagResource naming several keys at once",
                "DELETE",
                untag_path(arn, &["team", "env"]),
                None,
            ),
            (
                "UntagResource repeating the same removal",
                "DELETE",
                untag_path(arn, &["team", "env"]),
                None,
            ),
        ];

        for (row, method, path, body) in rows {
            let case = format!("{row} on a {kind}");
            let response = emulator.send_raw(method, &path, body).await;
            is_no_content(&response, &case);
        }

        // The contrast that places the rule on the OUTPUT SHAPE rather than on
        // the tagging surface: `ListTagsForResource` addresses the very same
        // resource through the very same path, and because its output is a
        // modelled structure it answers 200 with that structure serialized.
        let case = format!("ListTagsForResource on a {kind}");
        let listed = body_of(&emulator.send_raw("GET", &tags_path(arn), None).await, &case);
        assert!(
            listed.get("tags").is_some(),
            "case {case:?}: the modelled output member must reach the wire, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn a_modelled_output_structure_answers_two_hundred_even_with_no_members() {
    let emulator = Emulator::new();
    let resources = one_of_every_kind(&emulator, "success-status-structures").await;
    let domain_id = resources.domain_id.clone();
    let by_kind = |wanted: &str| -> String {
        resources
            .arns
            .iter()
            .find(|(kind, _)| *kind == wanted)
            .map(|(_, arn)| arn.rsplit('/').next().unwrap_or_default().to_string())
            .unwrap_or_else(|| panic!("no {wanted} was created"))
    };
    let field_id = by_kind("field");
    let template_id = by_kind("template");
    let layout_id = by_kind("layout");
    let case_id = by_kind("case");

    // Each row's output structure declares NO members at all — the nearest a
    // modelled output gets to `smithy.api#Unit` — so each must still answer the
    // with-body status with the empty object that structure serializes to. The
    // deletes run innermost first, so none of them is refused for a resource
    // another still references.
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "DeleteCase",
            "DELETE",
            format!("/domains/{domain_id}/cases/{case_id}"),
        ),
        (
            "DeleteLayout",
            "DELETE",
            format!("/domains/{domain_id}/layouts/{layout_id}"),
        ),
        (
            "DeleteTemplate",
            "DELETE",
            format!("/domains/{domain_id}/templates/{template_id}"),
        ),
        (
            "DeleteField",
            "DELETE",
            format!("/domains/{domain_id}/fields/{field_id}"),
        ),
        ("DeleteDomain", "DELETE", format!("/domains/{domain_id}")),
    ];

    for (case, method, path) in rows {
        let response = emulator.send_raw(method, &path, Some(json!({}))).await;
        let parsed = body_of(&response, case);
        assert_eq!(
            parsed,
            json!({}),
            "case {case:?}: an output structure with no members serializes to an empty object, \
             got {parsed:?}"
        );
    }
}
