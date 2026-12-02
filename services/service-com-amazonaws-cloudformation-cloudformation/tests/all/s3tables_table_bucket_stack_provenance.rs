// SPDX-License-Identifier: CC0-1.0

//! The tags an Amazon S3 Tables TABLE BUCKET a stack provisions carries, read back through
//! that service's own wire by the ARN the bucket is addressed by.
//!
//! RULE under test: **CloudFormation records the three tags that name the stack and the
//! resource's place in it (`aws:cloudformation:stack-name`, `aws:cloudformation:stack-id`,
//! `aws:cloudformation:logical-id`) on every taggable resource it provisions whose owning
//! service takes a tag key in the reserved namespace on the in-process path the provisioning
//! calls it over — Amazon S3 Tables is one of those services — beside the stack-level `Tags`
//! it propagates and the tags the declaration itself asks for.** So `s3tables
//! ListTagsForResource` on the bucket a stack created answers with all three sets.
//!
//! Why it matters: a client that finds a resource from the BUCKET side and asks which stack
//! owns it reads exactly those three keys, and tag-based cost allocation and tag-condition
//! access control key off the same namespace. A resource provisioned without them cannot be
//! traced back to its stack at all.
//!
//! The rows differ along what the rule generalises over: what the declaration and the stack
//! each state about tags — a bucket whose declaration asks for tags of its own beside the
//! stack's, one that declares none, one whose declaration states a key the stack states too
//! (where the declaration is the more specific statement and keeps the value), and a stack
//! stating no tags at all — since the three records travel in every one of them.
//!
//! The three keys and the request members a stack-level tag list is come from
//! [`crate::stack_tag_propagation`], the suite that holds this rule for the owning services
//! whose wires are already in the harness; this suite adds only the Amazon S3 Tables read.

use std::collections::BTreeMap;

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{create_stack, router, xml_text, ACCOUNT_ID, REGION};
use crate::stack_tag_propagation::{tag_members, LOGICAL_ID_TAG, STACK_ID_TAG, STACK_NAME_TAG};

use crate::harness::settled_stack_status;

/// The `StackStatus` a create that provisioned everything settles on.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The logical id every row declares its table bucket under.
const LOGICAL_ID: &str = "TableBucket";

/// The ARN Amazon S3 Tables addresses a table bucket by, which is a total function of the
/// Region and the bucket's name (`CreateTableBucket`'s own `arn` pattern,
/// `…:bucket/[a-z0-9_-]{3,63}`) — so a suite that knows the name the template declared knows
/// the handle to read the tags by.
fn bucket_arn(name: &str) -> String {
    format!("arn:aws:s3tables:{REGION}:{ACCOUNT_ID}:bucket/{name}")
}

/// A value for an httpLabel that carries an ARN: its `:` and `/` travel escaped, or the
/// request addresses another route.
fn encoded(value: &str) -> String {
    value.replace('%', "%25").replace(':', "%3A").replace('/', "%2F")
}

/// `s3tables ListTagsForResource` (`GET /tag/{resourceArn}`) over that service's own wire, as
/// the tag map it answers with.
///
/// Amazon S3 Tables speaks `restJson1`, so this is the one reader here that is not the
/// harness's XML one; it is written out for the reason [`crate::harness::cloudfront`] is —
/// the suite that reads a declared resource back needs that service's own wire.
async fn listed_tags(
    case: &str,
    router: &MultiServiceRouter,
    resource_arn: &str,
) -> BTreeMap<String, String> {
    let host = format!("s3tables.{REGION}.amazonaws.com");
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/s3tables/aws4_request, \
         SignedHeaders=host, Signature=0123456789abcdef"
    );
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}/tag/{}", encoded(resource_arn)))
        .header("host", host.clone())
        .header("authorization", authorization)
        .body(bytes::Bytes::new())
        .expect("a well-formed Amazon S3 Tables request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource({resource_arn}) must answer 200, got {status} \
         {body}"
    );
    let answered: Value = serde_json::from_str(&body)
        .unwrap_or_else(|_| panic!("case {case:?}: expected a JSON body, got {body}"));
    answered["tags"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected a tags map, got {body}"))
        .iter()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
        .collect()
}

/// One row: the stack it deploys, the bucket name it declares, the declaration's own `Tags`
/// property, the stack-level tags the create carries, and the tags the bucket must end up
/// with beside the three records.
struct Row {
    case: &'static str,
    stack: &'static str,
    bucket: &'static str,
    declared: &'static [(&'static str, &'static str)],
    stack_tags: &'static [(&'static str, &'static str)],
    expected: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "a declaration with tags of its own beside the stack's",
        stack: "s3tables-provenance-both",
        bucket: "s3tables-provenance-both",
        declared: &[("layer", "bronze")],
        stack_tags: &[("sim2real", "both")],
        expected: &[("layer", "bronze"), ("sim2real", "both")],
    },
    Row {
        case: "a declaration that states no tags at all",
        stack: "s3tables-provenance-stack-only",
        bucket: "s3tables-provenance-stack-only",
        declared: &[],
        stack_tags: &[("sim2real", "stack-only")],
        expected: &[("sim2real", "stack-only")],
    },
    Row {
        case: "a declaration that states a key the stack states too",
        stack: "s3tables-provenance-override",
        bucket: "s3tables-provenance-override",
        declared: &[("sim2real", "declared")],
        stack_tags: &[("sim2real", "from-the-stack")],
        // The declaration is the more specific statement about this one resource, so its
        // value is the one that reaches the owning service.
        expected: &[("sim2real", "declared")],
    },
    Row {
        case: "a stack that states no tags of its own",
        stack: "s3tables-provenance-no-stack-tags",
        bucket: "s3tables-provenance-no-stack-tags",
        declared: &[("layer", "silver")],
        stack_tags: &[],
        expected: &[("layer", "silver")],
    },
];

/// The template a row deploys: one table bucket, with the row's own `Tags` property where it
/// states one.
fn template(bucket: &str, declared: &[(&str, &str)]) -> String {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "TableBucketName".to_string(),
        Value::String(bucket.to_string()),
    );
    if !declared.is_empty() {
        properties.insert(
            "Tags".to_string(),
            Value::Array(
                declared
                    .iter()
                    .map(|(key, value)| serde_json::json!({ "Key": key, "Value": value }))
                    .collect(),
            ),
        );
    }
    serde_json::json!({
        "Resources": {
            LOGICAL_ID: {
                "Type": "AWS::S3Tables::TableBucket",
                "Properties": Value::Object(properties),
            }
        }
    })
    .to_string()
}

#[tokio::test]
async fn a_provisioned_table_bucket_carries_the_stacks_own_records() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let (status, created) = create_stack(
            &router,
            row.stack,
            &template(row.bucket, row.declared),
            &tag_members(row.stack_tags),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must answer 200, got {status} {created}"
        );
        let stack_id = xml_text(&created, "StackId")
            .unwrap_or_else(|| panic!("case {case:?}: expected a StackId, got {created}"));
        // The create's own span is on the stack's clock, so what this waits for is the
        // CONDITION: the stack reporting a status that is no operation in flight.
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, CREATE_COMPLETE,
            "case {case:?}: expected the create to settle complete, got {settled:?}"
        );

        let arn = bucket_arn(row.bucket);
        let listed = listed_tags(case, &router, &arn).await;

        // The three records CloudFormation keeps about the resource it provisioned, each
        // naming what the stack really is rather than a value read off the template.
        assert_eq!(
            listed.get(STACK_NAME_TAG).map(String::as_str),
            Some(row.stack),
            "case {case:?}: expected {STACK_NAME_TAG} to name the stack, got {listed:?}"
        );
        assert_eq!(
            listed.get(STACK_ID_TAG).map(String::as_str),
            Some(stack_id.as_str()),
            "case {case:?}: expected {STACK_ID_TAG} to name the stack's id, got {listed:?}"
        );
        assert_eq!(
            listed.get(LOGICAL_ID_TAG).map(String::as_str),
            Some(LOGICAL_ID),
            "case {case:?}: expected {LOGICAL_ID_TAG} to name the resource's logical id, got \
             {listed:?}"
        );
        for (key, value) in row.expected {
            assert_eq!(
                listed.get(*key).map(String::as_str),
                Some(*value),
                "case {case:?}: expected {key} to be {value:?}, got {listed:?}"
            );
        }
        assert_eq!(
            listed.len(),
            row.expected.len() + 3,
            "case {case:?}: expected exactly the declared, the propagated and the three \
             recorded tags, got {listed:?}"
        );
    }
}
