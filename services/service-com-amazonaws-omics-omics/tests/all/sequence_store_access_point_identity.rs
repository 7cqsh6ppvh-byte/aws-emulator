// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two things a sequence store's create answers about the
//! store's own identity: WHICH access point its objects are reached through, and WHICH
//! set-level tag keys it propagates to those objects.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns.
//!
//! The rules under test:
//!
//! * the S3 access point a sequence store is fronted by is named FOR THAT STORE: its name
//!   is the account that owns the store joined to the store's own id, so the
//!   `s3Access.s3AccessPointArn` of a response names the very store that response
//!   identifies as `id`, the alias the store's objects are addressed under leads with that
//!   same name, and no two stores of one account name one access point;
//! * a store propagates the set-level tag keys its create configured — as the set they are
//!   — and, when the create configured none at all, the keys every sequence store
//!   propagates by default; the keys a store holds come from that member alone, never from
//!   the store's own `tags`, and the default is not mixed into a list the create named.
//!
//! The service-assigned part of an alias is environment-specific — a client reads it off
//! the store rather than constructing it — so nothing here asserts its value.

use serde_json::{json, Value};

use crate::private_workflow_runs::{assert_members, emulator, ACCOUNT, REGION};
use crate::sequence_store_s3_access_alias::assert_s3_access_point_alias;
use crate::sequence_stores::{create_store, created_store_id, get_store};

/// The set-level tag keys a sequence store propagates to the S3 objects of its read sets
/// when `CreateSequenceStore` configures none of its own: the identifiers every read set of
/// a sequence store carries (`CreateMultipartReadSetUpload` requires a `sampleId` and a
/// `subjectId` of every one), each under the service's own tag key prefix.
pub(crate) const DEFAULT_PROPAGATED_SET_LEVEL_TAGS: &[&str] =
    &["omics:sampleId", "omics:subjectId"];

/// The published upper bound of the modelled `propagatedSetLevelTags` list (len 0..50).
/// Source: the `propagatedSetLevelTags` member of `CreateSequenceStoreRequest`.
const PROPAGATED_SET_LEVEL_TAGS_BOUND: usize = 50;

/// A row of the table: a create body, and the propagated tag keys the store it creates must
/// report — in the one order a set is reported in.
struct Row {
    /// How the row is reported in a failure, and the store's `name`.
    case: &'static str,
    /// The request body, without the `name` the row's `case` fills in.
    request: Value,
    /// The `propagatedSetLevelTags` the create and every later read must report.
    propagated: Vec<String>,
}

/// The keys the default rows expect, as owned strings.
fn default_keys() -> Vec<String> {
    DEFAULT_PROPAGATED_SET_LEVEL_TAGS
        .iter()
        .map(|key| (*key).to_string())
        .collect()
}

/// `count` distinct tag keys, each inside the modelled `TagKey` length (1..128), named so
/// that the list is already in the order a set of them is reported in.
fn tag_keys(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("propagated-{n:02}")).collect()
}

/// The table: one row per way a create can differ in what it says about propagation, so the
/// rule is asserted over the class and not over one request. The rows vary along whether the
/// member was omitted, empty or populated, the number of keys (up to the published bound),
/// their order and repetition, their form (plain and service-prefixed), and what else the
/// create carried — including a create whose own `tags` name entirely different keys.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that names only the store",
            request: json!({}),
            propagated: default_keys(),
        },
        Row {
            case: "a create that names every other optional member",
            request: json!({
                "description": "a store configured in every way but propagation",
                "eTagAlgorithmFamily": "SHA256up",
                "fallbackLocation": "s3://omics-emulator-fallback/identity/",
                "sseConfig": { "type": "KMS" },
                "s3AccessConfig": { "accessLogLocation": "s3://omics-emulator-logs/identity/" },
            }),
            propagated: default_keys(),
        },
        Row {
            // The keys a store propagates come from `propagatedSetLevelTags` alone: the
            // store's own tags are a different member and name different keys here.
            case: "a create whose own tags name other keys",
            request: json!({ "tags": { "cohort": "autumn", "project": "emulator" } }),
            propagated: default_keys(),
        },
        Row {
            // The empty list is a create that asked for no propagation at all, which is not
            // the same as a create that configured nothing.
            case: "a create that configured the empty list",
            request: json!({ "propagatedSetLevelTags": [] }),
            propagated: vec![],
        },
        Row {
            case: "a create that configured one key",
            request: json!({ "propagatedSetLevelTags": ["cohort"] }),
            propagated: vec!["cohort".to_string()],
        },
        Row {
            // A key named twice is one key, and the keys are reported in one order whatever
            // order the request listed them in.
            case: "a create that listed keys unsorted and repeated",
            request: json!({ "propagatedSetLevelTags": ["z-key", "a-key", "z-key"] }),
            propagated: vec!["a-key".to_string(), "z-key".to_string()],
        },
        Row {
            // A create that named ONE of the default keys propagates that key only: a
            // configured list is the list, never the default with the list added to it.
            case: "a create that configured one of the default keys",
            request: json!({ "propagatedSetLevelTags": ["omics:subjectId"] }),
            propagated: vec!["omics:subjectId".to_string()],
        },
        Row {
            case: "a create that configured keys at the published bound",
            request: json!({ "propagatedSetLevelTags": tag_keys(PROPAGATED_SET_LEVEL_TAGS_BOUND) }),
            propagated: tag_keys(PROPAGATED_SET_LEVEL_TAGS_BOUND),
        },
    ]
}

/// The request body for a row: its own members plus the `name` the row's `case` names it by.
fn request_for(row: &Row) -> Value {
    let mut body = row.request.as_object().cloned().unwrap_or_default();
    body.insert("name".to_string(), Value::String(row.case.to_string()));
    Value::Object(body)
}

/// The expected `propagatedSetLevelTags` of a row, as the wire carries it.
fn expected_propagated(row: &Row) -> Value {
    json!({
        "propagatedSetLevelTags":
            Value::Array(row.propagated.iter().map(|key| json!(key)).collect()),
    })
}

/// One string member of a response's `s3Access`, after asserting it is there.
fn s3_access_member(case: &str, body: &Value, name: &str) -> String {
    body.get("s3Access")
        .and_then(|access| access.get(name))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an s3Access.{name}, got {body:?}"))
        .to_string()
}

/// Assert the access point `arn` is the one named for the store `id`, and answer that
/// access point's name.
fn assert_access_point_named_for_store(case: &str, arn: &str, id: &str) -> String {
    let name = format!("{ACCOUNT}-{id}");
    assert_eq!(
        arn,
        format!("arn:aws:s3:{REGION}:{ACCOUNT}:accesspoint/{name}"),
        "case {case:?}: expected the ARN of the access point named for store {id}, got {arn:?}"
    );
    let resource = arn.rsplit_once(":accesspoint/").map(|(_, name)| name);
    assert_eq!(
        resource,
        Some(name.as_str()),
        "case {case:?}: expected the owning account and the store's own id as the access \
         point name, got {arn:?}"
    );
    name
}

/// The access point a created store reports is the one named for that store, in the create's
/// own answer and in every later read, and the alias its objects are addressed under leads
/// with that same name.
#[tokio::test]
async fn a_store_reports_the_access_point_named_for_it() {
    let router = emulator();
    let mut seen: Vec<(String, String)> = Vec::new();
    for row in rows() {
        let case = row.case;
        let (status, created) = create_store(&router, &request_for(&row)).await;
        let id = created_store_id(case, status, &created);

        let arn = s3_access_member(case, &created, "s3AccessPointArn");
        let name = assert_access_point_named_for_store(case, &arn, &id);

        // The store's own prefix is addressed under the alias of that same access point:
        // the bucket is the alias, which leads with the access point's name.
        let s3_uri = s3_access_member(case, &created, "s3Uri");
        let (bucket, key) = s3_uri
            .strip_prefix("s3://")
            .and_then(|address| address.split_once('/'))
            .map(|(bucket, key)| (bucket.to_string(), key.to_string()))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a bucket and a key in {s3_uri:?}")
            });
        assert_s3_access_point_alias(case, &bucket, &id);
        assert!(
            bucket.starts_with(&format!("{name}-")),
            "case {case:?}: expected the alias to lead with the access point name {name:?}, \
             got {bucket:?}"
        );
        assert_eq!(
            key,
            format!("{ACCOUNT}/sequenceStore/{id}/"),
            "case {case:?}: expected the store's own prefix as the s3Uri key, got {s3_uri:?}"
        );

        // A read re-derives nothing: it answers with the access point the create assigned.
        let (status, read) = get_store(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetSequenceStore, got {read:?}"
        );
        assert_eq!(
            read.get("s3Access"),
            created.get("s3Access"),
            "case {case:?}: expected the s3Access the create assigned, got {read:?}"
        );
        seen.push((id, name));
    }

    // No two stores of this account name one access point, and no store's access point
    // carries another store's id.
    for (id, name) in &seen {
        for (other_id, other_name) in &seen {
            if id == other_id {
                continue;
            }
            assert_ne!(
                name, other_name,
                "expected a different access point per store, got {name} for {id} and \
                 {other_id}"
            );
            assert!(
                !name.ends_with(&format!("-{other_id}")),
                "expected store {id}'s access point {name} to carry its own id, not \
                 {other_id}"
            );
        }
    }
}

/// A store propagates the keys its create configured, and the default keys when the create
/// configured none — in the create's own answer and in every later read.
#[tokio::test]
async fn a_store_reports_the_propagated_keys_its_create_configured() {
    let router = emulator();
    for row in rows() {
        let case = row.case;
        let (status, created) = create_store(&router, &request_for(&row)).await;
        let id = created_store_id(case, status, &created);

        assert_members(
            case,
            "CreateSequenceStore",
            &expected_propagated(&row),
            &created,
        );

        let (status, read) = get_store(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetSequenceStore, got {read:?}"
        );
        assert_members(case, "GetSequenceStore", &expected_propagated(&row), &read);
    }
}
