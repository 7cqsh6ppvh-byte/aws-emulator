// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the TABLE's own resource-based policy in the
//! authorization decision.
//!
//! RULE: a call is decided against EVERY resource-based policy attached to the
//! resource it acts on and to the container holding that resource — for a table,
//! the table's own policy (`PutTablePolicy`, "a table policy is a resource-based
//! AWS Identity and Access Management (IAM) policy") together with the policy of
//! the table bucket that holds it (`PutTableBucketPolicy`) — read with the
//! caller's identity-based documents in IAM's order: an explicit `Deny` about the
//! request in any of them refuses it, and within one account a grant from any one
//! of them is enough. A table carrying no policy of its own is decided on its
//! bucket's alone, and a policy attached to one table decides calls on that table
//! and no other.
//!
//! The suite beside this one (`request_authorization.rs`) covers the BUCKET's
//! policy and the surface the decision is taken for; what this one adds is the
//! second document: that a table's own policy is part of the decision, under
//! every form an input addresses a table by, and that the two documents are read
//! together.
//!
//! The principals are made with IAM's and STS's OWN operations over the same
//! engine, through the assembly `table_encryption_authorization.rs` states, so
//! the documents this service reads are the ones those services wrote.

use serde_json::json;

use super::harness::{encode, query_string};
use super::table_encryption_authorization::{
    assumed_role, statement, Emulator, ACCOUNT_KEY,
};

/// The modelled error code of an authorization refusal.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The namespace the fixture tables live in.
const NAMESPACE: &str = "table_policy_authz_ns";

/// The action the calls under test are performed under: the read of a table's
/// maintenance configuration, which names the TABLE as the resource it acts on.
const ACTION: &str = "s3tables:GetTableMaintenanceConfiguration";

/// The sentence IAM refuses a call with, stated here independently of the
/// service under test: who was refused, which action, on which resource and
/// which of IAM's rules withheld the grant.
fn refusal_sentence(principal: &str, action: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {reason}"
    )
}

/// IAM's clause for a request no readable identity-based document allows.
fn no_policy_allows(action: &str) -> String {
    format!("because no identity-based policy allows the {action} action")
}

/// IAM's clause for a request a resource-based document explicitly denies.
const RESOURCE_DENY: &str = "with an explicit deny in a resource-based policy";

/// One resource-based policy document carrying one statement, which — unlike an
/// identity-based one — names the principals it is about.
fn resource_policy(effect: &str, principal: &str, action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": principal,
            "Action": action,
            "Resource": resource,
        }],
    })
    .to_string()
}

/// A table bucket holding one namespace with the tables `tables` names,
/// answering `(bucket ARN, the ARN of each table in order)`.
async fn fixture(aws: &Emulator, bucket: &str, tables: &[&str]) -> (String, Vec<String>) {
    let arn = aws
        .ok("PUT", "/buckets", Some(&json!({ "name": bucket })))
        .await
        .text("arn");
    aws.ok(
        "PUT",
        &format!("/namespaces/{}", encode(&arn)),
        Some(&json!({ "namespace": [NAMESPACE] })),
    )
    .await;
    let mut arns = Vec::new();
    for table in tables {
        let made = aws
            .ok(
                "PUT",
                &format!("/tables/{}/{}", encode(&arn), encode(NAMESPACE)),
                Some(&json!({ "name": table, "format": "ICEBERG" })),
            )
            .await;
        arns.push(made.text("tableARN"));
    }
    (arn, arns)
}

/// The path a table-coordinate operation is addressed at: the bucket's ARN, the
/// namespace and the table's name, then `suffix` when the operation has one.
fn table_path(bucket_arn: &str, table: &str, suffix: &str) -> String {
    format!(
        "/tables/{}/{}/{}{suffix}",
        encode(bucket_arn),
        encode(NAMESPACE),
        encode(table)
    )
}

/// The path a table's own resource-based policy is written and removed at
/// (`PutTablePolicy`/`DeleteTablePolicy`:
/// `/tables/{tableBucketARN}/{namespace}/{name}/policy`).
fn table_policy_path(bucket_arn: &str, table: &str) -> String {
    table_path(bucket_arn, table, "/policy")
}

/// The path a table bucket's resource-based policy is written and removed at.
fn bucket_policy_path(bucket_arn: &str) -> String {
    format!("/buckets/{}/policy", encode(bucket_arn))
}

/// Attach `document` as the resource policy at `path`, or remove whatever is
/// there when there is nothing to attach.
async fn set_policy(aws: &Emulator, path: &str, document: Option<String>) {
    match document {
        Some(document) => {
            aws.ok("PUT", path, Some(&json!({ "resourcePolicy": document })))
                .await;
        }
        None => {
            aws.ok("DELETE", path, None).await;
        }
    }
}

/// One row of the deny table below: a policy attached to ONE table, the call it
/// must refuse, and the identical call on a sibling table of the same bucket that
/// carries no policy of its own and so must stay served.
struct DenyRow {
    /// What this row is about, named in every assertion.
    case: &'static str,
    /// The table the policy is attached to, by name and by the ARN a refusal must
    /// name.
    holder: (&'static str, String),
    /// The action the policy denies, which is the one the call below performs.
    action: &'static str,
    /// The `Resource` the deny scopes itself with.
    denied_resource: String,
    /// The denied call's method, and the path it addresses the holder table at.
    method: &'static str,
    path: String,
    /// The same call addressed at a sibling table of the same bucket.
    sibling_path: String,
}

#[tokio::test]
async fn an_explicit_deny_in_a_tables_own_policy_refuses_a_call_the_identity_policies_allow() {
    let aws = Emulator::new();
    let (bucket, tables) =
        fixture(&aws, "s3t-table-policy-authz", &["subject", "probe", "spare"]).await;
    // The caller's own documents allow everything this service publishes, so a
    // refusal below can only come from the policy attached to the table.
    let principal = assumed_role(
        &aws,
        "s3t-table-policy-authz-allowed",
        &[statement("Allow", "s3tables:*", "*")],
    )
    .await;
    let by_arn = |table: &str| {
        format!(
            "/get-table{}",
            query_string(&[("tableArn", table.to_string())])
        )
    };

    // The rows differ along what the rule generalises over: the form the input
    // addresses the table by (path coordinates, a `tableArn` query member), the
    // spelling the deny scopes itself with (the table's own ARN, the bucket's
    // table wildcard, every resource) and reporting beside mutating.
    let rows: Vec<DenyRow> = vec![
        DenyRow {
            case: "a maintenance read addressed by path coordinates, denied on the table's own ARN",
            holder: ("subject", tables[0].clone()),
            action: ACTION,
            denied_resource: tables[0].clone(),
            method: "GET",
            path: table_path(&bucket, "subject", "/maintenance"),
            sibling_path: table_path(&bucket, "probe", "/maintenance"),
        },
        DenyRow {
            case: "a table read addressed by a tableArn query member, denied on every table of \
                   the bucket",
            holder: ("probe", tables[1].clone()),
            action: "s3tables:GetTable",
            denied_resource: format!("{bucket}/table/*"),
            method: "GET",
            path: by_arn(&tables[1]),
            sibling_path: by_arn(&tables[2]),
        },
        DenyRow {
            case: "a mutating call addressed by path coordinates, denied on every resource",
            holder: ("spare", tables[2].clone()),
            action: "s3tables:DeleteTable",
            denied_resource: "*".to_string(),
            method: "DELETE",
            path: table_path(&bucket, "spare", ""),
            sibling_path: table_path(&bucket, "probe", ""),
        },
    ];

    for row in &rows {
        let DenyRow {
            case,
            holder: (holder_name, holder_arn),
            action,
            denied_resource,
            method,
            path,
            sibling_path,
        } = row;
        set_policy(
            &aws,
            &table_policy_path(&bucket, holder_name),
            Some(resource_policy("Deny", "*", action, denied_resource)),
        )
        .await;

        let refused = aws
            .call_as(&principal.access_key_id, method, path, None)
            .await;
        assert_eq!(
            (refused.status, refused.error_code.as_deref()),
            (403, Some(ACCESS_DENIED)),
            "case {case:?}: expected 403 {ACCESS_DENIED}, got {status} {body}",
            status = refused.status,
            body = refused.body
        );
        assert_eq!(
            refused.message(),
            refusal_sentence(&principal.arn, action, holder_arn, RESOURCE_DENY),
            "case {case:?}: expected IAM's sentence, got {actual:?}",
            actual = refused.message()
        );

        // A policy attached to ONE table decides calls on that table and no
        // other: the identical call on a sibling table of the same bucket, which
        // carries no policy of its own, stays served — even where the deny's own
        // `Resource` names every table of the bucket, or every resource.
        let served = aws
            .call_as(&principal.access_key_id, method, sibling_path, None)
            .await;
        assert!(
            (200..300).contains(&served.status),
            "case {case:?}: a sibling table carrying no policy stays served, got {status} {body}",
            status = served.status,
            body = served.body
        );

        // Deleting the table's policy lifts the denial: the identical call is
        // served again, so the document and not some other state is what refused
        // it.
        set_policy(&aws, &table_policy_path(&bucket, holder_name), None).await;
        let lifted = aws
            .call_as(&principal.access_key_id, method, path, None)
            .await;
        assert!(
            (200..300).contains(&lifted.status),
            "case {case:?}: the call must be served once the policy is gone, got {status} {body}",
            status = lifted.status,
            body = lifted.body
        );
    }
}

/// One row of the table below: which of the two documents in force on a table
/// carries a statement about the read, and what the decision must be.
struct TogetherRow {
    /// What this row is about, named in every assertion.
    case: &'static str,
    /// The document attached to the table itself, and `None` for a table
    /// carrying none.
    on_table: Option<String>,
    /// The document attached to the table bucket holding it, likewise.
    on_bucket: Option<String>,
    /// The reason clause the refusal must carry, and `None` when the read must
    /// be served.
    reason: Option<String>,
}

#[tokio::test]
async fn a_tables_own_policy_and_its_buckets_policy_are_read_together() {
    let aws = Emulator::new();
    let (bucket, tables) = fixture(&aws, "s3t-two-documents-authz", &["subject"]).await;
    let subject = tables[0].clone();
    // A principal carrying NO identity-based document, so every grant below can
    // only come from one of the two resource-based documents.
    let principal = assumed_role(&aws, "s3t-two-documents-authz-role", &[]).await;
    let role_arn = format!(
        "arn:aws:iam::{account}:role/s3t-two-documents-authz-role",
        account = engine::emulator_account_id()
    );
    let grant = |named: &str| resource_policy("Allow", named, ACTION, &subject);
    let deny = |named: &str| resource_policy("Deny", named, ACTION, &subject);

    // The rows span which document carries the statement and what it says: a
    // grant from either side is enough, and an explicit deny from either side
    // wins over a grant from the other.
    let rows: Vec<TogetherRow> = vec![
        TogetherRow {
            case: "neither document states anything",
            on_table: None,
            on_bucket: None,
            reason: Some(no_policy_allows(ACTION)),
        },
        TogetherRow {
            case: "the table's own policy grants the principal",
            on_table: Some(grant(&role_arn)),
            on_bucket: None,
            reason: None,
        },
        TogetherRow {
            case: "the bucket's policy grants the principal",
            on_table: None,
            on_bucket: Some(grant(&role_arn)),
            reason: None,
        },
        TogetherRow {
            case: "the table's own policy grants and the bucket's denies",
            on_table: Some(grant(&role_arn)),
            on_bucket: Some(deny("*")),
            reason: Some(RESOURCE_DENY.to_string()),
        },
        TogetherRow {
            case: "the bucket's policy grants and the table's own denies",
            on_table: Some(deny("*")),
            on_bucket: Some(grant(&role_arn)),
            reason: Some(RESOURCE_DENY.to_string()),
        },
        TogetherRow {
            case: "both documents grant the principal",
            on_table: Some(grant(&role_arn)),
            on_bucket: Some(grant(&role_arn)),
            reason: None,
        },
    ];

    let read_path = table_path(&bucket, "subject", "/maintenance");
    for TogetherRow {
        case,
        on_table,
        on_bucket,
        reason,
    } in &rows
    {
        set_policy(
            &aws,
            &table_policy_path(&bucket, "subject"),
            on_table.clone(),
        )
        .await;
        set_policy(&aws, &bucket_policy_path(&bucket), on_bucket.clone()).await;

        let read = aws
            .call_as(&principal.access_key_id, "GET", &read_path, None)
            .await;
        match reason {
            None => assert_eq!(
                read.status, 200,
                "case {case:?}: a grant from either document serves the read, got {status} {body}",
                status = read.status,
                body = read.body
            ),
            Some(reason) => {
                assert_eq!(
                    (read.status, read.error_code.as_deref()),
                    (403, Some(ACCESS_DENIED)),
                    "case {case:?}: expected 403 {ACCESS_DENIED}, got {status} {body}",
                    status = read.status,
                    body = read.body
                );
                assert_eq!(
                    read.message(),
                    refusal_sentence(&principal.arn, ACTION, &subject, reason),
                    "case {case:?}: expected IAM's sentence, got {actual:?}",
                    actual = read.message()
                );
            }
        }
    }

    // The account's own published credential holds no IAM policies — the position
    // AWS account root credentials are in — so its read keeps being served
    // whatever the two documents grant, which is also what let every row above be
    // set up.
    let served = aws.call_as(ACCOUNT_KEY, "GET", &read_path, None).await;
    assert_eq!(
        served.status, 200,
        "case \"the account's own credential\": the read must be served, got {status} {body}",
        status = served.status,
        body = served.body
    );
}
