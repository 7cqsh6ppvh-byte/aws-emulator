// SPDX-License-Identifier: CC0-1.0

//! The FORM of a refusal this service's tagging surface answers with, end to end over
//! HTTP: how a constraint on a tag MAP's KEY is worded, and what an unresolvable
//! `resourceArn` is refused with.
//!
//! The three RULES under test, each asserted over a table rather than one recorded
//! request:
//!
//! 1. A constraint violated by the KEYS of a map input is reported as AWS words a MAP-KEY
//!    violation: ONE clause at the member the operation reports its map under, quoting the
//!    MAP itself as the value the clause names (its entries in key order), and stating the
//!    WHOLE constraint the key's shape declares as a clause list (`Map keys must satisfy
//!    constraint: [<every bound>]`) — not only the bound a key fell outside, and not the
//!    per-member clause a scalar earns. The member is the operation's own: the tagging call
//!    that ADDS entries to an existing resource reports its map as `addedTags`, the create
//!    reports its own as `tags`. A refused map VALUE keeps the per-member clause at its own
//!    entry, because the constraint it broke is the value shape's.
//! 2. A `resourceArn` that resolves to no resource this service holds is refused 404 with
//!    ONE FIXED sentence — `Resource was not found`, with nothing interpolated from the
//!    request or from state — on all three operations addressed by one.
//! 3. Every such refusal names the MODELLED error shape — `ValidationException` for the
//!    first, `ResourceNotFoundException` for the second — in the `x-amzn-errortype` header a
//!    `restJson1` client resolves the shape from, and in the body's `__type`.
//!
//! The rows differ along what the rules generalise over: which bound a key falls outside
//! (below the minimum, past the maximum), the FORM of the key and the value (ASCII,
//! multi-byte, empty, far past the bound), how many entries one request has refused (one,
//! two, one beside acceptable entries), which operation carried the map (the create and
//! the tagging call, which report it under different members), HOW an ARN fails to resolve
//! (never minted, a resource deleted since, another Region, not an ARN at all, one sized by
//! the caller), which resource kind it names (a Domain and a Subscription), and which of
//! the three ARN-addressed operations answered.
//!
//! Sources for every bound and sentence written by hand here:
//!
//! * `smithy_query(query="shape",shape="TagMap,TagKey,TagValue",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
//!   — `TagMap`'s key targets `TagKey` (`@length` 1..128) and its value targets `TagValue`
//!   (`@length` 0..256). The crate states those numbers as `state::MIN_TAG_KEY_LEN` /
//!   `MAX_TAG_KEY_LEN` / `MAX_TAG_VALUE_LEN`, which is what this suite imports rather than
//!   restating; the CLAUSES are written out below, so an expectation here is independent
//!   of the renderer under test.
//! * `smithy_query(query="operation",operation="TagResource,ListTagsForResource,UntagResource")`
//!   — `POST /tags/{resourceArn}` (204), `GET /tags/{resourceArn}` (200) and `DELETE
//!   /tags/{resourceArn}` (204), each addressing its resource by that one label;
//!   `ValidationException` is httpError 400 and `ResourceNotFoundException` httpError 404,
//!   each with a single `message` member — the two shape names rule 3 asserts.
//!
//! The harness (`Emulator`, `error_code`, `string_at`) and the routes are the sibling
//! suites': one way of driving this service, not two.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::service::tag_bounds::violation as tag_entry_violation;
use service_com_amazonaws_connecthealth_connecthealth::state::{
    MAX_TAGS_PER_RESOURCE, MAX_TAG_KEY_LEN, MAX_TAG_VALUE_LEN, MIN_TAG_KEY_LEN,
};

use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};
use crate::resource_tag_removal::untag_path;
use crate::resource_tagging::tags_path;

/// The Region every request of this suite is signed for.
const REGION: &str = "us-west-2";

/// The member the operation that ADDS tags to an existing resource reports its map under,
/// as a recorded refusal of it names it — not the wire member name `tags` the model binds
/// the map to.
const ADDED_TAGS: &str = "addedTags";

/// The member the CREATE reports the map it carries under: the name the model binds it to,
/// which nothing recorded shows that operation naming otherwise.
const CREATE_TAGS: &str = "tags";

/// The FIXED sentence an unresolvable `resourceArn` is refused with — the whole message,
/// with no variable part at all.
const RESOURCE_NOT_FOUND: &str = "Resource was not found";

/// How long a deletion is given to complete before the row that waits for it fails. A
/// generous ceiling, not a measurement: the row polls for the CONDITION (the domain has
/// stopped resolving) and this only stops it polling forever.
const DELETION_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll below waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The requirement a value past a `@length` maximum failed, in AWS's words.
fn at_most(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The requirement a value below a `@length` minimum failed, in AWS's words.
fn at_least(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// `entries` as a clause quotes a map-valued member: `{<key>=<value>, …}` over the entries
/// in KEY order, which is the one order the same map renders the same way in.
fn rendered_map(entries: &[(String, String)]) -> String {
    let mut ordered: Vec<&(String, String)> = entries.iter().collect();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    let rendered: Vec<String> = ordered
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", rendered.join(", "))
}

/// AWS's clause for a constraint the KEYS of a map broke: ONE clause at the member the map
/// is reported under, quoting the MAP itself as the value it is about, and stating the WHOLE
/// constraint the key's shape declares — its maximum then its minimum, the order a refusal
/// states them in.
fn map_key_clause(member: &str, entries: &[(String, String)]) -> String {
    format!(
        "Value '{}' at '{member}' failed to satisfy constraint: Map keys must satisfy \
         constraint: [{}, {}]",
        rendered_map(entries),
        at_most(MAX_TAG_KEY_LEN),
        at_least(MIN_TAG_KEY_LEN)
    )
}

/// The same clause for a map whose rendering is past the largest value a clause quotes: the
/// value half is dropped altogether, so one request cannot size the refusal answering it.
fn valueless_map_key_clause(member: &str) -> String {
    format!(
        "Value at '{member}' failed to satisfy constraint: Map keys must satisfy \
         constraint: [{}, {}]",
        at_most(MAX_TAG_KEY_LEN),
        at_least(MIN_TAG_KEY_LEN)
    )
}

/// AWS's clause for a constraint a map's VALUE broke, which is the per-member one, reported
/// at the entry's own key: the class the map-key clause is NOT.
///
/// Such a request never reaches a handler over the wire: a map's VALUE carries the value
/// shape's constraints on the collection member's schema, so the request boundary refuses
/// it before any handler runs and words it itself
/// (`vendor/smithy-schema-server/src/constraints.rs`, `check_leaf`) — which is why no row of
/// the wire table below carries one, and why the two classes are told apart against the
/// shared check directly.
fn map_value_clause(member: &str, key: &str, value: &str) -> String {
    format!(
        "Value '{}' at '{member}.{key}.member' failed to satisfy constraint: {}",
        echoed(value),
        at_most(MAX_TAG_VALUE_LEN)
    )
}

/// How much of a refused VALUE a clause echoes: the value whole while it is within the
/// ceiling, and otherwise a prefix of that many BYTES followed by the whole value's length.
///
/// Source: the elision AWS applies to the value it echoes back, the same ceiling the
/// framework renders its own refusals with
/// (`vendor/smithy-schema-server/src/constraints.rs`).
fn echoed(value: &str) -> String {
    const CEILING: usize = 256;
    if value.len() <= CEILING {
        return value.to_string();
    }
    let mut end = CEILING;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}... [{} bytes]", &value[..end], value.len())
}

/// AWS's envelope over the clauses one refusal states: its count is the number of clauses.
fn envelope(clauses: &[String]) -> String {
    match clauses.len() {
        1 => format!("1 validation error detected: {}", clauses[0]),
        n => format!("{n} validation errors detected: {}", clauses.join("; ")),
    }
}

/// The detail text of a refusal, in the member every exception of this model declares.
fn message(case: &str, body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: a refusal must carry a message, got {body}"))
        .to_string()
}

/// One entry, as a row spells it.
fn entry(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// `entries` as the `tags` member of a request body.
fn tags_object(entries: &[(String, String)]) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in entries {
        map.insert(key.clone(), json!(value));
    }
    Value::Object(map)
}

/// One row: the entries one request carries, and the refusal the rule owes it at `member`.
type Row = (
    String,
    Vec<(String, String)>,
    Box<dyn Fn(&str, &[(String, String)]) -> String>,
);

/// The table of tag maps whose faults are their KEYS' — the class the map-key clause words,
/// and the class a handler is the only refuser of.
fn rows() -> Vec<Row> {
    let past_longest_key = "k".repeat(MAX_TAG_KEY_LEN + 1);
    let past_longest_key_multibyte = "é".repeat(MAX_TAG_KEY_LEN + 1);
    let far_past_longest_key = "k".repeat(4 * MAX_TAG_KEY_LEN);
    vec![
        (
            // One character past the published maximum: the shortest key outside it.
            "a key one character past the maximum".to_string(),
            vec![entry(&past_longest_key, "over-limit")],
            Box::new(|member: &str, entries: &[(String, String)]| {
                envelope(&[map_key_clause(member, entries)])
            }),
        ),
        (
            // `@length` counts characters, so a key of this many multi-byte characters is
            // outside the bound however many bytes it occupies.
            "a multi-byte key one character past the maximum".to_string(),
            vec![entry(&past_longest_key_multibyte, "é")],
            Box::new(|member: &str, entries: &[(String, String)]| {
                envelope(&[map_key_clause(member, entries)])
            }),
        ),
        (
            // The other end of the same bound, which the per-member clause used to drop
            // from the sentence entirely.
            "an empty key, below the minimum".to_string(),
            vec![entry("", "v")],
            Box::new(|member: &str, entries: &[(String, String)]| {
                envelope(&[map_key_clause(member, entries)])
            }),
        ),
        (
            // The clause is about the MEMBER, so the map it quotes is the whole map the
            // request carried — the acceptable entries beside the refused key included.
            "a key far past the maximum, beside acceptable entries".to_string(),
            vec![
                entry("env", "prod"),
                entry(&far_past_longest_key, ""),
                entry("retired", ""),
            ],
            Box::new(|member: &str, entries: &[(String, String)]| {
                envelope(&[map_key_clause(member, entries)])
            }),
        ),
        (
            // Two refused keys, ONE clause: the constraint belongs to the map's key shape,
            // which the clause states once at the member.
            "an empty key and an over-long key".to_string(),
            vec![
                entry(&past_longest_key, "v"),
                entry("", "v"),
                entry("env", "prod"),
            ],
            Box::new(|member: &str, entries: &[(String, String)]| {
                envelope(&[map_key_clause(member, entries)])
            }),
        ),
    ]
}

/// The two CLASSES of constraint a tag map can break are worded differently, which the
/// shared check both operations run is where that is decided: a KEY earns the one map-key
/// clause quoting the map, a VALUE the per-member clause at its own entry — and a map that
/// breaks both earns one of each, in that order.
#[test]
fn the_two_constraint_classes_of_a_tag_map_are_worded_differently() {
    let over_long_value = "v".repeat(MAX_TAG_VALUE_LEN + 1);
    let over_long_key = "k".repeat(MAX_TAG_KEY_LEN + 1);
    for member in [ADDED_TAGS, CREATE_TAGS] {
        // A VALUE alone: the per-member clause, at the entry's own key.
        let entries = vec![entry("env", &over_long_value)];
        let reported = checked(member, &entries);
        let expected = envelope(&[map_value_clause(member, "env", &over_long_value)]);
        assert_eq!(
            reported.as_deref(),
            Some(expected.as_str()),
            "case {member:?}: a refused value must keep the per-member clause, got \
             {reported:?}"
        );

        // A KEY and a VALUE at once: the map-key clause first, then the value's own.
        let entries = vec![
            entry(&over_long_key, "v"),
            entry("env", &over_long_value),
        ];
        let reported = checked(member, &entries);
        let expected = envelope(&[
            map_key_clause(member, &entries),
            map_value_clause(member, "env", &over_long_value),
        ]);
        assert_eq!(
            reported.as_deref(),
            Some(expected.as_str()),
            "case {member:?}: a map breaking both classes must state one clause of each, \
             got {reported:?}"
        );
    }
}

/// `entries` handed to the shared check at `member`, in the order given — the one check both
/// operations that accept a `TagMap` run.
fn checked(member: &str, entries: &[(String, String)]) -> Option<String> {
    let borrowed: Vec<(&String, &String)> =
        entries.iter().map(|(key, value)| (key, value)).collect();
    tag_entry_violation(member, borrowed)
}

/// Assert that `response` names the modelled error `shape`: in the body's discriminator,
/// and in the header a `restJson1` client resolves the shape from — the modelled shape's own
/// name, which is what the framework's renderer writes and what every SDK resolves the shape
/// from.
fn names_the_shape(case: &str, response: &http::Response<bytes::Bytes>, shape: &str) {
    let carried: Vec<&str> = response
        .headers()
        .get_all("x-amzn-errortype")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    assert_eq!(
        carried,
        vec![shape],
        "case {case:?}: the refusal must name the modelled shape {shape:?} in \
         x-amzn-errortype, got {carried:?}"
    );
    let body: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        error_code(&body),
        shape,
        "case {case:?}: the body must name the same shape, got {body}"
    );
}

/// Dispatch one request and hand back the whole response, so its headers are readable.
async fn send(
    emulator: &Emulator,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> http::Response<bytes::Bytes> {
    let payload = body
        .map(|body| serde_json::to_vec(body).expect("a serializable body"))
        .unwrap_or_default();
    emulator
        .send_bytes(
            method,
            path,
            &[("content-type", "application/json")],
            payload,
        )
        .await
}

/// RULE 1 and RULE 3 on the refusal a tag KEY earns: the map-key clause at the member the
/// operation reports its map under, and the modelled error shape beside it.
#[tokio::test]
async fn a_refused_tag_key_is_worded_as_a_map_key_violation() {
    let emulator = Emulator::new(REGION);
    let created = emulator
        .create_domain(&json!({ "name": "clinic-refusal-form" }))
        .await;
    let arn = string_at(&created, "arn");
    let domain_id = string_at(&created, "domainId");

    for (case, entries, owed) in rows() {
        let tags = tags_object(&entries);
        // The operation that ADDS entries to an existing resource, and the CREATE that
        // carries its own map: one rule, each naming its own member.
        for (operation, member, method, path, body) in [
            (
                "TagResource",
                ADDED_TAGS,
                "POST",
                tags_path(&arn),
                json!({ "tags": tags }),
            ),
            (
                "CreateDomain",
                CREATE_TAGS,
                "POST",
                "/domain".to_string(),
                json!({ "name": "clinic-refused", "tags": tags }),
            ),
        ] {
            let label = format!("{case} ({operation})");
            let response = send(&emulator, method, &path, Some(&body)).await;
            assert_eq!(
                response.status().as_u16(),
                400,
                "case {label:?}: expected HTTP 400, got {}",
                response.status()
            );
            let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
            let stated = message(&label, &parsed);
            let expected = owed(member, &entries);
            assert_eq!(
                stated, expected,
                "case {label:?}: expected {expected:?}, got {stated:?}"
            );
            names_the_shape(&label, &response, "ValidationException");
        }
    }

    // Every one of those requests was refused before anything was written: the domain
    // still carries no tags at all.
    let listed = send(&emulator, "GET", &tags_path(&arn), None).await;
    let listed: Value = serde_json::from_slice(listed.body()).unwrap_or(Value::Null);
    assert_eq!(
        listed.get("tags").and_then(Value::as_object).map(|map| map.len()),
        Some(0),
        "a refused tagging call must write nothing, got {listed}"
    );
    let read = send(&emulator, "GET", &format!("/domain/{domain_id}"), None).await;
    assert_eq!(
        read.status().as_u16(),
        200,
        "the domain the refused calls addressed is still served, got {}",
        read.status()
    );
}

/// The clause quotes the map only while its rendering is within the largest value a clause
/// quotes; a map past it is refused with the SAME constraint stated and no value at all, so
/// one request cannot size the refusal answering it.
#[tokio::test]
async fn a_caller_sized_map_is_refused_without_quoting_itself() {
    let emulator = Emulator::new(REGION);
    let created = emulator
        .create_domain(&json!({ "name": "clinic-caller-sized" }))
        .await;
    let arn = string_at(&created, "arn");

    // One refused key, beside enough acceptable entries to carry the map's rendering past
    // the ceiling: every key is at its maximum length and every value at its own, so the
    // map renders to far more than the ceiling while each entry stays acceptable.
    let mut entries: Vec<(String, String)> = vec![entry("", "v")];
    for index in 0..MAX_TAGS_PER_RESOURCE {
        entries.push(entry(
            &format!("k{index:03}{}", "k".repeat(MAX_TAG_KEY_LEN - 4)),
            &"v".repeat(MAX_TAG_VALUE_LEN),
        ));
    }
    let tags = tags_object(&entries);
    let response = send(
        &emulator,
        "POST",
        &tags_path(&arn),
        Some(&json!({ "tags": tags })),
    )
    .await;
    assert_eq!(
        response.status().as_u16(),
        400,
        "expected HTTP 400, got {}",
        response.status()
    );
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    let stated = message("a caller-sized map", &parsed);
    let expected = envelope(&[valueless_map_key_clause(ADDED_TAGS)]);
    assert_eq!(
        stated, expected,
        "a map past the quoting ceiling must be refused without quoting itself: expected \
         {expected:?}, got {stated:?}"
    );
    names_the_shape("a caller-sized map", &response, "ValidationException");
}

/// Every `resourceArn` that resolves to nothing, as `(case, the ARN)` — one row per way an
/// ARN fails to resolve, including one the CALLER sized.
fn unresolvable_arns(held_arn: &str) -> Vec<(String, String)> {
    let caller_sized = format!(
        "arn:aws:health-agent:{REGION}:000000000000:domain/dom-{}",
        "a".repeat(4096)
    );
    vec![
        (
            "a well-formed ARN of a domain that was never minted".to_string(),
            format!("arn:aws:health-agent:{REGION}:000000000000:domain/dom-aaaaaaaaaaaaaaaa"),
        ),
        (
            "a well-formed ARN of a subscription that was never minted".to_string(),
            format!(
                "arn:aws:health-agent:{REGION}:000000000000:domain/dom-aaaaaaaaaaaaaaaa/subscription/sub-aaaaaaaaaaaaaaaa"
            ),
        ),
        (
            "the held ARN under another Region".to_string(),
            held_arn.replace(REGION, "eu-central-1"),
        ),
        (
            "the held ARN with its resource id changed".to_string(),
            format!("{held_arn}-nope"),
        ),
        ("a value that is not an ARN at all".to_string(), "not-an-arn".to_string()),
        ("an ARN sized by the caller".to_string(), caller_sized),
    ]
}

/// The three operations addressed by a `resourceArn`, as `(operation, method, path, body)`.
fn arn_addressed(arn: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        ("ListTagsForResource", "GET", tags_path(arn), None),
        (
            "TagResource",
            "POST",
            tags_path(arn),
            Some(json!({ "tags": { "env": "prod" } })),
        ),
        (
            "UntagResource",
            "DELETE",
            untag_path(arn, &["env".to_string()]),
            None,
        ),
    ]
}

/// RULE 2 and RULE 3: an unresolvable `resourceArn` is refused 404 with the one fixed
/// sentence — nothing of the request in it — and the refusal names the modelled shape.
#[tokio::test]
async fn an_unresolvable_resource_arn_is_refused_with_one_fixed_sentence() {
    let emulator = Emulator::new(REGION);
    let created = emulator
        .create_domain(&json!({ "name": "clinic-arn-refusal", "tags": { "env": "prod" } }))
        .await;
    let held_arn = string_at(&created, "arn");

    for (case, arn) in unresolvable_arns(&held_arn) {
        for (operation, method, path, body) in arn_addressed(&arn) {
            let label = format!("{operation}: {case}");
            let response = send(&emulator, method, &path, body.as_ref()).await;
            assert_eq!(
                response.status().as_u16(),
                404,
                "case {label:?}: expected HTTP 404, got {}",
                response.status()
            );
            let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
            let stated = message(&label, &parsed);
            assert_eq!(
                stated, RESOURCE_NOT_FOUND,
                "case {label:?}: expected {RESOURCE_NOT_FOUND:?}, got {stated:?}"
            );
            // The sentence has no variable part, so nothing the request carried can be in
            // it — which is also what keeps one request from sizing its own refusal.
            assert!(
                !stated.contains(arn.get(..32).unwrap_or(arn.as_str())),
                "case {label:?}: the sentence must name nothing from the request, got \
                 {stated:?}"
            );
            names_the_shape(&label, &response, "ResourceNotFoundException");
        }
    }

    // The ARN this service DOES hold is still served, so the rows above refused for the
    // right reason.
    let listed = send(&emulator, "GET", &tags_path(&held_arn), None).await;
    assert_eq!(
        listed.status().as_u16(),
        200,
        "the held ARN must still be served, got {}",
        listed.status()
    );
}

/// The ARN of a resource this service HELD and has since deleted is the recorded case of
/// RULE 2: once the deletion has completed, every tagging call on that ARN is refused with
/// the same fixed sentence as an ARN that never named anything.
#[tokio::test]
async fn the_arn_of_a_deleted_resource_is_refused_with_the_same_sentence() {
    let emulator = Emulator::new(REGION);
    let created = emulator
        .create_domain(&json!({ "name": "clinic-deleted", "tags": { "env": "prod" } }))
        .await;
    let arn = string_at(&created, "arn");
    let domain_id = string_at(&created, "domainId");

    // While the domain is still held its tags are served, so the refusal below is the
    // deletion's doing rather than the ARN's shape.
    let listed = send(&emulator, "GET", &tags_path(&arn), None).await;
    assert_eq!(
        listed.status().as_u16(),
        200,
        "a held domain's tags are served, got {}",
        listed.status()
    );

    let deleted = send(&emulator, "DELETE", &format!("/domain/{domain_id}"), None).await;
    assert_eq!(
        deleted.status().as_u16(),
        200,
        "DeleteDomain of a live domain, got {}",
        deleted.status()
    );

    // Wait for the CONDITION the rule is about — the domain has stopped resolving — by
    // looking again until it holds or the generous deadline passes.
    let started = Instant::now();
    loop {
        let read = send(&emulator, "GET", &format!("/domain/{domain_id}"), None).await;
        if read.status().as_u16() == 404 {
            break;
        }
        assert!(
            started.elapsed() < DELETION_DEADLINE,
            "the deletion of {domain_id} never completed: GetDomain still answers {}",
            read.status()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    for (operation, method, path, body) in arn_addressed(&arn) {
        let label = format!("{operation}: the ARN of a deleted domain");
        let response = send(&emulator, method, &path, body.as_ref()).await;
        assert_eq!(
            response.status().as_u16(),
            404,
            "case {label:?}: expected HTTP 404, got {}",
            response.status()
        );
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        let stated = message(&label, &parsed);
        assert_eq!(
            stated, RESOURCE_NOT_FOUND,
            "case {label:?}: expected {RESOURCE_NOT_FOUND:?}, got {stated:?}"
        );
        names_the_shape(&label, &response, "ResourceNotFoundException");
    }

    // And the tag set of the deleted resource is gone with it rather than reported beside
    // the refusal: a refusal body carries the exception's own member and nothing else.
    let listed = send(&emulator, "GET", &tags_path(&arn), None).await;
    let parsed: Value = serde_json::from_slice(listed.body()).unwrap_or(Value::Null);
    assert!(
        parsed.get("tags").is_none(),
        "a refusal reports no tag set, got {parsed}"
    );
}
