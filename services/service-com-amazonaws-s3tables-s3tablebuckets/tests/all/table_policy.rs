// SPDX-License-Identifier: CC0-1.0

//! The TABLE policy sub-resource: put, read, delete, read again — the trio one
//! level below the table bucket's own policy.
//!
//! The rule under test: a resource of this service carries a resource-based policy
//! only once a put attaches one, and that document is the resource's OWN. A read of
//! a table that carries none is refused with the modelled `NotFoundException` (404,
//! `smithy_query(query="operation", operation="GetTablePolicy")`) and the one fixed
//! sentence for that class, which is how a client tells "no policy" from a policy
//! that grants nothing; a read after a put answers the document that was attached,
//! in the one layout the workspace reports an attached policy in
//! (`service_common::iam_policy::canonical_document`), so a document submitted in
//! another layout reads back rendered; the delete is `@idempotent` and names no
//! policy, so it reports success whether or not one was there; a document that is
//! not a resource policy at all is the client request error the model's
//! `BadRequestException` (400) names, leaving the stored policy as it was; and a
//! place that names no table is the modelled 404 for the table itself.
//!
//! The rows span what the rule generalises over: the shape of the document (one
//! statement, several, a `Deny`, a document with an `Id`), the layout it is
//! submitted in, the sub-resource's state (never put, put, replaced, deleted), and
//! WHICH resource the policy is on — a table's policy and the policy of the bucket
//! holding it are two documents, so attaching or removing either leaves the other
//! exactly where it was.

use serde_json::{json, Value};

use crate::harness::{encode, Emulator, Reply};

/// The region every case works in.
const REGION: &str = "us-east-1";

/// The place one table lives: the bucket's name, the namespace and the table's own
/// name, which together are what every policy call on it is addressed by.
const BUCKET: &str = "table-policy-suite";
const NAMESPACE: &str = "analytics";
const TABLE: &str = "orders";

/// The one open table format `CreateTable$format` admits (`OpenTableFormat`).
const TABLE_FORMAT: &str = "ICEBERG";

/// The fixed sentences, spelled out here rather than read from the crate, so this
/// suite pins the wording itself. The malformed-policy sentence carries no closing
/// full stop, as the service states it.
const NO_SUCH_TABLE_POLICY: &str = "The specified table policy does not exist.";
const NO_SUCH_TABLE: &str = "The specified table does not exist.";
const NO_SUCH_BUCKET_POLICY: &str = "The specified bucket policy does not exist.";
const INVALID_POLICY: &str = "The specified policy is malformed";

/// The layout an attached policy document is reported in, read from the shared
/// crate rather than spelled out here, so this suite cannot drift from the
/// rendering every attaching service answers with.
fn reported(policy: &str) -> String {
    ::service_common::iam_policy::canonical_document(policy)
}

/// Documents that ARE resource policies, one per shape of the language this
/// service accepts.
fn policies() -> Vec<(&'static str, String)> {
    vec![
        (
            "one allow statement",
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "AWS": "arn:aws:iam::000000000000:role/analytics" },
                    "Action": "s3tables:GetTable",
                    "Resource": "*",
                }],
            })
            .to_string(),
        ),
        (
            "an allow and a deny, under a document id",
            json!({
                "Version": "2012-10-17",
                "Id": "table-policy",
                "Statement": [
                    {
                        "Effect": "Allow",
                        "Principal": "*",
                        "Action": ["s3tables:GetTable", "s3tables:GetTableData"],
                        "Resource": "*",
                    },
                    {
                        "Effect": "Deny",
                        "Principal": "*",
                        "Action": "s3tables:DeleteTable",
                        "Resource": "*",
                    },
                ],
            })
            .to_string(),
        ),
        (
            "a document submitted already rendered, which reads back the same",
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Deny",
                    "Principal": "*",
                    "Action": "s3tables:PutTableData",
                    "Resource": "*",
                }],
            })
            .to_string(),
        ),
    ]
}

/// Documents that are NOT resource policies, one per clause of the grammar they
/// break.
fn unacceptable_documents() -> Vec<(&'static str, String)> {
    vec![
        ("text that is not JSON", "not a policy at all".to_string()),
        ("JSON that is not an object", json!(["Allow"]).to_string()),
        (
            "a document declaring no statement",
            json!({ "Version": "2012-10-17" }).to_string(),
        ),
        (
            "a statement naming no principal",
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": "s3tables:GetTable",
                    "Resource": "*",
                }],
            })
            .to_string(),
        ),
        (
            "a statement declaring no effect",
            json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Principal": "*",
                    "Action": "s3tables:GetTable",
                    "Resource": "*",
                }],
            })
            .to_string(),
        ),
    ]
}

/// `PutTablePolicy`: the bucket, the namespace and the name are the three path
/// labels, and the document travels as the body's `resourcePolicy`.
async fn put_table_policy(
    emulator: &Emulator,
    bucket_arn: &str,
    namespace: &str,
    name: &str,
    policy: &str,
) -> Reply {
    emulator
        .call(
            "PUT",
            &policy_path(bucket_arn, namespace, name),
            REGION,
            Some(&json!({ "resourcePolicy": policy })),
        )
        .await
}

/// `GetTablePolicy` on that same place.
async fn get_table_policy(
    emulator: &Emulator,
    bucket_arn: &str,
    namespace: &str,
    name: &str,
) -> Reply {
    emulator
        .call("GET", &policy_path(bucket_arn, namespace, name), REGION, None)
        .await
}

/// `DeleteTablePolicy` on that same place.
async fn delete_table_policy(
    emulator: &Emulator,
    bucket_arn: &str,
    namespace: &str,
    name: &str,
) -> Reply {
    emulator
        .call(
            "DELETE",
            &policy_path(bucket_arn, namespace, name),
            REGION,
            None,
        )
        .await
}

/// The URI a table's policy is bound to
/// (`/tables/{tableBucketARN}/{namespace}/{name}/policy`), each label as the one
/// path segment it is.
fn policy_path(bucket_arn: &str, namespace: &str, name: &str) -> String {
    format!(
        "/tables/{}/{}/{}/policy",
        encode(bucket_arn),
        encode(namespace),
        encode(name)
    )
}

/// Assert `reply` is the refusal `(status, code, message)` names.
fn assert_refusal(reply: &Reply, status: u16, code: &str, message: &str, case: &str) {
    assert_eq!(
        reply.status, status,
        "case {case:?}: expected status {status}, got {actual} {body}",
        actual = reply.status,
        body = reply.body
    );
    assert_eq!(
        reply.error_code.as_deref(),
        Some(code),
        "case {case:?}: expected error type {code}, got {actual:?}",
        actual = reply.error_code
    );
    assert_eq!(
        reply.message(),
        message,
        "case {case:?}: expected the fixed sentence, got {actual:?}",
        actual = reply.message()
    );
}

/// One table bucket holding one namespace holding one table, and the bucket's ARN
/// beside the table's own.
async fn estate(emulator: &Emulator, bucket: &str) -> (String, String) {
    let created = emulator
        .create_table_bucket(REGION, &json!({ "name": bucket }))
        .await;
    assert_eq!(
        created.status, 200,
        "creating the bucket {bucket:?} must succeed, got {status} {body}",
        status = created.status,
        body = created.body
    );
    let bucket_arn = created.text("arn");
    let namespace = emulator
        .create_namespace(REGION, &bucket_arn, &json!({ "namespace": [NAMESPACE] }))
        .await;
    assert_eq!(
        namespace.status, 200,
        "creating the namespace must succeed, got {status} {body}",
        status = namespace.status,
        body = namespace.body
    );
    let table = emulator
        .create_table(
            REGION,
            &bucket_arn,
            NAMESPACE,
            &json!({ "name": TABLE, "format": TABLE_FORMAT }),
        )
        .await;
    assert_eq!(
        table.status, 200,
        "creating the table must succeed, got {status} {body}",
        status = table.status,
        body = table.body
    );
    let table_arn = table.text("tableARN");
    (bucket_arn, table_arn)
}

#[tokio::test]
async fn a_table_policy_round_trips_and_is_absent_until_it_is_put() {
    let emulator = Emulator::new();
    let (bucket_arn, _) = estate(&emulator, BUCKET).await;

    // A table that was never given a policy has none to read.
    let missing = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
    assert_refusal(
        &missing,
        404,
        "NotFoundException",
        NO_SUCH_TABLE_POLICY,
        "a policy that was never put",
    );

    // Deleting a policy that is not there is the no-op the operation's
    // `@idempotent` trait describes, and leaves the same 404 behind it.
    let deleted_absent = delete_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
    assert_eq!(
        deleted_absent.status, 204,
        "deleting an absent policy must report success, got {status} {body}",
        status = deleted_absent.status,
        body = deleted_absent.body
    );
    let still_missing = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
    assert_refusal(
        &still_missing,
        404,
        "NotFoundException",
        NO_SUCH_TABLE_POLICY,
        "a policy after a delete that found none",
    );

    for (case, policy) in policies() {
        let put = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &policy).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: the put must succeed, got {status} {body}",
            status = put.status,
            body = put.body
        );

        // The read answers the document that was attached, in the layout an
        // attached policy is reported in — and a second read answers the same,
        // since a read changes nothing.
        let read = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the read must succeed, got {status} {body}",
            status = read.status,
            body = read.body
        );
        assert_eq!(
            read.text("resourcePolicy"),
            reported(&policy),
            "case {case:?}: the read must answer the document the put stored"
        );
        let again = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        assert_eq!(
            again.text("resourcePolicy"),
            reported(&policy),
            "case {case:?}: a second read must answer the same document"
        );

        // The delete removes it, and the read after it is the same 404 as before
        // any policy was ever put.
        let deleted = delete_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: the delete must report success, got {status} {body}",
            status = deleted.status,
            body = deleted.body
        );
        let gone = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        assert_refusal(
            &gone,
            404,
            "NotFoundException",
            NO_SUCH_TABLE_POLICY,
            &format!("{case}, after the delete"),
        );
    }
}

#[tokio::test]
async fn a_put_replaces_the_policy_the_table_already_carries() {
    let emulator = Emulator::new();
    let (bucket_arn, _) = estate(&emulator, "table-policy-replaced").await;

    // Each put leaves exactly ONE policy on the table: the document it carried.
    let mut previous: Option<String> = None;
    for (case, policy) in policies() {
        let put = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &policy).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: the put must succeed, got {status} {body}",
            status = put.status,
            body = put.body
        );
        let read = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        let held = read.text("resourcePolicy");
        assert_eq!(
            held,
            reported(&policy),
            "case {case:?}: the read must answer the document the last put stored"
        );
        if let Some(replaced) = previous.as_deref() {
            assert_ne!(
                held, replaced,
                "case {case:?}: the put must replace the document the table carried"
            );
        }
        previous = Some(held);
    }
}

#[tokio::test]
async fn a_document_that_is_no_resource_policy_is_refused_and_changes_nothing() {
    let emulator = Emulator::new();
    let (bucket_arn, _) = estate(&emulator, "table-policy-refused").await;

    // One acceptable policy is in force, so a refusal has something to leave
    // untouched.
    let (_, standing) = policies().remove(0);
    let put = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &standing).await;
    assert_eq!(
        put.status, 200,
        "the standing policy must be attached, got {status} {body}",
        status = put.status,
        body = put.body
    );

    for (case, document) in unacceptable_documents() {
        let refused = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &document).await;
        assert_refusal(&refused, 400, "BadRequestException", INVALID_POLICY, case);
        let read = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
        assert_eq!(
            read.text("resourcePolicy"),
            reported(&standing),
            "case {case:?}: a refused put must leave the standing policy in force"
        );
    }
}

#[tokio::test]
async fn a_place_that_names_no_table_carries_no_policy_at_all() {
    let emulator = Emulator::new();
    let (bucket_arn, _) = estate(&emulator, "table-policy-absent-table").await;
    let (_, policy) = policies().remove(0);

    // Each part of the address is varied in turn: a namespace the bucket does not
    // hold, and a table name the namespace does not hold. Both name no table, so
    // all three calls answer the modelled not-found for the table itself.
    let rows: Vec<(&str, &str, &str)> = vec![
        ("a namespace the bucket does not hold", "nosuchnamespace", TABLE),
        ("a table the namespace does not hold", NAMESPACE, "nosuchtable"),
    ];
    for (case, namespace, name) in rows {
        let put = put_table_policy(&emulator, &bucket_arn, namespace, name, &policy).await;
        assert_refusal(
            &put,
            404,
            "NotFoundException",
            NO_SUCH_TABLE,
            &format!("{case}: the put"),
        );
        let read = get_table_policy(&emulator, &bucket_arn, namespace, name).await;
        assert_refusal(
            &read,
            404,
            "NotFoundException",
            NO_SUCH_TABLE,
            &format!("{case}: the read"),
        );
        let deleted = delete_table_policy(&emulator, &bucket_arn, namespace, name).await;
        assert_refusal(
            &deleted,
            404,
            "NotFoundException",
            NO_SUCH_TABLE,
            &format!("{case}: the delete"),
        );
    }
}

#[tokio::test]
async fn a_table_policy_and_its_bucket_policy_are_two_documents() {
    let emulator = Emulator::new();
    let (bucket_arn, _) = estate(&emulator, "table-policy-beside-bucket").await;
    let mut documents = policies();
    let (_, on_the_table) = documents.remove(0);
    let (_, on_the_bucket) = documents.remove(0);

    // Attaching one leaves the other absent...
    let put_table = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &on_the_table).await;
    assert_eq!(
        put_table.status, 200,
        "the table's policy must be attached, got {status} {body}",
        status = put_table.status,
        body = put_table.body
    );
    let bucket_has_none = emulator.get_table_bucket_policy(REGION, &bucket_arn).await;
    assert_refusal(
        &bucket_has_none,
        404,
        "NotFoundException",
        NO_SUCH_BUCKET_POLICY,
        "the bucket's policy while only the table carries one",
    );

    // ...and attaching the other leaves each reporting its OWN document.
    let put_bucket = emulator
        .put_table_bucket_policy(REGION, &bucket_arn, &on_the_bucket)
        .await;
    assert_eq!(
        put_bucket.status, 200,
        "the bucket's policy must be attached, got {status} {body}",
        status = put_bucket.status,
        body = put_bucket.body
    );
    let held_by_table = get_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
    assert_eq!(
        held_by_table.text("resourcePolicy"),
        reported(&on_the_table),
        "the table must still report its own document"
    );
    let held_by_bucket = emulator.get_table_bucket_policy(REGION, &bucket_arn).await;
    assert_eq!(
        held_by_bucket.text("resourcePolicy"),
        reported(&on_the_bucket),
        "the bucket must report its own document"
    );

    // Removing the table's leaves the bucket's standing.
    let deleted = delete_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE).await;
    assert_eq!(
        deleted.status, 204,
        "the table's policy must be removable, got {status} {body}",
        status = deleted.status,
        body = deleted.body
    );
    let still_on_the_bucket = emulator.get_table_bucket_policy(REGION, &bucket_arn).await;
    assert_eq!(
        still_on_the_bucket.text("resourcePolicy"),
        reported(&on_the_bucket),
        "the bucket's document must outlive the table's"
    );
}

#[tokio::test]
async fn a_table_read_reports_no_policy_member_of_its_own() {
    // The policy is a SUB-RESOURCE: `GetTable` answers the table's record and
    // carries no policy member at all ("smithy_query(query=\"operation\",
    // operation=\"GetTable\")" declares none), so the policy is reached only
    // through its own read.
    let emulator = Emulator::new();
    let (bucket_arn, table_arn) = estate(&emulator, "table-policy-not-in-the-read").await;
    let (_, policy) = policies().remove(0);
    let put = put_table_policy(&emulator, &bucket_arn, NAMESPACE, TABLE, &policy).await;
    assert_eq!(
        put.status, 200,
        "the policy must be attached, got {status} {body}",
        status = put.status,
        body = put.body
    );

    let read = emulator.get_table_by_arn(REGION, &table_arn).await;
    assert_eq!(
        read.status, 200,
        "the table must be readable by its ARN, got {status} {body}",
        status = read.status,
        body = read.body
    );
    let members = match &read.body {
        Value::Object(members) => members.clone(),
        other => panic!("GetTable must answer an object, got {other}"),
    };
    assert!(
        !members.contains_key("resourcePolicy") && !members.contains_key("policy"),
        "GetTable must report no policy member, got {:?}",
        members.keys().collect::<Vec<_>>()
    );
}
