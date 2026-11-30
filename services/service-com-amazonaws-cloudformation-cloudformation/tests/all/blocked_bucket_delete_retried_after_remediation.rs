// SPDX-License-Identifier: CC0-1.0

//! A stack deletion an owning service REFUSES, and the retry after the condition it refused
//! on is cleared — end to end over the awsQuery wire, with Amazon S3 answering for the
//! bucket.
//!
//! RULE under test: **a `DeleteStack` asks the service that owns each of the stack's
//! resources to delete it, and a resource that service refuses to delete SETTLES the stack in
//! `DELETE_FAILED` — carrying the owning service's own refusal as that resource's
//! `ResourceStatusReason`, the fixed resource-failure summary as the stack's own reason, and
//! the resource still there — so the deletion reaches a terminal verdict rather than staying
//! in flight; once the condition the owning service refused on is CLEARED, the identical
//! `DeleteStack` deletes that resource and the stack settles `DELETE_COMPLETE` with every
//! resource gone.**
//!
//! Sources: "All objects (including all object versions and delete markers) in the bucket
//! must be deleted before the bucket itself can be deleted" (`DeleteBucket`, Amazon S3), and
//! "retaining resources is useful when you can't delete a resource, such as a non-empty S3
//! bucket" (`DeleteStack$RetainResources`) — the documented remediate-and-retry loop the
//! terminal `DELETE_FAILED` is what makes implementable.
//!
//! Why it matters: a teardown pipeline distinguishes "the delete was blocked, clear the
//! blocker and ask again" from "the delete is still running" by the stack reaching a terminal
//! status. A deletion that never settles is read as a hang, and the documented recovery —
//! empty the bucket, delete again — can never be driven.
//!
//! The rows differ along what the rule generalises over: WHAT the bucket still holds when the
//! deletion asks for it (one object at the root, several objects under prefixes, and a
//! versioning-enabled bucket whose CURRENT view is empty because a delete laid a marker over
//! the one object — the bucket is still not empty, since the versions behind the marker are
//! still stored), and what the stack holds BESIDE it: a SIBLING the refused resource has
//! nothing to do with, and a DEPENDENT of the refused bucket (its own bucket policy), both of
//! which the same walk must delete either way. The control row is the same stack over an
//! EMPTY bucket: nothing refuses it, so the first deletion settles `DELETE_COMPLETE`.
//!
//! Nothing here sleeps for a span: a stack's terminal status is due at an INSTANT this
//! service records, so every wait LOOKS AGAIN until the stack reports a status no operation
//! is in flight in (`crate::harness::settled_stack`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, quoted_and_class, router, settled_stack, xml_blocks, xml_text,
    REGION,
};
use crate::stack_resource_provisioning::s3;
use service_com_amazonaws_cloudformation_cloudformation::state::{
    failed_action, resource_failure_summary, resource_status, status,
};

/// The sentence Amazon S3 words for a bucket that still holds anything, which is the text the
/// quoted provider message OPENS with (`BucketNotEmpty`, HTTP 409).
const BUCKET_NOT_EMPTY: &str = "The bucket you tried to delete is not empty";

/// The logical id of the bucket every row declares, of the sibling a row may declare beside
/// it, and of the bucket's own policy — a DEPENDENT of that bucket.
const BUCKET: &str = "Data";
const SIBLING: &str = "Spare";
const POLICY: &str = "DataPolicy";

/// One row: the stack, the bucket it declares and what is written into that bucket before the
/// deletion is asked for.
struct Row {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The stack name, and the bucket names derived from it.
    stack: &'static str,
    /// Whether the declared bucket carries `VersioningConfiguration: Enabled`, which is what
    /// makes a delete of an object lay a MARKER over it instead of taking it away.
    versioned: bool,
    /// The object keys written into the bucket after the create settles.
    writes: &'static [&'static str],
    /// The keys then deleted naming NO version id. On a versioning-enabled bucket that lays a
    /// delete marker and leaves every version behind it stored, so the bucket is still not
    /// empty though its current view is.
    hides: &'static [&'static str],
    /// Whether the stack declares a second, unrelated bucket: a sibling the refused resource
    /// has nothing to do with, which the same walk deletes.
    sibling: bool,
    /// Whether the stack declares the bucket's own `AWS::S3::BucketPolicy`: a resource that
    /// NEEDS the refused bucket, so the reverse-order walk deletes it ahead of the refusal.
    policy: bool,
}

/// Every row's bucket name, derived from the stack so the rows cannot collide.
fn bucket_of(row: &Row) -> String {
    format!("{}-data", row.stack)
}

/// The sibling's bucket name, for the rows that declare one.
fn sibling_of(row: &Row) -> String {
    format!("{}-spare", row.stack)
}

/// A policy document Amazon S3 accepts for a bucket: one statement over the bucket's own
/// objects.
fn policy_document(bucket: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AccountRead",
            "Effect": "Allow",
            "Principal": { "AWS": "arn:aws:iam::000000000000:root" },
            "Action": "s3:GetObject",
            "Resource": format!("arn:aws:s3:::{bucket}/*"),
        }],
    })
}

/// The template a row deploys: the bucket under test, plus whichever of the sibling and the
/// bucket's own policy the row declares.
fn template(row: &Row) -> String {
    let bucket = bucket_of(row);
    let mut declared = json!({ "BucketName": bucket });
    if row.versioned {
        declared
            .as_object_mut()
            .expect("the bucket's properties are an object")
            .insert(
                "VersioningConfiguration".to_string(),
                json!({ "Status": "Enabled" }),
            );
    }
    let mut resources = json!({
        BUCKET: { "Type": "AWS::S3::Bucket", "Properties": declared },
    });
    let members = resources
        .as_object_mut()
        .expect("the resources are an object");
    if row.sibling {
        members.insert(
            SIBLING.to_string(),
            json!({
                "Type": "AWS::S3::Bucket",
                "Properties": { "BucketName": sibling_of(row) },
            }),
        );
    }
    if row.policy {
        members.insert(
            POLICY.to_string(),
            json!({
                "Type": "AWS::S3::BucketPolicy",
                "Properties": {
                    "Bucket": { "Ref": BUCKET },
                    "PolicyDocument": policy_document(&bucket),
                },
            }),
        );
    }
    json!({ "Resources": resources }).to_string()
}

/// Whether Amazon S3 still holds `bucket`, read through that service's own wire.
async fn bucket_exists(router: &MultiServiceRouter, case: &str, bucket: &str) -> bool {
    let head = s3(router, "HEAD", &format!("/{bucket}"), b"").await;
    match head.status {
        200 => true,
        404 => false,
        other => panic!(
            "case {case:?}: a HEAD of {bucket} must answer 200 or 404, got {other} {}",
            head.body
        ),
    }
}

/// Every `(key, version id)` Amazon S3 still holds in `bucket` — its versions AND its delete
/// markers, which `DeleteBucket` counts alike.
async fn held_versions(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
) -> Vec<(String, String)> {
    let listed = s3(router, "GET", &format!("/{bucket}?versions"), b"").await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: a version listing of {bucket} must answer 200, got {} {}",
        listed.status, listed.body
    );
    let mut held = Vec::new();
    for entry in ["Version", "DeleteMarker"] {
        for block in xml_blocks(&listed.body, entry) {
            let Some(key) = xml_text(&block, "Key") else {
                continue;
            };
            let version = xml_text(&block, "VersionId").unwrap_or_default();
            held.push((key, version));
        }
    }
    held
}

/// Clear what the owning service refused on: delete every version and every delete marker the
/// bucket still holds, as the documented remediation does.
async fn empty_the_bucket(router: &MultiServiceRouter, case: &str, bucket: &str) {
    for (key, version) in held_versions(router, case, bucket).await {
        let deleted = s3(
            router,
            "DELETE",
            &format!("/{bucket}/{key}?versionId={version}"),
            b"",
        )
        .await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: the purge of {key:?} ({version:?}) must be accepted, got {} {}",
            deleted.status, deleted.body
        );
    }
    let left = held_versions(router, case, bucket).await;
    assert!(
        left.is_empty(),
        "case {case:?}: the bucket must be empty before the retry, got {left:?}"
    );
}

/// The whole `DescribeStackEvents` entry for `logical_id` at `resource_status`, newest first —
/// `None` where the stack's event stream carries none.
async fn resource_event(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
    resource_status: &str,
) -> Option<String> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .into_iter()
        .find(|entry| {
            xml_text(entry, "LogicalResourceId").as_deref() == Some(logical_id)
                && xml_text(entry, "ResourceStatus").as_deref() == Some(resource_status)
        })
}

/// `DeleteStack` for one stack, asserted accepted: the stack reports the outcome, so the call
/// itself answers 200 whether the deletion goes through or fails.
async fn delete_stack(router: &MultiServiceRouter, case: &str, stack: &str) {
    let (code, body) = call(router, "DeleteStack", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DeleteStack must be accepted, got {code} {body}"
    );
}

/// Deploy one row's stack, write what the row says into its bucket, and answer the stack id
/// (a completed deletion leaves the live set, so the reads after it are by id).
async fn deployed(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let (code, body) = create_stack(router, row.stack, &template(row), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {body}"
    );
    let settled = settled_stack(case, router, REGION, row.stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the create must complete, got {settled}"
    );
    let stack_id = xml_text(&settled, "StackId").unwrap_or_default();
    assert!(
        !stack_id.is_empty(),
        "case {case:?}: the stack must report its id, got {settled}"
    );

    let bucket = bucket_of(row);
    assert!(
        bucket_exists(router, case, &bucket).await,
        "case {case:?}: the stack's bucket must exist before the delete"
    );
    for key in row.writes {
        let written = s3(
            router,
            "PUT",
            &format!("/{bucket}/{key}"),
            format!("the object at {key}").as_bytes(),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the write of {key:?} must be accepted, got {} {}",
            written.status, written.body
        );
    }
    for key in row.hides {
        let hidden = s3(router, "DELETE", &format!("/{bucket}/{key}"), b"").await;
        assert_eq!(
            hidden.status, 204,
            "case {case:?}: the delete of {key:?} must be accepted, got {} {}",
            hidden.status, hidden.body
        );
    }
    stack_id
}

/// Every row whose bucket still holds something: the deletion settles `DELETE_FAILED` with
/// Amazon S3's own refusal on the bucket, and the retry after the bucket is emptied settles
/// `DELETE_COMPLETE` with every resource gone.
const BLOCKED: &[Row] = &[
    Row {
        case: "one object at the bucket root",
        stack: "blocked-one-object",
        versioned: false,
        writes: &["report.csv"],
        hides: &[],
        sibling: false,
        policy: false,
    },
    Row {
        case: "several objects under prefixes, beside a sibling bucket",
        stack: "blocked-many-objects",
        versioned: false,
        writes: &["a/one.txt", "a/b/two.txt", "three.txt"],
        hides: &[],
        sibling: true,
        policy: false,
    },
    Row {
        case: "a versioned bucket whose current view is empty behind a delete marker",
        stack: "blocked-versions-only",
        versioned: true,
        writes: &["held.txt"],
        hides: &["held.txt"],
        sibling: false,
        policy: false,
    },
    Row {
        case: "an object in a bucket a declared bucket policy of its own depends on",
        stack: "blocked-with-a-policy",
        versioned: false,
        writes: &["kept/data.json"],
        hides: &[],
        sibling: true,
        policy: true,
    },
];

#[tokio::test]
async fn a_refused_bucket_delete_settles_the_stack_and_the_remediated_retry_completes_it() {
    let router = router();
    for row in BLOCKED {
        let case = row.case;
        let stack_id = deployed(&router, row).await;
        let bucket = bucket_of(row);

        // The deletion REACHES A VERDICT: a terminal status, so a client polling it can tell a
        // blocked delete from one still running.
        delete_stack(&router, case, row.stack).await;
        let settled = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::DELETE_FAILED),
            "case {case:?}: a bucket the owning service would not delete must settle the stack \
             in {}, got {settled}",
            status::DELETE_FAILED
        );
        assert_eq!(
            xml_text(&settled, "StackStatusReason").unwrap_or_default(),
            resource_failure_summary(failed_action::DELETE, [BUCKET]),
            "case {case:?}: expected the fixed resource-failure summary naming the bucket, got \
             {settled}"
        );

        // The BUCKET's own row carries the owning service's refusal, and names the bucket the
        // stack created.
        let event = resource_event(
            &router,
            case,
            row.stack,
            BUCKET,
            resource_status::DELETE_FAILED,
        )
        .await
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a {} event for {BUCKET}", resource_status::DELETE_FAILED)
        });
        assert_eq!(
            xml_text(&event, "PhysicalResourceId").as_deref(),
            Some(bucket.as_str()),
            "case {case:?}: expected the refused row to name the bucket, got {event}"
        );
        let reason = xml_text(&event, "ResourceStatusReason").unwrap_or_default();
        let (quoted, _) = quoted_and_class(case, &reason);
        assert!(
            quoted.starts_with(BUCKET_NOT_EMPTY),
            "case {case:?}: expected the refusal Amazon S3 words for a bucket that is not \
             empty, got {quoted:?}"
        );

        // The refusal was REAL: the bucket and what it holds are untouched.
        assert!(
            bucket_exists(&router, case, &bucket).await,
            "case {case:?}: the bucket the delete could not remove must still be there"
        );
        let held = held_versions(&router, case, &bucket).await;
        assert!(
            !held.is_empty(),
            "case {case:?}: the bucket must still hold what blocked the delete"
        );
        // A sibling the refused bucket has nothing to do with is deleted by the same walk, and
        // so is a DEPENDENT of the refused bucket — the reverse-order walk reaches it before
        // the refusal.
        if row.sibling {
            assert!(
                !bucket_exists(&router, case, &sibling_of(row)).await,
                "case {case:?}: the unrelated sibling must be deleted by the same walk"
            );
        }
        if row.policy {
            assert!(
                resource_event(
                    &router,
                    case,
                    row.stack,
                    POLICY,
                    resource_status::DELETE_COMPLETE
                )
                .await
                .is_some(),
                "case {case:?}: the refused bucket's own policy must be deleted ahead of it"
            );
        }

        // REMEDIATE and ask again: the identical call now deletes the bucket, and the stack
        // settles on its terminal success.
        empty_the_bucket(&router, case, &bucket).await;
        delete_stack(&router, case, row.stack).await;
        let settled = settled_stack(case, &router, REGION, &stack_id).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::DELETE_COMPLETE),
            "case {case:?}: the retried delete must reach {}, got {settled}",
            status::DELETE_COMPLETE
        );
        assert!(
            !bucket_exists(&router, case, &bucket).await,
            "case {case:?}: the retried delete must take the bucket away"
        );
        if row.sibling {
            assert!(
                !bucket_exists(&router, case, &sibling_of(row)).await,
                "case {case:?}: the sibling must still be gone"
            );
        }
    }
}

/// The control row: the same stack over an EMPTY bucket. Nothing refuses the deletion, so the
/// FIRST call settles `DELETE_COMPLETE` and no resource reports a refusal at all.
#[tokio::test]
async fn an_unblocked_bucket_delete_settles_the_stack_on_the_first_call() {
    let row = Row {
        case: "an empty bucket, beside a sibling bucket and the bucket's own policy",
        stack: "unblocked-empty-bucket",
        versioned: false,
        writes: &[],
        hides: &[],
        sibling: true,
        policy: true,
    };
    let case = row.case;
    let router = router();
    let stack_id = deployed(&router, &row).await;

    delete_stack(&router, case, row.stack).await;
    let settled = settled_stack(case, &router, REGION, &stack_id).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::DELETE_COMPLETE),
        "case {case:?}: an empty bucket must not block the deletion, got {settled}"
    );
    assert!(
        resource_event(
            &router,
            case,
            &stack_id,
            BUCKET,
            resource_status::DELETE_FAILED
        )
        .await
        .is_none(),
        "case {case:?}: nothing refused the deletion, so no resource may report one"
    );
    for bucket in [bucket_of(&row), sibling_of(&row)] {
        assert!(
            !bucket_exists(&router, case, &bucket).await,
            "case {case:?}: the deletion must take {bucket} away"
        );
    }
}
