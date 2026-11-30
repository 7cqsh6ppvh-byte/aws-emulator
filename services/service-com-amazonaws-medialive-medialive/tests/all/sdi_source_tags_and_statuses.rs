// SPDX-License-Identifier: CC0-1.0

//! What every MediaLive SdiSource response reports about the source, where the
//! source's TAGS are read from, and the success statuses the create and the
//! delete answer with, end to end over the restJson1 wire.
//!
//! Two rules, each asserted over a table of inputs — the recorded
//! `medialive-sdi-source-lifecycle` case (an untagged SINGLE source) is ONE row:
//!
//! 1. An operation that reports an SdiSource reports the source's TAG SET with it,
//!    as a map that is always PRESENT — the empty map for a source carrying none —
//!    read out of the STORE rather than echoed from the request that created the
//!    source, so it tracks what the tag writers (`CreateTags`, `DeleteTags`) have
//!    since stored and agrees with `ListTagsForResource`, the operation the model
//!    binds a tag set on. RECORDED behaviour: the responses of this family carry
//!    `tags` where the shipped model's `SdiSource` declares no such member, so the
//!    member is in the model this crate serves from.
//! 2. `CreateSdiSource` answers `201 Created` and `DeleteSdiSource` answers
//!    `200 OK`: the recorded success statuses, where the model's `@http` codes
//!    say 200 and 202.
//!
//! The rows differ along the tag set (absent, empty, one pair, several, a value
//! with non-ASCII and reserved characters, the published maximum of
//! [`MAX_RESOURCE_TAGS`] pairs) and along the source's own `Type`/`Mode`,
//! because that is what the rules generalise over.

use serde_json::{json, Map, Value};
use service_com_amazonaws_medialive_medialive::state::MAX_RESOURCE_TAGS;
use smithy_server_runtime::MultiServiceRouter;

use crate::support::percent_encoded;
use crate::wire::{call, error_code, medialive};

/// The collection URI `CreateSdiSource` is bound to
/// (`smithy_query(query="operation", operation="CreateSdiSource")`:
/// `POST /prod/sdiSources`).
const SDI_SOURCES: &str = "/prod/sdiSources";

/// The URI the tag operations are bound to
/// (`smithy_query(query="operation", operation="CreateTags,DeleteTags")`:
/// `POST`/`DELETE /prod/tags/{ResourceArn}`).
const TAGS: &str = "/prod/tags";

/// The recorded success status of a MediaLive create: `201 Created`, where the
/// model declares `@http` code 200 (see `CreateSdiSource`'s `SUCCESS_STATUS`).
const CREATED: u16 = 201;

/// The recorded success status of `DeleteSdiSource`: `200 OK`, where the model
/// declares `@http` code 202 (see `DeleteSdiSource`'s `SUCCESS_STATUS`). The
/// deletion is complete when the call returns, so there is nothing to poll.
const DELETED_OK: u16 = 200;

/// One row's tag set: the pairs the create carries, or `None` for a create that
/// names no `Tags` member at all.
type TagPairs = Option<Vec<(String, String)>>;

/// A tag set as a request body carries it.
fn tag_body(pairs: &[(String, String)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect(),
    )
}

/// The same pairs as the map a response must report.
fn expected_map(pairs: &[(String, String)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| (key.clone(), json!(value)))
        .collect()
}

/// The `tags` member an SdiSource body carries: the map the source holds, always
/// present — `{}` for a source carrying none. A body that omits the key, or
/// reports another set, fails here naming the case and what was found.
fn projected_tags(case: &str, who: &str, source: &Value, expected: &Map<String, Value>) {
    assert_eq!(
        source.get("tags"),
        Some(&Value::Object(expected.clone())),
        "case {case:?}: {who}: a reported source carries its stored tag set as a map that \
         is always present, expected {expected:?}, got {:?} in {source}",
        source.get("tags")
    );
}

/// Every member `SdiSource` declares, as the model spells the wire keys
/// (`smithy_query(query="shape",shape="SdiSource")`, `tags` being the member the
/// recorded responses carry and the one the overlay model
/// `smithy-model/local-additions.json` adds — see `smithy-model/LOCAL-ADDITIONS.md`).
/// A reported source may carry any subset of these and nothing else.
const SDI_SOURCE_MEMBERS: [&str; 8] =
    ["arn", "id", "inputs", "mode", "name", "state", "tags", "type"];

/// The member the overlay adds to the snapshot's `SdiSource`, by its model name.
const LOCAL_MEMBER: &str = "Tags";

/// The `SdiSource` shape id both models declare.
const SDI_SOURCE_SHAPE: &str = "com.amazonaws.medialive#SdiSource";

/// The members one model file declares for `SDI_SOURCE_SHAPE`, each with the target
/// and `jsonName` it declares them under.
fn declared_members(model: &str) -> Map<String, Value> {
    let parsed: Value = serde_json::from_str(model).expect("the model file parses as JSON");
    parsed["shapes"][SDI_SOURCE_SHAPE]["members"]
        .as_object()
        .cloned()
        .unwrap_or_else(|| panic!("{SDI_SOURCE_SHAPE} must be declared, got {parsed:?}"))
}

/// RULE: the overlay the `SdiSource` type is generated from restates the published
/// snapshot's own member list in full — same targets, same `jsonName`s — and adds
/// exactly the one member AWS answers with that the snapshot does not declare. A
/// snapshot refreshed with another member, a changed target or a changed wire key
/// fails here, which is where the local declaration should give way to the modelled
/// shape.
#[test]
fn the_overlay_restates_the_snapshot_and_adds_only_the_recorded_member() {
    let snapshot = declared_members(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-medialive-medialive.json"
    )));
    let overlay = declared_members(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/local-additions.json"
    )));

    for (member, declared) in &snapshot {
        let restated = overlay.get(member).unwrap_or_else(|| {
            panic!("case {member:?}: the overlay must restate every member the snapshot declares")
        });
        assert_eq!(
            restated.get("target"),
            declared.get("target"),
            "case {member:?}: the overlay must restate the snapshot's target, got {restated:?} \
             against {declared:?}"
        );
        assert_eq!(
            restated["traits"]["smithy.api#jsonName"],
            declared["traits"]["smithy.api#jsonName"],
            "case {member:?}: the overlay must restate the snapshot's wire key, got {restated:?} \
             against {declared:?}"
        );
    }

    let added: Vec<&String> = overlay
        .keys()
        .filter(|member| !snapshot.contains_key(*member))
        .collect();
    assert_eq!(
        added,
        vec![&LOCAL_MEMBER.to_string()],
        "the overlay must add exactly the member the recorded responses carry, got {added:?}"
    );
    assert!(
        !snapshot.contains_key(LOCAL_MEMBER),
        "the snapshot declares {LOCAL_MEMBER} itself now, so the local declaration should give \
         way to the modelled shape"
    );
}

/// Every key a reported SdiSource carries is one its shape declares.
fn only_modelled_members(case: &str, who: &str, source: &Value) {
    let body = source.as_object().unwrap_or_else(|| {
        panic!("case {case:?}: {who}: expected an SdiSource object, got {source}")
    });
    for key in body.keys() {
        assert!(
            SDI_SOURCE_MEMBERS.contains(&key.as_str()),
            "case {case:?}: {who}: {key:?} is not a member `SdiSource` declares \
             ({SDI_SOURCE_MEMBERS:?}), got {source}"
        );
    }
}

/// `CreateSdiSource`, answering the reported source with the recorded create
/// status asserted.
async fn create(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, response) = call(router, "POST", SDI_SOURCES, Some(body)).await;
    assert_eq!(
        status, CREATED,
        "case {case:?}: CreateSdiSource: expected {CREATED}, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `DescribeSdiSource`, answering the reported source with its 200 asserted.
async fn describe(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, response) = call(router, "GET", &format!("{SDI_SOURCES}/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSdiSource: expected 200, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `UpdateSdiSource` (`PUT /prod/sdiSources/{SdiSourceId}`), answering the
/// reported source with its 200 asserted.
async fn update(router: &MultiServiceRouter, case: &str, id: &str, body: Value) -> Value {
    let (status, response) =
        call(router, "PUT", &format!("{SDI_SOURCES}/{id}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateSdiSource: expected 200, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `DeleteSdiSource`, answering its status and the body it carried.
async fn delete(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    let (status, response) = call(router, "DELETE", &format!("{SDI_SOURCES}/{id}"), None).await;
    if status == DELETED_OK {
        (status, response["sdiSource"].clone())
    } else {
        (status, response)
    }
}

/// `ListTagsForResource` on an ARN: the ONE operation the model binds a tag set
/// on, and so the one place a source's stored tags are read from. The member is
/// always the map it is modelled as, empty when the resource carries no tags.
async fn listed_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> Map<String, Value> {
    let uri = format!("{TAGS}/{}", percent_encoded(arn));
    let (status, response) = call(router, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource: expected 200, got {status}: {response}"
    );
    match response.get("tags") {
        Some(Value::Object(tags)) => tags.clone(),
        other => panic!(
            "case {case:?}: ListTagsForResource: expected tags to be a map, got {other:?} \
             in {response}"
        ),
    }
}

/// `CreateTags` on an ARN: the tag writer every MediaLive resource shares.
async fn create_tags(router: &MultiServiceRouter, case: &str, arn: &str, body: Value) {
    let uri = format!("{TAGS}/{}", percent_encoded(arn));
    let (status, response) = call(router, "POST", &uri, Some(body)).await;
    assert_eq!(
        status, 204,
        "case {case:?}: CreateTags: expected 204, got {status}: {response}"
    );
}

/// `DeleteTags` on an ARN. `TagKeys` is an `@httpQuery` list, so each key is one
/// repetition of the `tagKeys` parameter.
async fn delete_tags(router: &MultiServiceRouter, case: &str, arn: &str, keys: &[String]) {
    let query = keys
        .iter()
        .map(|key| format!("tagKeys={}", percent_encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    let uri = format!("{TAGS}/{}?{query}", percent_encoded(arn));
    let (status, response) = call(router, "DELETE", &uri, None).await;
    assert_eq!(
        status, 204,
        "case {case:?}: DeleteTags: expected 204, got {status}: {response}"
    );
}

/// The tag sets the tables below span. A row is (case, the pairs a create
/// carries or `None` for a create that names no `Tags`).
fn tag_rows() -> Vec<(String, TagPairs)> {
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    vec![
        // The recorded case: a create that names no tags at all.
        ("no tags member".to_string(), None),
        ("an explicitly empty map".to_string(), Some(Vec::new())),
        (
            "one pair".to_string(),
            Some(vec![pair("owner", "video")]),
        ),
        (
            "three pairs".to_string(),
            Some(vec![
                pair("owner", "video"),
                pair("env", "test"),
                pair("cost-centre", "1234"),
            ]),
        ),
        (
            // Tag values are Unicode text and may carry characters the URI and
            // the JSON body both have to survive.
            "a non-ASCII value with reserved characters".to_string(),
            Some(vec![pair("studio", "caméra-à/b c:d+e&f")]),
        ),
        (
            // The published maximum: "Maximum number of tags per resource — 50"
            // (`MAX_RESOURCE_TAGS`).
            format!("the maximum of {MAX_RESOURCE_TAGS} pairs"),
            Some(
                (0..MAX_RESOURCE_TAGS)
                    .map(|index| (format!("key-{index}"), format!("value-{index}")))
                    .collect(),
            ),
        ),
    ]
}

/// Rule 1: an operation that reports an SdiSource reports the source's stored tag
/// set with it, as a map that is always present — read out of the store rather than
/// echoed from any one request, so it tracks what the tag writers have since stored
/// and agrees with `ListTagsForResource`.
#[tokio::test]
async fn an_sdi_source_body_carries_the_stored_tag_set_and_so_does_the_listing() {
    for (case, pairs) in tag_rows() {
        let router = medialive();

        let mut request = json!({ "name": "curling-cameraA", "type": "SINGLE" });
        if let Some(pairs) = &pairs {
            request["tags"] = tag_body(pairs);
        }
        let stored = pairs.clone().unwrap_or_default();
        let at_birth = expected_map(&stored);

        // The create stores the tag set and reports it back.
        let created = create(&router, &case, request).await;
        projected_tags(&case, "CreateSdiSource", &created, &at_birth);
        only_modelled_members(&case, "CreateSdiSource", &created);
        let id = created["id"].as_str().unwrap_or_default().to_string();
        let arn = created["arn"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            listed_tags(&router, &case, &arn).await,
            at_birth,
            "case {case:?}: expected ListTagsForResource to report the stored tags"
        );

        // So does the read.
        let described = describe(&router, &case, &id).await;
        projected_tags(&case, "DescribeSdiSource", &described, &at_birth);
        only_modelled_members(&case, "DescribeSdiSource", &described);

        // `UpdateSdiSource` carries no `Tags` member of its own
        // (`smithy_query(query="operation", operation="UpdateSdiSource")`), so an
        // update leaves the stored set alone — and reports that same set.
        let updated = update(&router, &case, &id, json!({ "name": "renamed" })).await;
        projected_tags(&case, "UpdateSdiSource", &updated, &at_birth);
        only_modelled_members(&case, "UpdateSdiSource", &updated);
        assert_eq!(
            listed_tags(&router, &case, &arn).await,
            at_birth,
            "case {case:?}: expected the update to leave the stored tags alone"
        );

        // A tag written after the create shows up in the listing: the map is the
        // stored set, not the create request's echo. Writing one more key onto a
        // full resource is refused, so the maximum row overwrites a key it
        // already has instead of adding one.
        let (written_key, written_value) = if stored.len() >= MAX_RESOURCE_TAGS {
            (stored[0].0.clone(), "rewritten".to_string())
        } else {
            ("added-by-create-tags".to_string(), "yes".to_string())
        };
        create_tags(
            &router,
            &case,
            &arn,
            json!({ "tags": tag_body(&[(written_key.clone(), written_value.clone())]) }),
        )
        .await;
        let mut after_write = at_birth.clone();
        after_write.insert(written_key.clone(), json!(written_value));
        assert_eq!(
            listed_tags(&router, &case, &arn).await,
            after_write,
            "case {case:?}: expected the written tag in the listed map"
        );
        // And the source's own projection follows the STORE, so the tag the writer
        // added is in it too.
        let described = describe(&router, &case, &id).await;
        projected_tags(
            &case,
            "DescribeSdiSource after CreateTags",
            &described,
            &after_write,
        );
        let updated = update(&router, &case, &id, json!({ "type": "QUAD" })).await;
        projected_tags(
            &case,
            "UpdateSdiSource after CreateTags",
            &updated,
            &after_write,
        );

        // Emptying the resource of tags leaves a map in the listing and in the
        // source's own projection, not an absent member.
        let keys: Vec<String> = after_write.keys().cloned().collect();
        delete_tags(&router, &case, &arn, &keys).await;
        assert_eq!(
            listed_tags(&router, &case, &arn).await,
            Map::new(),
            "case {case:?}: expected an emptied tag set to list as {{}}"
        );
        let described = describe(&router, &case, &id).await;
        projected_tags(
            &case,
            "DescribeSdiSource after DeleteTags",
            &described,
            &Map::new(),
        );

        // And the delete, which reports the source it deleted, carries the tag set
        // that source was left with.
        let (status, deleted) = delete(&router, &id).await;
        assert_eq!(
            status, DELETED_OK,
            "case {case:?}: DeleteSdiSource: expected {DELETED_OK}, got {status}: {deleted}"
        );
        projected_tags(&case, "DeleteSdiSource", &deleted, &Map::new());
        only_modelled_members(&case, "DeleteSdiSource", &deleted);
        assert_eq!(
            deleted["state"],
            json!("DELETED"),
            "case {case:?}: expected the deleted source to be DELETED, got {:?}",
            deleted["state"]
        );
    }
}

/// Rule 2: `CreateSdiSource` answers `201 Created` and `DeleteSdiSource` answers
/// `200 OK`, whatever the source carries — while the REFUSALS keep their own
/// modelled statuses, so the change is scoped to the success path.
///
/// The rows differ along the create's `Type`, `Mode`, `Tags` and `RequestId`,
/// including a retry of an earlier token (which answers with the source that
/// create made, under the same created status), because that is the set of
/// requests the rule covers.
#[tokio::test]
async fn the_create_and_delete_answer_the_recorded_success_statuses() {
    // (case, the create body, a second create body whose answer must be the
    // same source — `None` when the row creates only once)
    let rows: Vec<(String, Value, Option<Value>)> = vec![
        (
            "SINGLE, no mode, no tags".to_string(),
            json!({ "name": "camera-single", "type": "SINGLE" }),
            None,
        ),
        (
            "QUAD in QUADRANT".to_string(),
            json!({ "name": "camera-quad", "type": "QUAD", "mode": "QUADRANT" }),
            None,
        ),
        (
            "QUAD in INTERLEAVE, tagged".to_string(),
            json!({
                "name": "camera-interleave",
                "type": "QUAD",
                "mode": "INTERLEAVE",
                "tags": { "owner": "video" },
            }),
            None,
        ),
        (
            "no member at all".to_string(),
            json!({}),
            None,
        ),
        (
            "a retried create".to_string(),
            json!({ "name": "idempotent", "type": "SINGLE", "requestId": "token-a" }),
            Some(json!({ "name": "idempotent", "type": "SINGLE", "requestId": "token-a" })),
        ),
    ];

    for (case, first, retry) in rows {
        let router = medialive();
        let created = create(&router, &case, first).await;
        let id = created["id"].as_str().unwrap_or_default().to_string();

        if let Some(retry) = retry {
            // The retry is still a create: same status, same source.
            let again = create(&router, &case, retry).await;
            assert_eq!(
                again, created,
                "case {case:?}: expected the retry to answer with the first source, got {again}"
            );
        }

        let (status, deleted) = delete(&router, &id).await;
        assert_eq!(
            status, DELETED_OK,
            "case {case:?}: DeleteSdiSource: expected {DELETED_OK}, got {status}: {deleted}"
        );
        assert_eq!(
            deleted["id"], created["id"],
            "case {case:?}: expected the delete to report the source it deleted, got {deleted}"
        );

        // A repeated delete of an already DELETED source is the same completed
        // answer, not an accepted-and-pending one.
        let (status, again) = delete(&router, &id).await;
        assert_eq!(
            status, DELETED_OK,
            "case {case:?}: repeated DeleteSdiSource: expected {DELETED_OK}, got {status}: {again}"
        );

        // The refusals are untouched: an id no source has is still a 404.
        let (status, body) = delete(&router, "9999999").await;
        assert_eq!(
            status, 404,
            "case {case:?}: DeleteSdiSource(unknown): expected 404, got {status}: {body}"
        );
        assert_eq!(
            error_code(status, &body),
            "NotFoundException",
            "case {case:?}: DeleteSdiSource(unknown): expected NotFoundException, got {body}"
        );
    }
}

/// Rule 2, the refusal the status change must not swallow: a source an input is
/// using cannot be deleted at all, so the 409 is answered instead of the
/// recorded 200.
#[tokio::test]
async fn a_source_in_use_is_still_refused_rather_than_answered_with_the_success_status() {
    let router = medialive();
    let case = "in use";
    let source = create(
        &router,
        case,
        json!({ "name": "wired", "type": "SINGLE", "tags": { "owner": "video" } }),
    )
    .await;
    let id = source["id"].as_str().unwrap_or_default().to_string();
    let arn = source["arn"].as_str().unwrap_or_default().to_string();

    let (status, response) = call(
        &router,
        "POST",
        "/prod/inputs",
        Some(json!({ "name": "sdi-input", "type": "SDI", "sdiSources": [id.clone()] })),
    )
    .await;
    assert_eq!(
        status, CREATED,
        "case {case:?}: CreateInput: expected {CREATED}, got {status}: {response}"
    );

    let (status, body) = delete(&router, &id).await;
    assert_eq!(
        status, 409,
        "case {case:?}: expected deleting a source in use to conflict, got {status}: {body}"
    );
    assert_eq!(
        error_code(status, &body),
        "ConflictException",
        "case {case:?}: expected ConflictException, got {body}"
    );

    // The refused delete changed nothing — the source is still there, reporting
    // the members its shape declares, and its stored tag set is still listed.
    let described = describe(&router, case, &id).await;
    projected_tags(
        case,
        "DescribeSdiSource after a refused delete",
        &described,
        &expected_map(&[("owner".to_string(), "video".to_string())]),
    );
    only_modelled_members(case, "DescribeSdiSource after a refused delete", &described);
    assert_eq!(
        listed_tags(&router, case, &arn).await,
        expected_map(&[("owner".to_string(), "video".to_string())]),
        "case {case:?}: expected the refused delete to leave the tags alone"
    );
}
