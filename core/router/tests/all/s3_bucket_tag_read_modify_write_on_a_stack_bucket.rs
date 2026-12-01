// SPDX-License-Identifier: CC0-1.0

//! Editing ONE tag of a bucket a CloudFormation stack provisioned, the only way
//! `PutBucketTagging` admits: read the whole tag set, change what is yours, and write the
//! whole set back.
//!
//! RULE: `PutBucketTagging` replaces a bucket's whole tag set, and the reserved `aws:`
//! namespace is closed to a REQUESTER only for the tags it would ADD or UPDATE — a submitted
//! set that states a reserved key with the value the bucket already holds for it neither adds
//! nor updates that tag, so it is served (HTTP 204) and the new set reads back, while a
//! submitted set that gives a reserved key another value, or names one the bucket does not
//! carry at all, is refused HTTP 400 `InvalidTag` with the fixed sentence S3's bucket tagging
//! path states for that reservation, and the bucket keeps the tag set it already had.
//!
//! The rule has to hold for the sets a CLIENT really submits, and those carry reserved keys
//! whether the client wants them or not: every resource CloudFormation provisions carries the
//! three records that service writes itself (`aws:cloudformation:stack-name`,
//! `aws:cloudformation:stack-id`, `aws:cloudformation:logical-id`), so a read-modify-write of
//! such a bucket's tag set necessarily states all three back. Refusing that request would
//! leave every user tag on every stack-managed bucket unwritable — which is why this suite
//! deploys a real stack and edits its buckets over Amazon S3's public wire, rather than
//! seeding the reserved keys into the store (the S3 crate's own suite covers that half).
//! Two crates have to agree for the rule to hold — CloudFormation stamps the three records,
//! Amazon S3 judges the submitted set against the one in force — so the suite lives here
//! rather than in either crate.
//!
//! The rows differ along what the rule generalises over: what the submitted set DOES to the
//! set in force (states it back whole, revalues one user tag, revalues every user tag, adds a
//! tag of the requester's own, drops one of its own, revalues the propagated stack tag,
//! revalues one of CloudFormation's records, names a reserved key the bucket does not carry,
//! names the reserved prefix alone), how many user tags the declaration states (none, one,
//! several), and whether a refused set also carried a change the rule admits — which must not
//! be applied either. The recorded case that filed this (one declared tag revalued while the
//! three records are restated unchanged) is one row among them.
//!
//! Every expected value is computed here from what the row declares plus the stack id
//! `DescribeStacks` reports, never read back out of the answer being checked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::status;

// The ONE statement of the tag set the provenance rule decides for a provisioned resource,
// the request members a stack-level tag list is, and the three reserved keys themselves:
// service-agnostic, and already stated once for every suite that checks that rule.
use super::cloudformation_stamps_s3vectors_stack_provenance::{
    expected_resource_tags, tag_members, LOGICAL_ID_TAG, STACK_ID_TAG, STACK_NAME_TAG,
};
use super::query_wire::{form_encode, opt_element, physical_ids_of, tag_set_of, xml_escape};

/// The Region every request here is signed for, and so the Region the stack's buckets belong
/// to.
const REGION: &str = "us-east-1";

/// How long a case waits for the stack operation to settle before it gives up.
///
/// The CONDITION is what the loop below waits for, never a span: a stack operation's terminal
/// status is owed a moment after the call that started it, and this deadline is deliberately
/// far past any span the emulator owes, so a loaded or slow machine cannot turn a settled
/// stack into a failed assertion.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long the poll pauses between two reads of the status it is waiting on.
const SETTLE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The suffix of every status CloudFormation reports while an operation is still running.
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The XML namespace a client's XML writer puts on an Amazon S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The status a served `PutBucketTagging` answers with: 204 with an empty body, the status
/// S3's API Reference sample response for the operation carries.
const TAGGING_SERVED: u16 = 204;

/// The status, code and fixed sentence S3 refuses a submitted tag set that would ADD or
/// UPDATE a tag in the reserved namespace with, on the BUCKET tagging path.
///
/// Source: `PutBucketTagging`'s own list of special errors ("InvalidTag — the tag provided was
/// not a valid tag", HTTP 400) and the sentence that path states for the reservation, which
/// this emulator's S3 crate carries beside its tag-set rule. The sentence is entirely fixed
/// text: it names neither the bucket, the offending key nor the prefix, so the one sentence is
/// the answer to every such request — the key is named by the error document's `TagKey`
/// member instead.
const TAGGING_REFUSED: u16 = 400;
const INVALID_TAG_CODE: &str = "InvalidTag";
const SYSTEM_TAGS_MESSAGE: &str = "System tags cannot be added/updated by requester";

/// The prefix AWS keeps for the tags it generates itself, which a requester's key may not
/// begin with.
///
/// Source: the published tag restrictions ("the `aws:` prefix is reserved for Amazon Web
/// Services use"), which this emulator's S3 crate carries as
/// `state::RESERVED_TAG_KEY_PREFIX`.
const RESERVED_TAG_KEY_PREFIX: &str = "aws:";

/// The stack-level `Tags` the deployment supplies, propagated to every bucket it provisions:
/// a key OUTSIDE the reserved namespace, so a requester may revalue it like any of its own.
const STACK_TAGS: &[(&str, &str)] = &[("Tier", "prod")];

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let http_status = response.status().as_u16();
    (
        http_status,
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One member of a CloudFormation request.
fn member(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One Amazon S3 request, as a CLIENT makes it: path-style, signed for this suite's Region.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/xml")
        .header("authorization", authorization("s3"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let http_status = response.status().as_u16();
    (
        http_status,
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// `GET /<bucket>?tagging` — `GetBucketTagging`, the read a client holding only a bucket name
/// makes, and the first half of every read-modify-write below.
async fn get_bucket_tagging(router: &MultiServiceRouter, bucket: &str) -> (u16, String) {
    s3(router, "GET", &format!("/{bucket}?tagging"), "").await
}

/// `PUT /<bucket>?tagging` — `PutBucketTagging`, which "will overwrite any current tags the
/// bucket already has", carrying the whole set the client states.
async fn put_bucket_tagging(
    router: &MultiServiceRouter,
    bucket: &str,
    tags: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("<Tagging xmlns=\"{XMLNS}\"><TagSet>");
    for (key, value) in tags {
        body.push_str(&format!(
            "<Tag><Key>{}</Key><Value>{}</Value></Tag>",
            xml_escape(key),
            xml_escape(value)
        ));
    }
    body.push_str("</TagSet></Tagging>");
    s3(router, "PUT", &format!("/{bucket}?tagging"), &body).await
}

/// What one row's submitted set DOES to the set the bucket already carries.
#[derive(Debug, Clone, Copy)]
enum Edit {
    /// State a tag the set carries back with another value.
    Revalue {
        key: &'static str,
        value: &'static str,
    },
    /// State a tag the set does not carry beside the ones it does.
    Add {
        key: &'static str,
        value: &'static str,
    },
    /// Leave a tag the set carries out of the submitted set.
    Drop { key: &'static str },
}

/// One row: the bucket the stack declares for it, the user tags that declaration states, what
/// the client's submitted set does to the set in force, and the key a refusal must name.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    /// The `Tags` the bucket's own declaration asks for.
    declared: &'static [(&'static str, &'static str)],
    /// Applied in order to the set the bucket carries, which is what the client submits.
    edits: &'static [Edit],
    /// The key the refusal's error document must name, or `None` for a set the rule admits.
    offending: Option<&'static str>,
}

/// The user tags most rows' declaration states: two keys of the declaration's own, so a row
/// can revalue one and leave the other, or revalue both.
const TWO_DECLARED_TAGS: &[(&str, &str)] = &[("env", "template"), ("owner", "data")];

const ROWS: &[Row] = &[
    Row {
        case: "a bucket that declares no tag at all: the whole set stated back unchanged",
        logical_id: "Plain",
        declared: &[],
        edits: &[],
        offending: None,
    },
    Row {
        case: "one declared tag given another value, the records restated unchanged",
        logical_id: "Edited",
        declared: TWO_DECLARED_TAGS,
        edits: &[Edit::Revalue {
            key: "env",
            value: "drifted",
        }],
        offending: None,
    },
    Row {
        case: "every declared tag given another value",
        logical_id: "Rewritten",
        declared: TWO_DECLARED_TAGS,
        edits: &[
            Edit::Revalue {
                key: "env",
                value: "drifted",
            },
            Edit::Revalue {
                key: "owner",
                value: "analytics",
            },
        ],
        offending: None,
    },
    Row {
        case: "a tag of the requester's own added beside the restated records",
        logical_id: "Extended",
        declared: &[("env", "template")],
        edits: &[Edit::Add {
            key: "cost-centre",
            value: "7",
        }],
        offending: None,
    },
    Row {
        case: "a declared tag left out of the submitted set",
        logical_id: "Trimmed",
        declared: TWO_DECLARED_TAGS,
        edits: &[Edit::Drop { key: "owner" }],
        offending: None,
    },
    Row {
        case: "the propagated stack tag, which is outside the reserved namespace, revalued",
        logical_id: "Retiered",
        declared: &[("env", "template")],
        edits: &[Edit::Revalue {
            key: "Tier",
            value: "dev",
        }],
        offending: None,
    },
    Row {
        case: "a record CloudFormation writes itself given another value",
        logical_id: "ForgedStackName",
        declared: TWO_DECLARED_TAGS,
        edits: &[Edit::Revalue {
            key: STACK_NAME_TAG,
            value: "another-stack",
        }],
        offending: Some(STACK_NAME_TAG),
    },
    Row {
        case: "a forged logical-id record beside a change the rule would admit",
        logical_id: "ForgedLogicalId",
        declared: TWO_DECLARED_TAGS,
        edits: &[
            Edit::Revalue {
                key: LOGICAL_ID_TAG,
                value: "NotThisOne",
            },
            Edit::Revalue {
                key: "env",
                value: "drifted",
            },
        ],
        offending: Some(LOGICAL_ID_TAG),
    },
    Row {
        case: "a key in the reserved namespace the bucket does not carry",
        logical_id: "AddedReserved",
        declared: TWO_DECLARED_TAGS,
        edits: &[Edit::Add {
            key: "aws:autoscaling:groupName",
            value: "group",
        }],
        offending: Some("aws:autoscaling:groupName"),
    },
    Row {
        case: "the reserved prefix alone",
        logical_id: "AddedPrefix",
        declared: &[("env", "template")],
        edits: &[Edit::Add {
            key: RESERVED_TAG_KEY_PREFIX,
            value: "v",
        }],
        offending: Some(RESERVED_TAG_KEY_PREFIX),
    },
];

/// The bucket name the template gives the row at `index`: one bucket per row, so one row's
/// write cannot decide another's outcome.
fn bucket_name(index: usize) -> String {
    format!("tag-edit-{index}")
}

/// The template the stack deploys: one `AWS::S3::Bucket` per row, each with the name and the
/// `Tags` its row declares.
fn template() -> String {
    let mut resources = Map::new();
    for (index, row) in ROWS.iter().enumerate() {
        let mut properties = Map::new();
        properties.insert("BucketName".to_string(), json!(bucket_name(index)));
        if !row.declared.is_empty() {
            properties.insert(
                "Tags".to_string(),
                Value::Array(
                    row.declared
                        .iter()
                        .map(|(key, value)| json!({ "Key": key, "Value": value }))
                        .collect(),
                ),
            );
        }
        resources.insert(
            row.logical_id.to_string(),
            json!({ "Type": "AWS::S3::Bucket", "Properties": Value::Object(properties) }),
        );
    }
    json!({ "Resources": Value::Object(resources) }).to_string()
}

/// Read the stack until it reports a status that is not `*_IN_PROGRESS`, and answer with that
/// status and the body it was read from.
async fn settled(router: &MultiServiceRouter, stack: &str) -> (String, String) {
    let started = Instant::now();
    loop {
        let (http_status, body) =
            cloudformation(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            http_status, 200,
            "DescribeStacks({stack}) must answer 200, got {http_status} {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with(IN_PROGRESS) {
            return (reported, body);
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "the stack {stack} is still {reported:?} after waiting for it to settle: {body}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// Deploy the stack every row reads a bucket of, and answer with its stack id and the handles
/// it publishes for its resources (for this type the handle IS the bucket name, "Ref returns
/// the bucket name").
async fn deployed(router: &MultiServiceRouter, stack: &str) -> (String, BTreeMap<String, String>) {
    let mut members = vec![
        member("StackName", stack),
        member("TemplateBody", &template()),
    ];
    members.extend(tag_members(STACK_TAGS));
    let (http_status, body) = cloudformation(router, "CreateStack", &members).await;
    assert_eq!(
        http_status, 200,
        "CreateStack must be accepted, got {http_status} {body}"
    );
    let (reported, body) = settled(router, stack).await;
    assert_eq!(
        reported,
        status::CREATE_COMPLETE,
        "expected the create to complete, got {reported:?} {body}"
    );
    let stack_id = opt_element(&body, "StackId")
        .unwrap_or_else(|| panic!("the stack must report a StackId, got {body}"));

    let (http_status, resources) =
        cloudformation(router, "DescribeStackResources", &[member("StackName", stack)]).await;
    assert_eq!(
        http_status, 200,
        "DescribeStackResources({stack}) must answer 200, got {http_status} {resources}"
    );
    (stack_id, physical_ids_of(&resources))
}

/// The set a client submits: the set it read, with this row's edits applied — the
/// read-modify-write a change to one tag of a replaced tag set has to be.
fn submitted(case: &str, held: &BTreeMap<String, String>, edits: &[Edit]) -> Vec<(String, String)> {
    let mut submitted: Vec<(String, String)> = held
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    for edit in edits {
        match edit {
            Edit::Revalue { key, value } => {
                let position = submitted
                    .iter()
                    .position(|(held, _)| held == key)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the bucket must carry {key:?} to revalue it")
                    });
                submitted[position].1 = (*value).to_string();
            }
            Edit::Add { key, value } => {
                assert!(
                    !submitted.iter().any(|(held, _)| held == key),
                    "case {case:?}: the bucket must not already carry {key:?}"
                );
                submitted.push(((*key).to_string(), (*value).to_string()));
            }
            Edit::Drop { key } => {
                let before = submitted.len();
                submitted.retain(|(held, _)| held != key);
                assert_eq!(
                    submitted.len() + 1,
                    before,
                    "case {case:?}: the bucket must carry {key:?} to drop it"
                );
            }
        }
    }
    submitted
}

/// The tag set `GetBucketTagging` answers for `bucket`, as the key-to-value map a client reads
/// it as.
async fn held_tags(
    case: &str,
    router: &MultiServiceRouter,
    bucket: &str,
) -> BTreeMap<String, String> {
    let (http_status, body) = get_bucket_tagging(router, bucket).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: GetBucketTagging({bucket}) must answer 200, got {http_status} with body \
         {body}"
    );
    tag_set_of(&body)
}

/// Every row: the read-modify-write a client has to make to change one tag of a bucket a stack
/// provisioned is served exactly when the submitted set adds and updates nothing in the
/// reserved namespace, and the set it submitted is what reads back — while a set that would
/// add or update a reserved tag is refused 400 `InvalidTag` naming that key, and leaves the
/// bucket's tag set exactly as it was.
#[tokio::test]
async fn a_stack_buckets_user_tags_are_editable_by_restating_the_records_unchanged() {
    let router = build_router();
    let stack = "bucket-tag-read-modify-write";
    let (stack_id, handles) = deployed(&router, stack).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let bucket = handles.get(row.logical_id).cloned().unwrap_or_else(|| {
            panic!(
                "case {case:?}: the stack must publish a physical id for {:?}",
                row.logical_id
            )
        });
        assert_eq!(
            bucket,
            bucket_name(index),
            "case {case:?}: the published handle of {:?} must be the bucket the template named, \
             got {bucket:?}",
            row.logical_id
        );

        // What the client reads first: the whole set the deployment left on the bucket, which
        // carries the three records CloudFormation writes itself however little the
        // declaration states.
        let held = held_tags(case, &router, &bucket).await;
        let provisioned = expected_resource_tags(
            row.declared,
            STACK_TAGS,
            stack,
            &stack_id,
            row.logical_id,
        );
        assert_eq!(
            held, provisioned,
            "case {case:?}: expected the deployment to leave {provisioned:?} on {bucket}, got \
             {held:?}"
        );

        let submitted = submitted(case, &held, row.edits);
        let (http_status, body) = put_bucket_tagging(&router, &bucket, &submitted).await;

        match row.offending {
            None => {
                assert_eq!(
                    http_status, TAGGING_SERVED,
                    "case {case:?}: the submitted set adds and updates nothing in the reserved \
                     namespace, so PutBucketTagging({bucket}) must answer \
                     {TAGGING_SERVED}, got {http_status} with body {body:?}"
                );
                assert!(
                    body.is_empty(),
                    "case {case:?}: a served PutBucketTagging has no body, got {body:?}"
                );
                let expected: BTreeMap<String, String> = submitted.into_iter().collect();
                let read_back = held_tags(case, &router, &bucket).await;
                assert_eq!(
                    read_back, expected,
                    "case {case:?}: expected the submitted set {expected:?} to read back from \
                     {bucket}, got {read_back:?}"
                );
            }
            Some(offending) => {
                assert_eq!(
                    http_status, TAGGING_REFUSED,
                    "case {case:?}: expected PutBucketTagging({bucket}) to answer \
                     {TAGGING_REFUSED}, got {http_status} with body {body:?}"
                );
                assert_eq!(
                    opt_element(&body, "Code").as_deref(),
                    Some(INVALID_TAG_CODE),
                    "case {case:?}: expected the error code {INVALID_TAG_CODE:?}, got {body}"
                );
                assert_eq!(
                    opt_element(&body, "Message").as_deref(),
                    Some(SYSTEM_TAGS_MESSAGE),
                    "case {case:?}: expected the message {SYSTEM_TAGS_MESSAGE:?}, got {body}"
                );
                assert_eq!(
                    opt_element(&body, "TagKey").as_deref(),
                    Some(offending),
                    "case {case:?}: expected the error document to name {offending:?}, got {body}"
                );
                let read_back = held_tags(case, &router, &bucket).await;
                assert_eq!(
                    read_back, held,
                    "case {case:?}: a refused write stores nothing, so {bucket} must still carry \
                     {held:?}, got {read_back:?}"
                );
            }
        }
    }
}

/// An edit a client makes to its own tags leaves the bucket-to-stack REVERSE LOOKUP intact:
/// the three records read back with the values CloudFormation gave them, and the stack id
/// among them still resolves to the stack whose resource that bucket is.
#[tokio::test]
async fn an_edited_tag_set_still_names_the_stack_that_provisioned_the_bucket() {
    let router = build_router();
    let stack = "bucket-tag-edit-reverse-lookup";
    let (stack_id, handles) = deployed(&router, stack).await;
    let case = "a declared tag revalued through a read-modify-write";
    let logical_id = "Edited";
    let bucket = handles
        .get(logical_id)
        .cloned()
        .unwrap_or_else(|| panic!("the stack must publish a physical id for {logical_id:?}"));

    let held = held_tags(case, &router, &bucket).await;
    let edited = submitted(
        case,
        &held,
        &[Edit::Revalue {
            key: "env",
            value: "drifted",
        }],
    );
    let (http_status, body) = put_bucket_tagging(&router, &bucket, &edited).await;
    assert_eq!(
        http_status, TAGGING_SERVED,
        "case {case:?}: expected {TAGGING_SERVED}, got {http_status} with body {body:?}"
    );

    // Everything the client knows from here on is what the tag read answers.
    let read_back = held_tags(case, &router, &bucket).await;
    assert_eq!(
        read_back.get("env").map(String::as_str),
        Some("drifted"),
        "case {case:?}: expected the edited tag to read back, got {read_back:?}"
    );
    assert_eq!(
        (
            read_back.get(STACK_NAME_TAG).map(String::as_str),
            read_back.get(STACK_ID_TAG).map(String::as_str),
            read_back.get(LOGICAL_ID_TAG).map(String::as_str),
        ),
        (Some(stack), Some(stack_id.as_str()), Some(logical_id)),
        "case {case:?}: expected the three records to survive the edit unchanged, got \
         {read_back:?}"
    );

    let stamped_id = read_back.get(STACK_ID_TAG).cloned().unwrap_or_default();
    let (http_status, described) =
        cloudformation(&router, "DescribeStacks", &[member("StackName", &stamped_id)]).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: the stamped stack id {stamped_id:?} must resolve, got {http_status} \
         {described}"
    );
    assert_eq!(
        opt_element(&described, "StackName").as_deref(),
        Some(stack),
        "case {case:?}: expected the stamped id to resolve to {stack:?}, got {described}"
    );
    let (http_status, resources) = cloudformation(
        &router,
        "DescribeStackResources",
        &[member("StackName", &stamped_id)],
    )
    .await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: the stamped stack id must resolve for its resources, got {http_status} \
         {resources}"
    );
    assert_eq!(
        physical_ids_of(&resources).get(logical_id),
        Some(&bucket),
        "case {case:?}: expected the resource at {logical_id:?} to still be {bucket}, got \
         {resources}"
    );
}
