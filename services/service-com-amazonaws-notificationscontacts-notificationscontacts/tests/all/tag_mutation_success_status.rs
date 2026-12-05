// SPDX-License-Identifier: CC0-1.0

//! The SUCCESS STATUS and the framing of this service's tag mutations, `TagResource`
//! and `UntagResource`, driven over the production `MultiServiceRouter` so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! RULE: an operation answers the `@http` success code its model STATES; where the model
//! leaves that code defaulted, the success status is this service's own, and it is 204 No
//! Content with zero body bytes — stating the length it has — for an answer whose response
//! structure carries no members and so leaves a caller nothing to parse, and the
//! protocol's defaulted 200 otherwise. Both halves are needed, and together they pick out
//! the two tag mutations and nothing else of this service: `ListTagsForResource` leaves
//! its code defaulted too, but its output carries members; `DeleteEmailContact`,
//! `ActivateEmailContact` and `SendActivationCode` have member-less outputs, but 200 is
//! the code their model STATES; `CreateEmailContact`'s model states 201; and the readers
//! state 200.
//!
//! The rule covers the whole class of tag mutations, not one request shape, so the rows
//! below vary along what it generalises over — how many pairs the write carries, whether
//! a removed key is stored or absent, the key and value sizes the modelled `TagKey` and
//! `TagValue` bounds admit, the alphabet, and how often the same call is repeated — and
//! the status is asserted for every row.
//!
//! Model source:
//! `smithy_query(query="operation",operation="TagResource,UntagResource,ListTagsForResource,CreateEmailContact,GetEmailContact,ListEmailContacts,DeleteEmailContact,ActivateEmailContact,SendActivationCode",model_path="services/service-com-amazonaws-notificationscontacts-notificationscontacts/smithy-model/com-amazonaws-notificationscontacts-notificationscontacts.json")`
//! — the two tag mutations and `ListTagsForResource` carry `"codeDefaulted": true` on their
//! `http` binding while every other operation states a code, and `output` is empty for the
//! tag mutations, the delete, the activation and the send. The last test below reads both
//! properties out of the shipped model rather than restating them as a table.
//!
//! What the two operations DO to the tag set — the merge, the removal, the bound and the
//! 404 — is owned by `resource_tag_writes.rs`; this suite owns the status alone. The
//! harness is the one `email_contacts.rs` builds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::email_contacts::{
    activate, call, call_http, create, create_ok, delete, emulator, get, issued_code, label, list,
    send_code, unknown_arn, Emulator,
};
use crate::resource_tag_writes::{query_value, TAG_MUTATION_SUCCESS_STATUS};
use crate::resource_tags::{
    create_tagged, list_tags, pair, tag_map, tags_ok, MAX_TAG_KEY_LEN, MAX_TAG_VALUE_LEN,
    TAGGING_NOT_FOUND_CODE, TAGGING_NOT_FOUND_STATUS,
};

/// One row of the status table: the pairs `TagResource` writes onto a contact that
/// already carries `stored`, and the keys `UntagResource` then names.
struct StatusCase {
    what: &'static str,
    stored: BTreeMap<String, String>,
    written: BTreeMap<String, String>,
    removed: Vec<String>,
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// The table. Rows differ in how many pairs the write carries (none, one, many), whether
/// the removal names a stored key or one that was never there, the key and value sizes
/// the modelled bounds admit (`TagKey` 1..128, `TagValue` 0..256), and the alphabet.
fn status_table() -> Vec<StatusCase> {
    let long_key = "k".repeat(MAX_TAG_KEY_LEN);
    let long_value = "v".repeat(MAX_TAG_VALUE_LEN);
    vec![
        StatusCase {
            what: "an empty tag map onto an untagged contact, removing a key never stored",
            stored: BTreeMap::new(),
            written: BTreeMap::new(),
            removed: keys(&["never-stored"]),
        },
        StatusCase {
            what: "one pair written and the same key removed",
            stored: BTreeMap::new(),
            written: tag_map([pair("team", "infra")]),
            removed: keys(&["team"]),
        },
        StatusCase {
            what: "several pairs written, one of them removed",
            stored: tag_map([pair("env", "dev")]),
            written: tag_map([
                pair("team", "infra"),
                pair("env", "prod"),
                pair("owner", "on-call"),
            ]),
            removed: keys(&["env"]),
        },
        StatusCase {
            what: "a write that only replaces values, and a removal naming absent keys",
            stored: tag_map([pair("team", "infra")]),
            written: tag_map([pair("team", "platform")]),
            removed: keys(&["absent-a", "absent-b"]),
        },
        StatusCase {
            what: "a key at the TagKey maximum and a value at the TagValue maximum",
            stored: BTreeMap::new(),
            written: tag_map([(long_key.clone(), long_value)]),
            removed: vec![long_key],
        },
        StatusCase {
            what: "an empty value, the TagValue minimum, and a one-character key",
            stored: BTreeMap::new(),
            written: tag_map([pair("retired", ""), pair("k", "short")]),
            removed: keys(&["retired"]),
        },
        StatusCase {
            what: "keys and values carrying punctuation and non-ascii text",
            stored: tag_map([pair("cost:center", "eu-west/1")]),
            written: tag_map([
                pair("cost:center", "eu-west/42"),
                pair("équipe", "naïve value"),
                pair("spaced key", "spaced value"),
            ]),
            removed: keys(&["équipe", "spaced key"]),
        },
        StatusCase {
            what: "fifty pairs written and every one of them removed",
            stored: BTreeMap::new(),
            written: (0..50)
                .map(|n| pair(&format!("key-{n:03}"), &format!("value-{n:03}")))
                .collect(),
            removed: (0..50).map(|n| format!("key-{n:03}")).collect(),
        },
    ]
}

/// `POST /tags/{arn}` — `TagResource`, as the WHOLE response, so the status, the body
/// bytes and the headers can all be asserted.
async fn tag_http(
    em: &Emulator,
    arn: &str,
    tags: &BTreeMap<String, String>,
) -> http::Response<bytes::Bytes> {
    let mut map = Map::new();
    for (key, value) in tags {
        map.insert(key.clone(), json!(value));
    }
    let body = json!({ "tags": Value::Object(map) });
    call_http(em, "POST", &format!("/tags/{}", label(arn)), Some(&body)).await
}

/// `DELETE /tags/{arn}?tagKeys=…` — `UntagResource`, as the whole response. `tagKeys` is
/// an `@httpQuery` list, so each key travels as its own repeated parameter.
async fn untag_http(em: &Emulator, arn: &str, names: &[String]) -> http::Response<bytes::Bytes> {
    let query: Vec<String> = names
        .iter()
        .map(|name| format!("tagKeys={}", query_value(name)))
        .collect();
    call_http(
        em,
        "DELETE",
        &format!("/tags/{}?{}", label(arn), query.join("&")),
        None,
    )
    .await
}

/// The length a no-content answer states for the body it does not carry. An answer served
/// over HTTP/1.1 reaches the client without the header — the transport's own writer drops
/// `content-length` from a 204 — so this is the framing the in-process response carries.
const NO_CONTENT_LENGTH: &str = "0";

/// Assert one mutation answered the no-content success: the status, zero body bytes, and
/// the length such an answer states.
fn assert_no_content(case: &str, operation: &str, response: &http::Response<bytes::Bytes>) {
    let status = response.status().as_u16();
    let body = response.body();
    assert_eq!(
        status,
        TAG_MUTATION_SUCCESS_STATUS,
        "case {case:?}/{operation}: expected {TAG_MUTATION_SUCCESS_STATUS}, got {status} / {:?}",
        String::from_utf8_lossy(body)
    );
    assert!(
        body.is_empty(),
        "case {case:?}/{operation}: a no-content answer carries no body bytes, got {:?}",
        String::from_utf8_lossy(body)
    );
    let framing = response
        .headers()
        .get("content-length")
        .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string());
    assert_eq!(
        framing.as_deref(),
        Some(NO_CONTENT_LENGTH),
        "case {case:?}/{operation}: a no-content answer states the length it has, got {framing:?}"
    );
}

#[tokio::test]
async fn every_successful_tag_mutation_answers_no_content() {
    let table = status_table();
    assert!(
        table.len() >= 5,
        "the status table must span the class, got {} rows",
        table.len()
    );

    // One account per row: the published per-account email-contact quota bounds how many
    // contacts one account may hold at a time, and these rows are about the status a
    // mutation answers rather than about that quota.
    for (index, case) in table.iter().enumerate() {
        let em = emulator();
        let arn = create_tagged(&em, &format!("status-{index}"), Some(&case.stored)).await;

        // Repeated twice: the status does not depend on whether the mutation changed
        // anything, so the second, no-op call answers the same way.
        for attempt in 1..=2 {
            let response = tag_http(&em, &arn, &case.written).await;
            assert_no_content(case.what, &format!("TagResource attempt {attempt}"), &response);
        }

        // The write landed, which is what makes the status an answer about a real
        // mutation rather than a refusal dressed as a success.
        let mut expected = case.stored.clone();
        expected.extend(case.written.clone());
        let reported = tags_ok(&em, &arn).await;
        assert_eq!(
            reported, expected,
            "case {:?}: the write must persist before its status means anything, got {reported:?}",
            case.what
        );

        for attempt in 1..=2 {
            let response = untag_http(&em, &arn, &case.removed).await;
            assert_no_content(
                case.what,
                &format!("UntagResource attempt {attempt}"),
                &response,
            );
        }

        for key in &case.removed {
            expected.remove(key);
        }
        let reported = tags_ok(&em, &arn).await;
        assert_eq!(
            reported, expected,
            "case {:?}: the removal must persist too, got {reported:?}",
            case.what
        );
    }
}

/// The no-content status belongs to the bodyless tag mutations: every other operation of
/// this service answers its own success status, so the change is not a blanket 204.
#[tokio::test]
async fn every_other_operation_keeps_its_own_success_status() {
    let em = emulator();
    let arn = create_ok(&em, "contrast", "contrast@example.com").await;
    assert_no_content(
        "the mutation the contrast is drawn against",
        "TagResource",
        &tag_http(&em, &arn, &tag_map([pair("team", "infra")])).await,
    );

    // Rows differ in the kind of answer: a create whose `@http` code the model states
    // (201), the readers (200 — `ListTagsForResource` leaves its code defaulted, but its
    // output carries members), and the bodyless successes whose model STATES 200 —
    // `SendActivationCode`, `ActivateEmailContact` and `DeleteEmailContact`, whose wire
    // form is pinned by `email_contact_timestamp_wire_form.rs` and `email_contacts.rs`.
    let (status, body) = create(
        &em,
        &json!({ "name": "contrast-create", "emailAddress": "contrast-create@example.com" }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case \"CreateEmailContact\": the status the model states explicitly, got {status} / {body:?}"
    );
    assert!(
        body.get("arn").is_some(),
        "case \"CreateEmailContact\": an answer carrying members must carry them, got {body:?}"
    );

    for (case, (status, body)) in [
        ("GetEmailContact", get(&em, &arn).await),
        ("ListEmailContacts", list(&em, "").await),
        ("ListTagsForResource", list_tags(&em, &arn).await),
    ] {
        assert_eq!(
            status, 200,
            "case {case:?}: an answer carrying members keeps its own 200, got {status} / {body:?}"
        );
        assert!(
            body.is_object(),
            "case {case:?}: an answer carrying members must carry a body, got {body:?}"
        );
    }

    let (status, body) = send_code(&em, &arn).await;
    assert_eq!(
        status, 200,
        "case \"SendActivationCode\": a bodyless success whose `@http` code the model \
         states keeps that code, got {status} / {body:?}"
    );
    let code = issued_code(&em, &arn).expect("the send must have issued a code");
    let (status, body) = activate(&em, &arn, &code).await;
    assert_eq!(
        status, 200,
        "case \"ActivateEmailContact\": a bodyless success whose `@http` code the model \
         states keeps that code, got {status} / {body:?}"
    );
    let (status, body) = delete(&em, &arn).await;
    assert_eq!(
        status, 200,
        "case \"DeleteEmailContact\": a bodyless success whose `@http` code the model \
         states keeps that code, got {status} / {body:?}"
    );

    // And a tag mutation that FAILS answers its modelled error status, not the
    // no-content success: the narrowing is about the success alone.
    let (status, body) = call(
        &em,
        "POST",
        &format!("/tags/{}", label(&arn)),
        Some(&json!({ "tags": { "team": "ghost" } })),
    )
    .await;
    assert_eq!(
        status, 404,
        "case \"TagResource on a deleted contact\": a refusal keeps its modelled status, \
         got {status} / {body:?}"
    );
    assert!(
        body.is_object(),
        "case \"TagResource on a deleted contact\": a refusal carries its error shape, got {body:?}"
    );
}

/// The error shape a raw response names, from the `x-amzn-errortype` header or the
/// `__type` the restJson1 envelope carries, with any namespace before it dropped.
fn reported_shape(response: &http::Response<bytes::Bytes>) -> String {
    let named = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            serde_json::from_slice::<Value>(response.body())
                .ok()
                .and_then(|body| {
                    body.get("__type")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
        })
        .unwrap_or_else(|| "<no error shape>".to_string());
    named.rsplit('#').next().unwrap_or(&named).to_string()
}

/// Every response this service renders — a success and a failure alike — is handed through
/// the ONE no-content framing the tree owns, at the single protocol seam in `src/service.rs`.
/// Both of that seam's paths take it, so this drives an operation down each: the bodyless tag
/// mutations, whose success IS the no-content answer; the successes that carry members, which
/// the framing must return byte for byte; and the modelled failures of those same mutations,
/// whose status and error envelope must arrive whole.
#[tokio::test]
async fn both_serialization_paths_take_the_one_no_content_framing() {
    let em = emulator();
    let arn = create_tagged(
        &em,
        "shared-framing",
        Some(&tag_map([pair("team", "infra")])),
    )
    .await;

    // The seam's SUCCESS path, for the answers the framing empties.
    for (operation, response) in [
        (
            "TagResource",
            tag_http(&em, &arn, &tag_map([pair("env", "prod")])).await,
        ),
        (
            "UntagResource",
            untag_http(&em, &arn, &keys(&["env"])).await,
        ),
    ] {
        assert_no_content("both framed paths", operation, &response);
    }

    // Both mutations landed, so the framed answers are about real writes.
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported,
        tag_map([pair("team", "infra")]),
        "case \"both framed paths\": the write and the removal must persist, got {reported:?}"
    );

    // The same path, for a success that CARRIES content: it is returned exactly as the
    // protocol rendered it, body bytes included.
    for (operation, uri) in [
        ("GetEmailContact", format!("/emailcontacts/{}", label(&arn))),
        ("ListTagsForResource", format!("/tags/{}", label(&arn))),
    ] {
        let response = call_http(&em, "GET", &uri, None).await;
        let status = response.status().as_u16();
        let body = response.body().clone();
        assert_eq!(
            status,
            200,
            "case {operation:?}: an answer carrying members keeps its own status, got \
             {status} / {:?}",
            String::from_utf8_lossy(&body)
        );
        let parsed: Value = serde_json::from_slice(&body).unwrap_or_else(|_| {
            panic!(
                "case {operation:?}: an answer carrying members must carry its JSON, got {:?}",
                String::from_utf8_lossy(&body)
            )
        });
        assert!(
            parsed.as_object().is_some_and(|members| !members.is_empty()),
            "case {operation:?}: the rendered members must survive the framing, got {parsed:?}"
        );
    }

    // The seam's FAILURE path: a modelled refusal keeps its status and its whole envelope.
    let ghost = unknown_arn('q');
    for (case, expected_status, expected_shape, response) in [
        (
            "TagResource on an arn naming no contact",
            TAGGING_NOT_FOUND_STATUS,
            TAGGING_NOT_FOUND_CODE,
            tag_http(&em, &ghost, &tag_map([pair("team", "ghost")])).await,
        ),
        (
            "UntagResource on an arn naming no contact",
            TAGGING_NOT_FOUND_STATUS,
            TAGGING_NOT_FOUND_CODE,
            untag_http(&em, &ghost, &keys(&["team"])).await,
        ),
        (
            "TagResource on an arn outside the modelled pattern",
            400,
            "ValidationException",
            tag_http(&em, "just-a-name", &tag_map([pair("team", "ghost")])).await,
        ),
    ] {
        let status = response.status().as_u16();
        let body = response.body().clone();
        assert_eq!(
            status,
            expected_status,
            "case {case:?}: a refusal keeps its modelled status, got {status} / {:?}",
            String::from_utf8_lossy(&body)
        );
        assert!(
            !body.is_empty(),
            "case {case:?}: a refusal carries its error envelope, got an empty body"
        );
        let shape = reported_shape(&response);
        assert_eq!(
            shape, expected_shape,
            "case {case:?}: expected {expected_shape}, got {shape}"
        );
    }
}

/// This service's Smithy namespace, which prefixes every shape id in the shipped model.
///
/// `pub(crate)` for the same reason [`model`] is: a sibling suite reading the shipped model
/// reads it through these, rather than growing a second copy of the loader.
pub(crate) const NAMESPACE: &str = "com.amazonaws.notificationscontacts#";

/// The success status an operation whose model states no `@http` code would answer by the
/// protocol alone: the trait's `code` member defaults to 200, which is what the model
/// reports as `"codeDefaulted": true`.
const DEFAULTED_SUCCESS_STATUS: u16 = 200;

/// The shipped Smithy model, parsed once. The two properties the success status follows
/// from are READ from the model here rather than copied into a table beside it, so the
/// rule is asserted against the model's own words, for every operation the service binds
/// rather than for a chosen few.
///
/// `pub(crate)` so a sibling suite whose rule is also stated over the shipped model reads it
/// through this one loader.
pub(crate) fn model() -> &'static Value {
    static MODEL: OnceLock<Value> = OnceLock::new();
    MODEL.get_or_init(|| {
        let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "smithy-model/com-amazonaws-notificationscontacts-notificationscontacts.json",
        );
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
        serde_json::from_str(&text).expect("the shipped Smithy model is JSON")
    })
}

/// The short name of every operation the service shape BINDS — directly, through a
/// resource lifecycle, or through a resource's own operations — so no operation of this
/// service escapes the rule by being left out of a hand-written list.
pub(crate) fn bound_operations() -> Vec<String> {
    let service = model()["shapes"]
        .as_object()
        .expect("the model's shape map")
        .values()
        .find(|shape| shape["type"] == json!("service"))
        .expect("the model declares this service's own shape");
    let mut operations = BTreeSet::new();
    let mut resources = Vec::new();
    collect_bindings(service, &mut operations, &mut resources);
    while let Some(resource) = resources.pop() {
        let shape = model()["shapes"][&resource].clone();
        collect_bindings(&shape, &mut operations, &mut resources);
    }
    let bound: Vec<String> = operations.into_iter().collect();
    assert!(
        bound.len() >= 2,
        "the service must bind the operations this rule spans, got {bound:?}"
    );
    bound
}

/// Fold one service-or-resource shape's bindings into the sets: the operations it binds by
/// listing them, the ones it binds through a lifecycle (which names an operation without
/// listing it), and the resources it holds.
fn collect_bindings(
    shape: &Value,
    operations: &mut BTreeSet<String>,
    resources: &mut Vec<String>,
) {
    for listed in ["operations", "collectionOperations"] {
        for entry in shape[listed].as_array().map(Vec::as_slice).unwrap_or_default() {
            operations.insert(short_name(&target_of(entry)));
        }
    }
    // The lifecycle bindings a resource shape may carry, as Smithy names them.
    for lifecycle in ["create", "put", "read", "update", "delete", "list"] {
        if let Some(target) = shape[lifecycle]["target"].as_str() {
            operations.insert(short_name(target));
        }
    }
    for entry in shape["resources"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        resources.push(target_of(entry));
    }
}

/// The shape id one binding entry names.
fn target_of(entry: &Value) -> String {
    entry["target"]
        .as_str()
        .unwrap_or_else(|| panic!("a binding entry must name a target, got {entry:?}"))
        .to_string()
}

/// A shape id with this service's namespace dropped, which is how a handler module and
/// this suite's rows spell an operation.
fn short_name(target: &str) -> String {
    target.strip_prefix(NAMESPACE).unwrap_or(target).to_string()
}

/// The `@http` code the model STATES for one operation, or `None` when the trait leaves it
/// defaulted and the success status is the service's own.
fn stated_http_code(operation: &str) -> Option<u16> {
    model()["shapes"][format!("{NAMESPACE}{operation}")]["traits"]["smithy.api#http"]["code"]
        .as_u64()
        .map(|code| u16::try_from(code).expect("an `@http` code is an HTTP status"))
}

/// Whether the operation's output structure declares any member — whether a success has
/// anything for a caller to parse.
fn output_carries_members(operation: &str) -> bool {
    let output = model()["shapes"][format!("{NAMESPACE}{operation}")]["output"]["target"]
        .as_str()
        .unwrap_or_else(|| panic!("case {operation:?}: the model must give the operation an output"))
        .to_string();
    model()["shapes"][&output]["members"]
        .as_object()
        .is_some_and(|members| !members.is_empty())
}

/// The status the rule gives one operation, from the model alone: the code the model
/// states, else the no-content status when the answer carries nothing to parse, else the
/// status the protocol defaults to.
fn expected_success_status(operation: &str) -> u16 {
    match stated_http_code(operation) {
        Some(stated) => stated,
        None if output_carries_members(operation) => DEFAULTED_SUCCESS_STATUS,
        None => TAG_MUTATION_SUCCESS_STATUS,
    }
}

/// Drive one operation's SUCCESS end-to-end on a fresh emulator and answer the whole
/// response, so its status and its body bytes can both be read. The contact every row
/// works on carries a tag, so the tag reader and the removal have something to answer
/// about.
async fn drive_success(operation: &str) -> http::Response<bytes::Bytes> {
    let em = emulator();
    let arn = create_tagged(&em, "status-rule", Some(&tag_map([pair("team", "infra")]))).await;
    match operation {
        "CreateEmailContact" => {
            call_http(
                &em,
                "POST",
                "/2022-09-19/emailcontacts",
                Some(&json!({
                    "name": "status-rule-create",
                    "emailAddress": "status-rule-create@example.com",
                })),
            )
            .await
        }
        "GetEmailContact" => {
            call_http(&em, "GET", &format!("/emailcontacts/{}", label(&arn)), None).await
        }
        "ListEmailContacts" => call_http(&em, "GET", "/emailcontacts", None).await,
        "ListTagsForResource" => {
            call_http(&em, "GET", &format!("/tags/{}", label(&arn)), None).await
        }
        "TagResource" => tag_http(&em, &arn, &tag_map([pair("env", "prod")])).await,
        "UntagResource" => untag_http(&em, &arn, &keys(&["team"])).await,
        "SendActivationCode" => {
            call_http(
                &em,
                "POST",
                &format!("/2022-10-31/emailcontacts/{}/activate/send", label(&arn)),
                None,
            )
            .await
        }
        "ActivateEmailContact" => {
            let (status, body) = send_code(&em, &arn).await;
            assert_eq!(
                status, 200,
                "case {operation:?}: the send that issues the code must succeed, got \
                 {status} / {body:?}"
            );
            let code = issued_code(&em, &arn).expect("the send must have issued a code");
            call_http(
                &em,
                "PUT",
                &format!("/emailcontacts/{}/activate/{}", label(&arn), label(&code)),
                None,
            )
            .await
        }
        "DeleteEmailContact" => {
            call_http(&em, "DELETE", &format!("/emailcontacts/{}", label(&arn)), None).await
        }
        other => panic!(
            "case {other:?}: every operation the service binds needs a row here, so a new \
             one cannot escape the success-status rule"
        ),
    }
}

/// The rule, over EVERY operation the model binds and against the model's own words: the
/// stated `@http` code when there is one, and otherwise 204 No Content exactly when the
/// response structure carries no members. Both halves are necessary, and this service
/// exercises each of the mixed combinations — a defaulted code with members, and a stated
/// code with none — so neither property alone can satisfy the table.
#[tokio::test]
async fn every_operation_answers_the_status_its_modelled_properties_give_it() {
    let bound = bound_operations();
    let mut defaulted_with_members = 0_usize;
    let mut stated_without_members = 0_usize;

    for operation in &bound {
        let stated = stated_http_code(operation);
        let carries = output_carries_members(operation);
        match (stated, carries) {
            (None, true) => defaulted_with_members += 1,
            (Some(_), false) => stated_without_members += 1,
            _ => {}
        }

        let expected = expected_success_status(operation);
        let response = drive_success(operation).await;
        let status = response.status().as_u16();
        let body = response.body().clone();
        assert_eq!(
            status,
            expected,
            "case {operation:?}: the model states {stated:?} and its output carries \
             members: {carries}, so the success is {expected}, got {status} / {:?}",
            String::from_utf8_lossy(&body)
        );
        assert_eq!(
            body.is_empty(),
            status == TAG_MUTATION_SUCCESS_STATUS,
            "case {operation:?}: only the no-content success carries zero body bytes, got \
             {status} / {:?}",
            String::from_utf8_lossy(&body)
        );
    }

    assert!(
        defaulted_with_members > 0,
        "the model must exercise a defaulted code whose output carries members, or the \
         member-less half of the rule is untested, got {bound:?}"
    );
    assert!(
        stated_without_members > 0,
        "the model must exercise a stated code whose output carries no members, or the \
         stated-code half of the rule is untested, got {bound:?}"
    );
}
