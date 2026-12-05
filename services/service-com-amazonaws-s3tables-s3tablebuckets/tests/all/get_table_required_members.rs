// SPDX-License-Identifier: CC0-1.0

//! What a `GetTable` 200 must carry, and what the table's own policy does to the
//! read.
//!
//! Two rules, both about the same read:
//!
//! 1. every member `GetTableResponse` marks `@required` is on EVERY success, and
//!    `modifiedBy` — "the ID of the account that last modified the table" — is
//!    the account that created the table until a change to it records another,
//!    the same way `modifiedAt` stands at the create's instant until one does. A
//!    strongly typed client reads a required member unconditionally, so a
//!    response that leaves one off is a missing-field failure against the
//!    emulator where AWS always answers.
//! 2. the read is decided against the resource-based policy attached to the
//!    table: an explicit `Deny` matching the action and the table refuses it
//!    with 403 `AccessDeniedException` and IAM's explicit-deny sentence, and the
//!    refusal is scoped to the action — the table itself is untouched, so a
//!    listing of the namespace still lists it and a grant put back in its place
//!    makes the identical read succeed again.
//!
//! The rows span what the rules generalise over: how the table was created (a
//! caller's create, a create describing the table's metadata, the in-process
//! create another emulated service reaches), whether anything has modified it,
//! both forms the read addresses a table by (the bucket/namespace/name triple
//! and the table's own ARN), and — for the deny — the spelling its `Resource`
//! scopes it with.

use serde_json::{json, Value};

use crate::harness::{encode, timestamp_seconds, Emulator, Reply, ACCOUNT};

/// The region every case works in.
const REGION: &str = "us-east-1";

/// The namespace every case's table lives in.
const NAMESPACE: &str = "analytics";

/// The one open table format `CreateTable$format` admits (`OpenTableFormat`).
const TABLE_FORMAT: &str = "ICEBERG";

/// The modelled error code of an authorization refusal
/// (`smithy_query(query="operation", operation="GetTable")`: `AccessDeniedException`,
/// HTTP 403).
const ACCESS_DENIED: &str = "AccessDeniedException";

/// Every member `GetTableResponse` marks `@required`, read off the model
/// (`smithy_query(query="operation", operation="GetTable")` — the `output`
/// members carrying `"required": true`). The optional members
/// (`namespaceId`, `metadataLocation`, `managedByService`, `tableBucketId`,
/// `managedTableInformation`) are deliberately NOT here: a read answers those
/// only where the record carries them.
const REQUIRED_MEMBERS: &[&str] = &[
    "name",
    "type",
    "tableARN",
    "namespace",
    "versionToken",
    "warehouseLocation",
    "createdAt",
    "createdBy",
    "modifiedAt",
    "modifiedBy",
    "ownerAccountId",
    "format",
];

/// The members of `GetTableResponse` whose target is `AccountId`, which the
/// model constrains to `@length(12, 12)` and `@pattern("^[0-9].*$")`.
const ACCOUNT_MEMBERS: &[&str] = &["createdBy", "modifiedBy", "ownerAccountId"];

/// The metadata a create carries when the case describes the table's metadata.
fn iceberg_metadata() -> Value {
    json!({ "iceberg": { "schema": { "fields": [
        { "name": "id", "type": "long", "required": true },
    ]}}})
}

/// One table created for a case, by the two things a read addresses it with.
struct Created {
    bucket_arn: String,
    table_arn: String,
    name: String,
    version_token: String,
}

/// Create a bucket, a namespace and one table in it.
async fn created(
    emulator: &Emulator,
    bucket: &str,
    table: &str,
    metadata: bool,
    in_process: bool,
) -> Created {
    let made = emulator
        .create_table_bucket(REGION, &json!({ "name": bucket }))
        .await;
    assert_eq!(
        made.status, 200,
        "creating the bucket {bucket:?} must succeed, got {status} {body}",
        status = made.status,
        body = made.body
    );
    let bucket_arn = made.text("arn");
    let namespace = emulator
        .create_namespace(REGION, &bucket_arn, &json!({ "namespace": [NAMESPACE] }))
        .await;
    assert_eq!(
        namespace.status, 200,
        "creating the namespace must succeed, got {status} {body}",
        status = namespace.status,
        body = namespace.body
    );
    let mut request = json!({ "name": table, "format": TABLE_FORMAT });
    if metadata {
        request
            .as_object_mut()
            .expect("the create request is an object")
            .insert("metadata".to_string(), iceberg_metadata());
    }
    let table_created = if in_process {
        emulator
            .create_table_in_process(REGION, &bucket_arn, NAMESPACE, &request)
            .await
    } else {
        emulator
            .create_table(REGION, &bucket_arn, NAMESPACE, &request)
            .await
    };
    assert_eq!(
        table_created.status, 200,
        "creating the table {table:?} must succeed, got {status} {body}",
        status = table_created.status,
        body = table_created.body
    );
    Created {
        bucket_arn,
        table_arn: table_created.text("tableARN"),
        name: table.to_string(),
        version_token: table_created.text("versionToken"),
    }
}

/// Assert `read` is a 200 carrying every required member, and that each
/// `AccountId` member satisfies the constraints the model puts on that shape.
fn assert_whole_record(read: &Reply, case: &str) {
    assert_eq!(
        read.status, 200,
        "case {case:?}: the read must succeed, got {status} {body}",
        status = read.status,
        body = read.body
    );
    for member in REQUIRED_MEMBERS {
        let present = read.body.get(member).is_some_and(|value| !value.is_null());
        assert!(
            present,
            "case {case:?}: the required member {member:?} must be answered, got {body}",
            body = read.body
        );
    }
    for member in ACCOUNT_MEMBERS {
        let value = read
            .optional_text(member)
            .unwrap_or_else(|| panic!("case {case:?}: {member} must be a string: {}", read.body));
        assert!(
            value.chars().count() == 12
                && value.starts_with(|first: char| first.is_ascii_digit()),
            "case {case:?}: {member} must be an account id, got {value:?}"
        );
    }
}

#[tokio::test]
async fn every_required_member_of_a_table_read_is_answered_under_both_addressing_modes() {
    let emulator = Emulator::new();

    // (case, whether the create describes the table's metadata, whether the
    // create arrives over the in-process path another emulated service uses)
    let rows = [
        ("a create with no metadata", false, false),
        ("a create describing the table's metadata", true, false),
        ("an in-process create", false, true),
    ];

    for (index, (case, metadata, in_process)) in rows.into_iter().enumerate() {
        let table = created(
            &emulator,
            &format!("required-members-{index}"),
            "user_events",
            metadata,
            in_process,
        )
        .await;

        for (mode, read) in [
            (
                "the triple",
                emulator
                    .get_table(REGION, &table.bucket_arn, NAMESPACE, &table.name)
                    .await,
            ),
            (
                "the table ARN",
                emulator.get_table_by_arn(REGION, &table.table_arn).await,
            ),
        ] {
            let case = format!("{case}, addressed by {mode}");
            assert_whole_record(&read, &case);
            // A table nothing has changed since its create was last modified BY
            // that create: the creating account, at the creating instant.
            assert_eq!(
                read.optional_text("modifiedBy"),
                read.optional_text("createdBy"),
                "case {case:?}: an unchanged table reports the account that created it as the \
                 one that last modified it, got {actual:?}",
                actual = read.optional_text("modifiedBy")
            );
            assert_eq!(
                read.optional_text("modifiedBy").as_deref(),
                Some(ACCOUNT),
                "case {case:?}: the account that created the table is this account, got \
                 {actual:?}",
                actual = read.optional_text("modifiedBy")
            );
            assert_eq!(
                timestamp_seconds(&read.body, "modifiedAt", &case),
                timestamp_seconds(&read.body, "createdAt", &case),
                "case {case:?}: an unchanged table was last modified when it was created"
            );
        }
    }
}

#[tokio::test]
async fn a_changed_table_still_answers_every_required_member() {
    let emulator = Emulator::new();
    let table = created(&emulator, "required-members-changed", "user_events", false, false).await;

    // A metadata-location update changes the table, so the modification
    // bookkeeping is rewritten — and the record is still whole.
    let read = emulator.get_table_by_arn(REGION, &table.table_arn).await;
    let location = format!(
        "{warehouse}/metadata/00001-a4b0c1d2e3f40516273849506172838a.metadata.json",
        warehouse = read.text("warehouseLocation")
    );
    let pointed = emulator
        .update_table_metadata_location(
            REGION,
            &table.bucket_arn,
            NAMESPACE,
            &table.name,
            &json!({
                "metadataLocation": location,
                "versionToken": table.version_token,
            }),
        )
        .await;
    assert_eq!(
        pointed.status, 200,
        "the metadata-location update must succeed, got {status} {body}",
        status = pointed.status,
        body = pointed.body
    );

    let changed = emulator.get_table_by_arn(REGION, &table.table_arn).await;
    assert_whole_record(&changed, "after a metadata-location update");
    assert_eq!(
        changed.optional_text("modifiedBy").as_deref(),
        Some(ACCOUNT),
        "case \"after a metadata-location update\": the modifying account is answered, got \
         {actual:?}",
        actual = changed.optional_text("modifiedBy")
    );
    assert!(
        timestamp_seconds(&changed.body, "modifiedAt", "after a metadata-location update")
            >= timestamp_seconds(&changed.body, "createdAt", "after a metadata-location update"),
        "case \"after a metadata-location update\": the table was last modified at or after it \
         was created"
    );
}

/// The URI a table's own policy is bound to
/// (`/tables/{tableBucketARN}/{namespace}/{name}/policy`).
fn policy_path(bucket_arn: &str, name: &str) -> String {
    format!(
        "/tables/{}/{}/{}/policy",
        encode(bucket_arn),
        encode(NAMESPACE),
        encode(name)
    )
}

/// One resource-based policy document carrying a single statement about the read
/// under test.
fn resource_policy(effect: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "GetTableStatement",
            "Effect": effect,
            "Principal": "*",
            "Action": "s3tables:GetTable",
            "Resource": resource,
        }],
    })
    .to_string()
}

/// Attach `document` to the table's own policy, which must be accepted.
async fn put_policy(emulator: &Emulator, bucket_arn: &str, name: &str, document: &str) {
    let put = emulator
        .call(
            "PUT",
            &policy_path(bucket_arn, name),
            REGION,
            Some(&json!({ "resourcePolicy": document })),
        )
        .await;
    assert_eq!(
        put.status, 200,
        "attaching the table policy must succeed, got {status} {body}",
        status = put.status,
        body = put.body
    );
}

/// IAM's sentence for a request an explicit `Deny` in a resource-based document
/// refuses, spelled here rather than read from the crate so this suite pins the
/// wording itself.
fn explicit_deny_sentence(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         with an explicit deny in a resource-based policy"
    )
}

#[tokio::test]
async fn an_explicit_deny_in_a_tables_own_policy_refuses_the_table_read() {
    let emulator = Emulator::new();
    let caller = emulator.caller_identity_arn(REGION).await;
    let table = created(&emulator, "get-table-deny", "user_events", false, false).await;
    let expected = explicit_deny_sentence(&caller, "s3tables:GetTable", &table.table_arn);

    // The rows differ along the spelling the deny's `Resource` scopes it with:
    // the table's own ARN, every table of the bucket, every resource.
    let rows = [
        ("the table's own ARN", table.table_arn.clone()),
        (
            "every table of the bucket",
            format!("{bucket}/table/*", bucket = table.bucket_arn),
        ),
        ("every resource", "*".to_string()),
    ];

    for (case, resource) in rows {
        put_policy(
            &emulator,
            &table.bucket_arn,
            &table.name,
            &resource_policy("Deny", &resource),
        )
        .await;

        for (mode, refused) in [
            (
                "the triple",
                emulator
                    .get_table(REGION, &table.bucket_arn, NAMESPACE, &table.name)
                    .await,
            ),
            (
                "the table ARN",
                emulator.get_table_by_arn(REGION, &table.table_arn).await,
            ),
        ] {
            let case = format!("{case}, addressed by {mode}");
            assert_eq!(
                (refused.status, refused.error_code.as_deref()),
                (403, Some(ACCESS_DENIED)),
                "case {case:?}: expected 403 {ACCESS_DENIED}, got {status} {body}",
                status = refused.status,
                body = refused.body
            );
            assert_eq!(
                refused.message(),
                expected,
                "case {case:?}: expected IAM's explicit-deny sentence, got {actual:?}",
                actual = refused.message()
            );
        }

        // The deny is scoped to the action it names: the table is untouched, so
        // a listing of its namespace still lists it.
        let listed = emulator
            .list_tables(
                REGION,
                &table.bucket_arn,
                &[("namespace", NAMESPACE.to_string())],
            )
            .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: listing the namespace must succeed, got {status} {body}",
            status = listed.status,
            body = listed.body
        );
        let names: Vec<String> = listed
            .list("tables")
            .into_iter()
            .filter_map(|row| row.get("name").and_then(Value::as_str).map(str::to_string))
            .collect();
        assert!(
            names.contains(&table.name),
            "case {case:?}: the denied table is still listed, got {names:?}"
        );

        // And putting a grant back in its place makes the identical read succeed
        // again, so the document and nothing else is what refused it.
        put_policy(
            &emulator,
            &table.bucket_arn,
            &table.name,
            &resource_policy("Allow", &table.table_arn),
        )
        .await;
        let served = emulator
            .get_table(REGION, &table.bucket_arn, NAMESPACE, &table.name)
            .await;
        assert_whole_record(&served, &format!("{case}, after the grant is restored"));
    }
}
