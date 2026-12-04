// SPDX-License-Identifier: CC0-1.0

//! WHERE the tag set an SdiSource body reports comes from, on every path that
//! reports a source.
//!
//! RULE: a response that reports an SdiSource reports THAT source's stored tag
//! set with it, as a map that is always PRESENT — the empty map for a source
//! carrying none — read out of the store at the instant of the answer, so it is
//! per-source, follows whatever the tag writers have since stored, and is never
//! the echo of the request that happened to produce the body.
//!
//! `crate::sdi_source_tags_and_statuses` asserts the rule over the tag sets a
//! single source can carry; this suite asserts the same rule over the PATHS that
//! report a source, which is the other axis it generalises over:
//!
//! * several sources in ONE account, each reporting its own set (a write to one
//!   leaves the others alone);
//! * the idempotent replay of `CreateSdiSource` (same `@idempotencyToken`
//!   `RequestId`), whose body is the stored source and so carries the tags the
//!   writers added AFTER the first create, not the create request's map;
//! * a source an input is using (`IN_USE`), and
//! * a source already in the terminal `DELETED` state, read back through
//!   `DescribeSdiSource` after the delete that reported it.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::support::percent_encoded;
use crate::wire::{call, medialive};

/// The collection URI the SdiSource operations are bound to
/// (`smithy_query(query="operation", operation="CreateSdiSource,DescribeSdiSource")`:
/// `POST /prod/sdiSources`, `GET /prod/sdiSources/{SdiSourceId}`).
const SDI_SOURCES: &str = "/prod/sdiSources";

/// The URI the tag operations are bound to
/// (`smithy_query(query="operation", operation="CreateTags,DeleteTags")`:
/// `POST`/`DELETE /prod/tags/{ResourceArn}`).
const TAGS: &str = "/prod/tags";

/// The recorded success status of a MediaLive create (see `CreateSdiSource`'s
/// `SUCCESS_STATUS`).
const CREATED: u16 = 201;

/// One source under test: the case name, the pairs its create carries (`None` for
/// a create naming no `Tags` member at all) and the `Type`/`Mode` it is created
/// with.
struct Row {
    case: &'static str,
    tags: Option<Vec<(&'static str, &'static str)>>,
    r#type: &'static str,
    mode: Option<&'static str>,
}

/// The sources this suite holds in one account. The rows differ along the tag
/// set — absent, empty, one pair, several keys differing only in case, a
/// non-ASCII key and value, an empty value — and along the source's own
/// `Type`/`Mode` (`smithy_query(query="shape", shape="SdiSourceType,SdiSourceMode")`:
/// SINGLE | QUAD, QUADRANT | INTERLEAVE), because that is what the rule
/// generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded case: a create that names no tags at all.
            case: "no tags member",
            tags: None,
            r#type: "SINGLE",
            mode: None,
        },
        Row {
            case: "an explicitly empty map",
            tags: Some(Vec::new()),
            r#type: "QUAD",
            mode: Some("QUADRANT"),
        },
        Row {
            case: "one pair",
            tags: Some(vec![("owner", "video")]),
            r#type: "SINGLE",
            mode: None,
        },
        Row {
            // Tag keys are case-sensitive, so keys differing only in case are
            // different keys.
            case: "keys differing only in case",
            tags: Some(vec![("Owner", "video"), ("owner", "audio"), ("env", "test")]),
            r#type: "QUAD",
            mode: Some("INTERLEAVE"),
        },
        Row {
            // Tag keys and values are Unicode text and may carry characters the
            // URI and the JSON body both have to survive.
            case: "a non-ASCII key and value",
            tags: Some(vec![("estúdio", "caméra-à/b c:d+e&f")]),
            r#type: "SINGLE",
            mode: None,
        },
        Row {
            case: "an empty value",
            tags: Some(vec![("placeholder", "")]),
            r#type: "QUAD",
            mode: Some("QUADRANT"),
        },
    ]
}

/// A tag set as a request body carries it, and as a response must report it.
fn tag_map(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), json!(value)))
        .collect()
}

/// The `tags` member an SdiSource body carries: the map the source holds, always
/// present — `{}` for a source carrying none. A body that omits the key, or
/// reports another set, fails here naming the case and what was found.
fn assert_tags(case: &str, who: &str, source: &Value, expected: &Map<String, Value>) {
    assert_eq!(
        source.get("tags"),
        Some(&Value::Object(expected.clone())),
        "case {case:?}: {who}: a reported source carries its stored tag set as a map that is \
         always present, expected {expected:?}, got {:?} in {source}",
        source.get("tags")
    );
}

/// `CreateSdiSource`, answering the reported source.
async fn create(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, response) = call(router, "POST", SDI_SOURCES, Some(body)).await;
    assert_eq!(
        status, CREATED,
        "case {case:?}: CreateSdiSource: expected {CREATED}, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `DescribeSdiSource`, answering the reported source.
async fn describe(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, response) = call(router, "GET", &format!("{SDI_SOURCES}/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSdiSource: expected 200, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `UpdateSdiSource` (`PUT /prod/sdiSources/{SdiSourceId}`), answering the
/// reported source.
async fn update(router: &MultiServiceRouter, case: &str, id: &str, body: Value) -> Value {
    let (status, response) = call(router, "PUT", &format!("{SDI_SOURCES}/{id}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateSdiSource: expected 200, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `DeleteSdiSource`, answering the source it reports deleted.
async fn delete(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, response) = call(router, "DELETE", &format!("{SDI_SOURCES}/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteSdiSource: expected 200, got {status}: {response}"
    );
    response["sdiSource"].clone()
}

/// `CreateTags` on an ARN: the tag writer every MediaLive resource shares.
async fn create_tags(router: &MultiServiceRouter, case: &str, arn: &str, pairs: &[(&str, &str)]) {
    let uri = format!("{TAGS}/{}", percent_encoded(arn));
    let body = json!({ "tags": Value::Object(tag_map(pairs)) });
    let (status, response) = call(router, "POST", &uri, Some(body)).await;
    assert_eq!(
        status, 204,
        "case {case:?}: CreateTags: expected 204, got {status}: {response}"
    );
}

/// `DeleteTags` on an ARN. `TagKeys` is an `@httpQuery` list, so each key is one
/// repetition of the `tagKeys` parameter.
async fn delete_tags(router: &MultiServiceRouter, case: &str, arn: &str, keys: &[&str]) {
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

/// One source's create body, named after its row so the account-wide name rule
/// `CreateSdiSource` enforces is satisfied.
fn create_body(row: &Row, name: &str) -> Value {
    let mut body = json!({ "name": name, "type": row.r#type });
    if let Some(mode) = row.mode {
        body["mode"] = json!(mode);
    }
    if let Some(pairs) = &row.tags {
        body["tags"] = Value::Object(tag_map(pairs));
    }
    body
}

/// A source as this suite tracks it: the id and ARN the create minted, and the
/// tag set the store currently holds for it.
struct Source {
    case: &'static str,
    id: String,
    arn: String,
    tags: Map<String, Value>,
}

/// Create every row in one account, asserting each create reports its own stored
/// set.
async fn populate(router: &MultiServiceRouter) -> Vec<Source> {
    let mut sources = Vec::new();
    for (index, row) in rows().iter().enumerate() {
        let name = format!("camera-{index}");
        let created = create(router, row.case, create_body(row, &name)).await;
        let expected = tag_map(row.tags.as_deref().unwrap_or_default());
        assert_tags(row.case, "CreateSdiSource", &created, &expected);
        sources.push(Source {
            case: row.case,
            id: created["id"].as_str().unwrap_or_default().to_string(),
            arn: created["arn"].as_str().unwrap_or_default().to_string(),
            tags: expected,
        });
    }
    sources
}

/// The rule over the sources ONE account holds: every reporting path answers
/// each source's own stored set, and a tag written to or removed from one source
/// moves that source's map alone.
#[tokio::test]
async fn each_source_in_an_account_reports_its_own_stored_tag_set() {
    let router = medialive();
    let mut sources = populate(&router).await;

    // The read and the update report the same per-source set the create did.
    for source in &sources {
        let described = describe(&router, source.case, &source.id).await;
        assert_tags(source.case, "DescribeSdiSource", &described, &source.tags);
        let updated = update(
            &router,
            source.case,
            &source.id,
            json!({ "type": "QUAD", "mode": "INTERLEAVE" }),
        )
        .await;
        assert_tags(source.case, "UpdateSdiSource", &updated, &source.tags);
    }

    // A write to the FIRST source's tags moves that source's map and no other's:
    // each body is read out of the store under its own ARN.
    let written = [("written-by-create-tags", "yes")];
    let first = &sources[0];
    create_tags(&router, first.case, &first.arn, &written).await;
    sources[0].tags.insert(
        written[0].0.to_string(),
        json!(written[0].1),
    );
    for source in &sources {
        let described = describe(&router, source.case, &source.id).await;
        assert_tags(
            source.case,
            "DescribeSdiSource after a write to another source",
            &described,
            &source.tags,
        );
    }

    // And so does a removal: emptying a source of tags leaves the map present
    // and empty, not absent.
    for source in &mut sources {
        let keys: Vec<String> = source.tags.keys().cloned().collect();
        if !keys.is_empty() {
            let borrowed: Vec<&str> = keys.iter().map(String::as_str).collect();
            delete_tags(&router, source.case, &source.arn, &borrowed).await;
            source.tags = Map::new();
        }
        let described = describe(&router, source.case, &source.id).await;
        assert_tags(
            source.case,
            "DescribeSdiSource after DeleteTags",
            &described,
            &source.tags,
        );
    }
}

/// The two paths that report a source whose life is ending or over: the delete,
/// whose body is the last view of the resource, and the read of the source it
/// left in the terminal `DELETED` state. Both carry the set the source was left
/// with.
#[tokio::test]
async fn the_delete_and_the_read_of_a_deleted_source_both_carry_its_tags() {
    let router = medialive();
    let sources = populate(&router).await;

    for source in &sources {
        let deleted = delete(&router, source.case, &source.id).await;
        assert_tags(source.case, "DeleteSdiSource", &deleted, &source.tags);
        assert_eq!(
            deleted["state"],
            json!("DELETED"),
            "case {:?}: expected the deleted source to be DELETED, got {deleted}",
            source.case
        );

        // The record stays readable in that terminal state, still reporting the
        // tag set it held.
        let described = describe(&router, source.case, &source.id).await;
        assert_tags(
            source.case,
            "DescribeSdiSource of a DELETED source",
            &described,
            &source.tags,
        );
    }
}

/// The idempotent replay of the create: a second `CreateSdiSource` carrying a
/// `RequestId` an earlier one used answers with the STORED source, so its `tags`
/// is the set the store holds NOW — including a pair a tag writer added after the
/// first create — and not the map either request body carried.
#[tokio::test]
async fn a_replayed_create_reports_the_stored_tag_set_rather_than_the_request_echo() {
    // (case, the tags the first create carries, the tags the replay carries)
    let rows: Vec<(&str, Value, Value)> = vec![
        ("the replay repeats the tags", json!({ "owner": "video" }), json!({ "owner": "video" })),
        (
            "the replay names other tags",
            json!({ "owner": "video" }),
            json!({ "owner": "audio", "env": "test" }),
        ),
        (
            "the replay names no tags",
            json!({ "owner": "video" }),
            Value::Null,
        ),
        (
            "the first create named no tags",
            Value::Null,
            json!({ "owner": "video" }),
        ),
    ];

    for (case, first_tags, replay_tags) in rows {
        let router = medialive();
        let token = "replayed-token";

        let mut first = json!({ "name": "replayed", "type": "SINGLE", "requestId": token });
        if !first_tags.is_null() {
            first["tags"] = first_tags.clone();
        }
        let created = create(&router, case, first).await;
        let id = created["id"].as_str().unwrap_or_default().to_string();
        let arn = created["arn"].as_str().unwrap_or_default().to_string();

        let mut stored = first_tags
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert_tags(case, "CreateSdiSource", &created, &stored);

        // A tag written between the create and its replay is part of the stored
        // source, so the replay must report it.
        create_tags(&router, case, &arn, &[("added-after-the-create", "yes")]).await;
        stored.insert("added-after-the-create".to_string(), json!("yes"));

        let mut replay = json!({ "name": "replayed", "type": "SINGLE", "requestId": token });
        if !replay_tags.is_null() {
            replay["tags"] = replay_tags;
        }
        let replayed = create(&router, case, replay).await;
        assert_eq!(
            replayed["id"].as_str().unwrap_or_default(),
            id,
            "case {case:?}: expected the replay to answer with the source the first create \
             made, got {replayed}"
        );
        assert_tags(case, "the replayed CreateSdiSource", &replayed, &stored);
    }
}

/// A source an input is USING reports the same stored tag set as any other: the
/// derived `State`/`Inputs` members and the tag map are read out of the same
/// store in the same answer.
#[tokio::test]
async fn a_source_an_input_is_using_reports_its_tags_too() {
    let router = medialive();
    let case = "in use by an input";
    let source = create(
        &router,
        case,
        json!({ "name": "wired", "type": "SINGLE", "tags": { "owner": "video" } }),
    )
    .await;
    let id = source["id"].as_str().unwrap_or_default().to_string();
    let expected = tag_map(&[("owner", "video")]);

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
    let input_id = response["input"]["id"].as_str().unwrap_or_default().to_string();

    let described = describe(&router, case, &id).await;
    assert_tags(case, "DescribeSdiSource while in use", &described, &expected);
    assert_eq!(
        described["inputs"],
        json!([input_id]),
        "case {case:?}: expected the source to report the input using it, got {described}"
    );
    assert_eq!(
        described["state"],
        json!("IN_USE"),
        "case {case:?}: expected a source an input is using to be IN_USE, got {described}"
    );

    // The update of such a source reports the same set.
    let updated = update(&router, case, &id, json!({ "name": "wired-renamed" })).await;
    assert_tags(case, "UpdateSdiSource while in use", &updated, &expected);
}
