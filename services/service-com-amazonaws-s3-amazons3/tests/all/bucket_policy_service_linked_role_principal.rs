// SPDX-License-Identifier: CC0-1.0

//! Which IAM ROLES a bucket policy may grant to: the roles the account's IAM REPORTS, which
//! includes the service-linked role an AWS service keeps provisioned.
//!
//! The rule under test: `PutBucketPolicy` resolves a `Principal` that names an IAM role of
//! this account against the role IAM reports under that ARN — the record the account created
//! AND the record the owning service keeps provisioned under a published service-linked role
//! name, which is the same record `iam:GetRole` answers. A document naming such a role names
//! an identity that EXISTS, so it is stored and answered `204 No Content` with an empty body;
//! only an ARN IAM reports no role for is refused 400 `MalformedPolicy` / `Invalid principal
//! in policy`, leaving the policy the bucket already carried as it was.
//!
//! That is what a resource policy written for AWS's own delivery paths depends on: the bucket
//! policy a report- or log-delivery setup writes grants to a role the service provisioned on
//! the account's behalf, which no caller ever created, so resolving a principal against the
//! account's own role records alone refuses a document AWS stores.
//!
//! The rows below span what the rule generalises over rather than one recorded document:
//!
//! * WHICH role the document names — three different published service-linked roles, and a
//!   service-linked role the account asked for itself with `iam:CreateServiceLinkedRole` (the
//!   roles the account creates under its OWN names are the neighbouring suite's table,
//!   [`super::bucket_policy_principal_lifecycle`]);
//! * the FORM the `Principal` element names it in — one string, one entry of a typed list
//!   beside the account's own root, and which statement of a two-statement document carries
//!   it;
//! * and, on the refusal side, which way an ARN fails to name a role IAM reports: a name
//!   nothing is held under, the published service-linked role name at the account root
//!   instead of under its service's path, that name under ANOTHER service's path, and the same
//!   service-linked role in another ACCOUNT (which this emulator's IAM is not the one to
//!   answer for, so it resolves).
//!
//! Every row reads the ARN it names out of `iam:GetRole`'s own answer rather than spelling
//! one here, and asserts the two readings agree: a role the report resolves is a role the
//! policy may grant to, and a role it stops reporting — the account deletes the service-linked
//! role with `iam:DeleteServiceLinkedRole` — is one the policy may not.
//!
//! Every assertion drives real HTTP requests through a router holding S3 beside IAM and STS
//! over ONE shared engine ([`super::credential_scoped_authorization::Emulator`]): nothing
//! reaches into a store to plant a role or a policy.

use serde_json::json;

use super::bucket_policy_principal_lifecycle::{
    account_root, create_bucket, get_bucket_policy, put_bucket_policy, Form, INVALID_PRINCIPAL,
    MALFORMED_POLICY,
};
use super::credential_scoped_authorization::{element, Emulator, ACCOUNT_KEY};

/// The awsQuery API version IAM's own endpoint is addressed at.
const IAM_VERSION: &str = "2010-05-08";

/// The service principals whose service-linked roles the accepted table names, each with the
/// role name AWS publishes for it.
///
/// SOURCE: the role name each of these services publishes for its service-linked role, which
/// this emulator's IAM resolves through its own published catalog
/// (`service_com_amazonaws_iam_awsidentitymanagementv20100508::state::published_service_linked_role_name`,
/// asserted below to answer exactly these names). The first row is the one AWS Backup's
/// report delivery names; the other two are services the recorded case never mentioned.
const PUBLISHED_SERVICE_LINKED_ROLES: [(&str, &str); 3] = [
    (
        "reports.backup.amazonaws.com",
        "AWSServiceRoleForBackupReports",
    ),
    ("ecs.amazonaws.com", "AWSServiceRoleForECS"),
    ("support.amazonaws.com", "AWSServiceRoleForSupport"),
];

/// The ARN of a role this account holds at `path` (`/` for IAM's default path) under
/// `role_name` — what a refused row names when IAM holds no role there.
fn role_arn(path: &str, role_name: &str) -> String {
    format!(
        "arn:aws:iam::{}:role{path}{role_name}",
        engine::emulator_account_id()
    )
}

/// The document a delivery setup writes for a bucket it has another identity write into: the
/// object write scoped to the bucket's OBJECTS, and the bucket-level reads scoped to the
/// bucket itself, both granted to `principal`.
///
/// Two statements, an action element in each of the two forms the policy language writes one
/// in (a string and a list), and each action beside a resource of the type it is performed on.
fn delivery_document(principal: &serde_json::Value, bucket: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "WriteTheReports",
                "Effect": "Allow",
                "Principal": principal,
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{bucket}/*"),
                "Condition": {
                    "StringEquals": {"s3:x-amz-acl": "bucket-owner-full-control"},
                },
            },
            {
                "Sid": "ReadTheBucket",
                "Effect": "Allow",
                "Principal": principal,
                "Action": ["s3:GetBucketAcl", "s3:GetBucketLocation", "s3:ListBucket"],
                "Resource": format!("arn:aws:s3:::{bucket}"),
            },
        ],
    })
    .to_string()
}

/// The document whose SECOND statement is the only one naming the row's role, so the rule is
/// asserted for a principal a reader of the document reaches last as well as first.
fn trailing_grant_document(principal: &serde_json::Value, bucket: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "TheAccountReads",
                "Effect": "Allow",
                "Principal": {"AWS": account_root()},
                "Action": "s3:GetObject",
                "Resource": format!("arn:aws:s3:::{bucket}/*"),
            },
            {
                "Sid": "TheRoleWrites",
                "Effect": "Allow",
                "Principal": principal,
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{bucket}/*"),
            },
        ],
    })
    .to_string()
}

/// The baseline document a bucket carries before a refused write: a grant to the account's own
/// root, which always resolves, so what a refusal leaves behind is a document of its own.
fn baseline_document(bucket: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "Baseline",
            "Effect": "Allow",
            "Principal": {"AWS": account_root()},
            "Action": "s3:GetObject",
            "Resource": format!("arn:aws:s3:::{bucket}/*"),
        }],
    })
    .to_string()
}

/// `iam:GetRole` on `role_name`: the status it answered and the `Arn` it reported, which is the
/// ARN a document names that role by.
async fn get_role(emulator: &Emulator, role_name: &str) -> (u16, Option<String>) {
    let (status, body) = emulator
        .query(
            ACCOUNT_KEY,
            "iam",
            IAM_VERSION,
            "GetRole",
            &[("RoleName", role_name.to_string())],
        )
        .await;
    (status, element(&body, "Arn"))
}

/// The ARN `iam:GetRole` reports for `role_name`, asserting that the report resolves it at all.
async fn reported_role_arn(emulator: &Emulator, case: &str, role_name: &str) -> String {
    let (status, arn) = get_role(emulator, role_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM must report the role {role_name:?}, got {status} with {arn:?}"
    );
    arn.unwrap_or_else(|| {
        panic!("case {case:?}: IAM's report of {role_name:?} must carry the role Arn")
    })
}

/// Store `document` on `bucket` and read it back: the put answers 204 with an empty body and
/// the read reports the bytes the put stored.
async fn stored_and_read_back(emulator: &Emulator, case: &str, bucket: &str, document: &str) {
    let stored = put_bucket_policy(emulator, bucket, document).await;
    assert_eq!(
        (stored.status, stored.body.as_str()),
        (204, ""),
        "case {case:?}: the document naming a role IAM reports must be stored with an empty \
         204, got {} with {}",
        stored.status,
        stored.body
    );
    let read = get_bucket_policy(emulator, bucket).await;
    assert_eq!(
        read.body, document,
        "case {case:?}: the stored policy must read back byte for byte, got {} with {}",
        read.status, read.body
    );
}

/// Assert the refusal a document naming an unresolvable grantee answers, and that the policy
/// the bucket already carried is untouched.
async fn refused(emulator: &Emulator, case: &str, bucket: &str, document: &str) {
    let answer = put_bucket_policy(emulator, bucket, document).await;
    assert_eq!(
        (answer.status, answer.error_code(), answer.error_message()),
        (
            400,
            MALFORMED_POLICY.to_string(),
            INVALID_PRINCIPAL.to_string()
        ),
        "case {case:?}: expected HTTP 400 {MALFORMED_POLICY} {INVALID_PRINCIPAL:?}, got {} \
         with {}",
        answer.status,
        answer.body
    );
    let read = get_bucket_policy(emulator, bucket).await;
    assert_eq!(
        read.body,
        baseline_document(bucket),
        "case {case:?}: a refused put must leave the stored policy as it was, got {}",
        read.body
    );
}

/// RULE: a bucket policy naming the service-linked role an AWS service keeps provisioned — the
/// role `iam:GetRole` reports and no caller created — is STORED and answered 204 with an empty
/// body.
#[tokio::test]
async fn a_policy_naming_a_service_provisioned_role_is_stored() {
    // The catalog rows this suite names are the ones IAM publishes for those principals.
    for (service_principal, role_name) in PUBLISHED_SERVICE_LINKED_ROLES {
        let published =
            service_com_amazonaws_iam_awsidentitymanagementv20100508::state::published_service_linked_role_name(
                service_principal,
            );
        assert_eq!(
            published,
            Some(role_name),
            "case {service_principal:?}: IAM must publish {role_name:?} for it, got \
             {published:?}"
        );
    }

    let forms = [Form::Alone, Form::InAList];
    for (index, (service_principal, role_name)) in
        PUBLISHED_SERVICE_LINKED_ROLES.into_iter().enumerate()
    {
        for (form_index, form) in forms.into_iter().enumerate() {
            let case = format!("the service-linked role of {service_principal} named {form:?}");
            let emulator = Emulator::new();
            let bucket = format!("slr-principal-{index}-{form_index}");
            create_bucket(&emulator, &bucket).await;

            // The ARN the document names is the one IAM's own report carries, so the two
            // readings are of one record rather than of two spellings.
            let arn = reported_role_arn(&emulator, &case, role_name).await;
            assert_eq!(
                arn,
                role_arn(&format!("/aws-service-role/{service_principal}/"), role_name),
                "case {case:?}: IAM must report the role under its service's own path, got \
                 {arn:?}"
            );

            let document = delivery_document(&form.element(&arn), &bucket);
            stored_and_read_back(&emulator, &case, &bucket, &document).await;

            // The same role named by the LAST statement of a document, so the grant is not
            // resolved only where a reader reaches it first.
            let trailing = trailing_grant_document(&form.element(&arn), &bucket);
            stored_and_read_back(&emulator, &case, &bucket, &trailing).await;
        }
    }
}

/// RULE, for the published name the ACCOUNT asked for itself: `iam:CreateServiceLinkedRole`
/// mints the account's own record under that name, and a document naming it is stored the same
/// way — the reading is about the role IAM reports, not about which record reported it.
#[tokio::test]
async fn a_policy_naming_a_service_linked_role_the_account_created_is_stored() {
    let case = "a service-linked role the account created itself";
    let service_principal = "autoscaling.amazonaws.com";
    let emulator = Emulator::new();
    let bucket = "slr-principal-account-created";
    create_bucket(&emulator, bucket).await;

    let (status, body) = emulator
        .query(
            ACCOUNT_KEY,
            "iam",
            IAM_VERSION,
            "CreateServiceLinkedRole",
            &[("AWSServiceName", service_principal.to_string())],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the service-linked role of {service_principal:?} must \
         succeed, got {status} with {body}"
    );
    let role_name = element(&body, "RoleName").unwrap_or_else(|| {
        panic!("case {case:?}: the create must report the RoleName, got {body}")
    });
    let arn = reported_role_arn(&emulator, case, &role_name).await;
    let document = delivery_document(&Form::Alone.element(&arn), bucket);
    stored_and_read_back(&emulator, case, bucket, &document).await;
}

/// RULE, the refusals: an ARN IAM reports NO role for still refuses the whole document 400
/// `MalformedPolicy` / `Invalid principal in policy`, and a role of ANOTHER account resolves
/// because this emulator's IAM is not the one to answer for it.
#[tokio::test]
async fn an_arn_iam_reports_no_role_for_is_refused_and_another_account_s_resolves() {
    let (service_principal, published_name) = PUBLISHED_SERVICE_LINKED_ROLES[0];
    let emulator = Emulator::new();
    let bucket = "slr-principal-refusals";
    create_bucket(&emulator, bucket).await;
    let baseline = baseline_document(bucket);
    let stored = put_bucket_policy(&emulator, bucket, &baseline).await;
    assert_eq!(
        stored.status, 204,
        "the baseline document must be stored first, got {} with {}",
        stored.status, stored.body
    );

    // (case, the ARN the document names)
    let unresolvable: [(&str, String); 4] = [
        (
            "a role name the account holds nothing under",
            role_arn("/", "no-such-role-at-all"),
        ),
        (
            // The ARN is compared in full: the published name at the account root is not the
            // role the service keeps provisioned under its own path.
            "the published service-linked role name at the account root",
            role_arn("/", published_name),
        ),
        (
            "the published name under ANOTHER service's path",
            role_arn("/aws-service-role/ecs.amazonaws.com/", published_name),
        ),
        (
            // A user and a role are different IAM entities even under one name.
            "an IAM user the account does not hold",
            format!(
                "arn:aws:iam::{}:user/no-such-user-at-all",
                engine::emulator_account_id()
            ),
        ),
    ];
    for (case, arn) in &unresolvable {
        let document = delivery_document(&Form::Alone.element(arn), bucket);
        refused(&emulator, case, bucket, &document).await;
    }

    // The same service-linked role in ANOTHER account: whose IAM this emulator is not the one
    // to ask, so the document is stored.
    let case = "the same service-linked role of another account";
    let elsewhere = format!(
        "arn:aws:iam::111122223333:role/aws-service-role/{service_principal}/{published_name}"
    );
    let document = delivery_document(&Form::Alone.element(&elsewhere), bucket);
    stored_and_read_back(&emulator, case, bucket, &document).await;
}

/// RULE as an invariant: the policy's reading and IAM's role report answer about the SAME
/// record — once the service-linked role is deleted, the report stops reporting it and the
/// identical document stops being storable.
#[tokio::test]
async fn the_policy_resolves_exactly_what_the_role_report_reports() {
    let (service_principal, published_name) = PUBLISHED_SERVICE_LINKED_ROLES[0];
    let case = "the service-linked role is deleted";
    let emulator = Emulator::new();
    let bucket = "slr-principal-withdrawn";
    create_bucket(&emulator, bucket).await;
    let baseline = baseline_document(bucket);
    let stored = put_bucket_policy(&emulator, bucket, &baseline).await;
    assert_eq!(
        stored.status, 204,
        "case {case:?}: the baseline document must be stored first, got {} with {}",
        stored.status, stored.body
    );

    // While IAM reports the role, the document naming it is storable.
    let arn = reported_role_arn(&emulator, case, published_name).await;
    let document = delivery_document(&Form::Alone.element(&arn), bucket);
    stored_and_read_back(&emulator, case, bucket, &document).await;
    let restored = put_bucket_policy(&emulator, bucket, &baseline).await;
    assert_eq!(
        restored.status, 204,
        "case {case:?}: the baseline must be restorable, got {} with {}",
        restored.status, restored.body
    );

    // The account asks for that service-linked role under its own name, so it holds a record
    // of its own to delete, and the record carries the identical ARN: one identity, whichever
    // record reports it.
    let (status, body) = emulator
        .query(
            ACCOUNT_KEY,
            "iam",
            IAM_VERSION,
            "CreateServiceLinkedRole",
            &[("AWSServiceName", service_principal.to_string())],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the service-linked role must succeed, got {status} with {body}"
    );
    let created = reported_role_arn(&emulator, case, published_name).await;
    assert_eq!(
        created, arn,
        "case {case:?}: the account's own record must carry the same ARN, got {created:?}"
    );

    // The deletion: "submits a service-linked role deletion request" and answers the
    // `DeletionTaskId` a caller polls (`DeleteServiceLinkedRole`), and the role is gone.
    let (status, body) = emulator
        .query(
            ACCOUNT_KEY,
            "iam",
            IAM_VERSION,
            "DeleteServiceLinkedRole",
            &[("RoleName", published_name.to_string())],
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the deletion must be submitted, got {status} with {body}"
    );
    let task = element(&body, "DeletionTaskId").unwrap_or_default();
    assert!(
        !task.is_empty(),
        "case {case:?}: the deletion must answer a DeletionTaskId, got {body}"
    );
    let (report_status, reported) = get_role(&emulator, published_name).await;
    assert_eq!(
        report_status, 404,
        "case {case:?}: IAM must report no role once it is deleted, got {report_status} with \
         {reported:?}"
    );

    // And the byte-identical document is now refused, so the two readings agree.
    refused(&emulator, case, bucket, &document).await;
}
