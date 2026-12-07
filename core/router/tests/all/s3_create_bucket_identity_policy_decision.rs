// SPDX-License-Identifier: CC0-1.0

//! What an assumed-role session may CREATE a bucket under, and what happens to the namespace
//! when the documents in force say nothing about the create.
//!
//! The rule under test: **a signed call of this service is judged, per IAM action, against the
//! identity-based documents in force on the principal the presented credential speaks for —
//! for the credential `sts:AssumeRole` vends, the ROLE's inline policies and the DEFAULT
//! version of every managed policy attached to it — and a call no statement of those documents
//! allows falls to IAM's implicit deny: HTTP 403 `AccessDenied`, naming the principal, the
//! action and the resource it addressed, with nothing written. The decision is taken for EVERY
//! action the call needs, so a create carrying a header that requires a further permission
//! needs that permission too.**
//!
//! A bucket create is the one call of this service that addresses a resource which does not
//! exist yet, so no resource policy stands beside those documents and the identity's own
//! documents are the whole decision. That is what makes least-privilege separation
//! demonstrable at all: a deploy-role-shaped role — an inline document granting
//! CloudFormation writes, S3 READS, a parameter read and one scoped `iam:PassRole`, beside the
//! AWS-published CloudFormation READ-ONLY managed policy a deployment toolkit attaches to it —
//! must not be able to mint buckets.
//!
//! Three crates have to agree for it to hold — IAM holds the role, its inline documents and
//! the managed policies attached to it, STS mints the session credential and names its
//! principal, S3 decides the call — so the suite lives here; a crate-local suite only ever
//! sees one side.
//!
//! The rows differ along what the rule generalises over: WHERE the documents in force come
//! from (no document at all, an inline document, an attached AWS-published managed policy,
//! and both together), what they say (a deploy-role-shaped grant, the literal action, a
//! `*`-terminated family covering it, the whole service namespace, and a broad grant beside an
//! explicit `Deny`), whether the statement's `Resource` covers the bucket the create names, and
//! which of the create's actions they cover — a create naming an Object Ownership setting needs
//! `s3:PutBucketOwnershipControls` beside `s3:CreateBucket`. Every refused row is followed by a
//! read of the namespace through the account's own credential, so "no bucket comes into being"
//! is asserted rather than assumed.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries.
const ACCOUNT_ID: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The long-term key every emulator publishes, which is the account's own credential: what the
/// role is created with, what the session is assumed from, and what reads the namespace back.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The session name every `AssumeRole` here asks for — the last segment of the `assumed-role`
/// principal a refusal names.
const SESSION_NAME: &str = "probe";

/// The error code S3 refuses an unauthorized call with.
const ACCESS_DENIED_CODE: &str = "AccessDenied";

/// The IAM action a general purpose bucket's create is authorized under.
const CREATE_BUCKET_ACTION: &str = "s3:CreateBucket";

/// The further action a create that names an Object Ownership setting needs.
const PUT_BUCKET_OWNERSHIP_CONTROLS_ACTION: &str = "s3:PutBucketOwnershipControls";

/// The AWS-published managed policy a deployment toolkit attaches to the role it deploys a
/// stack as: the READ-ONLY half of the CloudFormation family, which grants no S3 action at all.
const CLOUDFORMATION_READ_ONLY: &str = "arn:aws:iam::aws:policy/AWSCloudFormationReadOnlyAccess";

/// A trust policy granting the account root permission to assume a role.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"AWS":"arn:aws:iam::000000000000:root"},"Action":"sts:AssumeRole"}]}"#
);

/// IAM, STS and S3 over ONE engine, as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and whose
/// credential is `access_key_id` — the key a service reads the caller's identity from. The
/// signature is never checked: request authentication is off.
fn authorization(access_key_id: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Post one awsQuery form body to `signing_name`, presenting `access_key_id`.
async fn query(
    router: &MultiServiceRouter,
    access_key_id: &str,
    signing_name: &str,
    body: String,
) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(access_key_id, signing_name))
        .body(Bytes::from(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One IAM action, presenting the account's own credential.
async fn iam(router: &MultiServiceRouter, body: String) -> (u16, String) {
    query(
        router,
        AMBIENT_KEY,
        "iam",
        format!("Version=2010-05-08&{body}"),
    )
    .await
}

/// One S3 request, presented as signed by `access_key_id` and carrying `headers`.
async fn s3(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization(access_key_id, "s3"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(Bytes::new()).expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Create a role the account root may assume, as the account's own credential.
async fn create_role(router: &MultiServiceRouter, role_name: &str) {
    let (status, body) = iam(
        router,
        format!(
            "Action=CreateRole&RoleName={role_name}&AssumeRolePolicyDocument={}",
            form_encode(TRUST_POLICY)
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: CreateRole expected 200, got {status}: {body}"
    );
}

/// Embed one inline policy in a role, as the account's own credential.
async fn put_role_policy(router: &MultiServiceRouter, role_name: &str, document: &str) {
    let (status, body) = iam(
        router,
        format!(
            "Action=PutRolePolicy&RoleName={role_name}&PolicyName=default&PolicyDocument={}",
            form_encode(document)
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: PutRolePolicy expected 200, got {status}: {body}"
    );
}

/// Attach one managed policy to a role, as the account's own credential.
async fn attach_role_policy(router: &MultiServiceRouter, role_name: &str, policy_arn: &str) {
    let (status, body) = iam(
        router,
        format!(
            "Action=AttachRolePolicy&RoleName={role_name}&PolicyArn={}",
            form_encode(policy_arn)
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: AttachRolePolicy({policy_arn}) expected 200, got {status}: {body}"
    );
}

/// Assume `role_name` and answer the access key id of the session STS minted.
async fn assume(router: &MultiServiceRouter, role_name: &str) -> String {
    let (status, body) = query(
        router,
        AMBIENT_KEY,
        "sts",
        format!(
            "Action=AssumeRole&Version=2011-06-15&RoleArn={}&RoleSessionName={SESSION_NAME}",
            form_encode(&format!("arn:aws:iam::{ACCOUNT_ID}:role/{role_name}"))
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "AssumeRole for {role_name} expected 200, got {status}: {body}"
    );
    element(&body, "AccessKeyId")
}

/// The `<Message>` of an error document, with the quotation marks S3 wraps a resource in read
/// back from the entity the XML document spells them as.
fn message_of(body: &str) -> String {
    element(body, "Message").replace("&quot;", "\"")
}

/// The refusal S3 answers a call no identity-based document allows with.
fn no_identity_policy_allows(role: &str, action: &str, bucket: &str) -> String {
    format!(
        "User: arn:aws:sts::{ACCOUNT_ID}:assumed-role/{role}/{SESSION_NAME} is not authorized \
         to perform: {action} on resource: \"arn:aws:s3:::{bucket}\" because no identity-based \
         policy allows the {action} action"
    )
}

/// The refusal S3 answers a call a document explicitly denies with.
fn explicit_deny(role: &str, action: &str, bucket: &str) -> String {
    format!(
        "User: arn:aws:sts::{ACCOUNT_ID}:assumed-role/{role}/{SESSION_NAME} is not authorized \
         to perform: {action} on resource: \"arn:aws:s3:::{bucket}\" with an explicit deny in \
         an identity-based policy"
    )
}

/// The inline document a deployment toolkit's DEPLOY role carries: CloudFormation writes, S3
/// READS, one parameter read and a single `iam:PassRole` scoped to the execution role — and no
/// statement about creating a bucket.
fn deploy_role_document() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": [
                    "cloudformation:CreateChangeSet",
                    "cloudformation:DeleteChangeSet",
                    "cloudformation:DescribeChangeSet",
                    "cloudformation:DescribeStacks",
                    "cloudformation:ExecuteChangeSet",
                    "cloudformation:CreateStack",
                    "cloudformation:UpdateStack"
                ],
                "Resource": "*"
            },
            {
                "Effect": "Allow",
                "Action": ["s3:GetObject*", "s3:GetBucket*", "s3:List*"],
                "Resource": "*"
            },
            {
                "Effect": "Allow",
                "Action": "ssm:GetParameter",
                "Resource": format!(
                    "arn:aws:ssm:{REGION}:{ACCOUNT_ID}:parameter/toolkit-bootstrap/version"
                )
            },
            {
                "Effect": "Allow",
                "Action": "iam:PassRole",
                "Resource": format!("arn:aws:iam::{ACCOUNT_ID}:role/toolkit-cfn-exec-role")
            }
        ]
    })
    .to_string()
}

/// One identity-based document stating `effect` over `actions` and `resources`.
fn document(effect: &str, actions: &[&str], resources: &[String]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Action": actions,
            "Resource": resources
        }]
    })
    .to_string()
}

/// What a row expects of its create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The documents in force allow every action the create needs, so the bucket is created.
    Served,
    /// Nothing in them allows the named action, so the create falls to IAM's implicit deny.
    NoPolicyAllows(&'static str),
    /// A statement of them explicitly denies the named action.
    Denied(&'static str),
}

/// One row: the documents in force on the role, whether the create names an Object Ownership
/// setting, and what the create then answers.
struct Row {
    /// What the row is, quoted by every assertion it makes.
    case: &'static str,
    /// The inline document embedded in the role, or `None` for a role carrying none.
    document: Option<String>,
    /// The managed policies attached to the role.
    attached: &'static [&'static str],
    /// The Object Ownership setting the create names, if any — naming one needs
    /// `s3:PutBucketOwnershipControls` beside the create action.
    object_ownership: Option<&'static str>,
    /// What the create answers.
    expected: Expect,
}

/// The bucket a row's create names.
fn bucket_name(index: usize) -> String {
    format!("identity-decided-create-{index}")
}

/// The role a row assumes a session of.
fn role_name(index: usize) -> String {
    format!("CreateBucketRole{index}")
}

/// The index of the row whose grant names ONE bucket's ARN, which is the bucket the row after
/// it addresses too — so one row's grant covers its own create and the next one's does not.
const SCOPED_GRANT_ROW: usize = 5;

/// The rows, each built against the bucket name its own create names.
fn rows() -> Vec<Row> {
    let every_resource = vec!["*".to_string()];
    let one_bucket = vec![format!("arn:aws:s3:::{}", bucket_name(SCOPED_GRANT_ROW))];
    vec![
        Row {
            case: "a role carrying no identity-based document at all",
            document: None,
            attached: &[],
            object_ownership: None,
            expected: Expect::NoPolicyAllows(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "a deploy-role inline document: cloudformation, S3 reads, a parameter and a \
                   scoped PassRole",
            document: Some(deploy_role_document()),
            attached: &[],
            object_ownership: None,
            expected: Expect::NoPolicyAllows(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "the AWS-published CloudFormation read-only managed policy alone",
            document: None,
            attached: &[CLOUDFORMATION_READ_ONLY],
            object_ownership: None,
            expected: Expect::NoPolicyAllows(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "a deploy role as a toolkit bootstrap builds it: the inline document beside \
                   the CloudFormation read-only managed policy",
            document: Some(deploy_role_document()),
            attached: &[CLOUDFORMATION_READ_ONLY],
            object_ownership: None,
            expected: Expect::NoPolicyAllows(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "the literal create action over every resource",
            document: Some(document("Allow", &[CREATE_BUCKET_ACTION], &every_resource)),
            attached: &[],
            object_ownership: None,
            expected: Expect::Served,
        },
        Row {
            case: "the create action on the bucket's own ARN",
            document: Some(document("Allow", &[CREATE_BUCKET_ACTION], &one_bucket)),
            attached: &[],
            object_ownership: None,
            expected: Expect::Served,
        },
        Row {
            case: "the whole service namespace on ANOTHER bucket's ARN",
            document: Some(document("Allow", &["s3:*"], &one_bucket)),
            attached: &[],
            object_ownership: None,
            expected: Expect::NoPolicyAllows(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "a family wildcard covering the create action, beside the read-only managed \
                   policy",
            document: Some(document("Allow", &["s3:Create*"], &every_resource)),
            attached: &[CLOUDFORMATION_READ_ONLY],
            object_ownership: None,
            expected: Expect::Served,
        },
        Row {
            case: "the whole service namespace",
            document: Some(document("Allow", &["s3:*"], &every_resource)),
            attached: &[],
            object_ownership: None,
            expected: Expect::Served,
        },
        Row {
            case: "a broad grant beside an explicit deny of the create action",
            document: Some(
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        { "Effect": "Allow", "Action": "s3:*", "Resource": "*" },
                        { "Effect": "Deny", "Action": CREATE_BUCKET_ACTION, "Resource": "*" }
                    ]
                })
                .to_string(),
            ),
            attached: &[],
            object_ownership: None,
            expected: Expect::Denied(CREATE_BUCKET_ACTION),
        },
        Row {
            case: "the create action alone, for a create that also names an Object Ownership \
                   setting",
            document: Some(document("Allow", &[CREATE_BUCKET_ACTION], &every_resource)),
            attached: &[],
            object_ownership: Some("ObjectWriter"),
            expected: Expect::NoPolicyAllows(PUT_BUCKET_OWNERSHIP_CONTROLS_ACTION),
        },
        Row {
            case: "the create and ownership-controls actions, for the same create",
            document: Some(document(
                "Allow",
                &[CREATE_BUCKET_ACTION, PUT_BUCKET_OWNERSHIP_CONTROLS_ACTION],
                &every_resource,
            )),
            attached: &[],
            object_ownership: Some("ObjectWriter"),
            expected: Expect::Served,
        },
    ]
}

/// RULE: a bucket create signed by a role session is allowed exactly when a statement of the
/// documents in force on that role — its inline policies and the managed policies attached to
/// it — covers every action the create needs on the bucket it names; a create no statement
/// covers is refused 403 `AccessDenied` in S3's sentence and leaves the name free, and one a
/// statement denies is refused naming that deny.
#[tokio::test]
async fn a_bucket_create_is_decided_against_the_sessions_identity_documents() {
    let router = build_router();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let bucket = bucket_name(index);
        let role = role_name(index);
        create_role(&router, &role).await;
        if let Some(document) = &row.document {
            put_role_policy(&router, &role, document).await;
        }
        for policy_arn in row.attached {
            attach_role_policy(&router, &role, policy_arn).await;
        }
        let session = assume(&router, &role).await;

        // The Object Ownership setting a create carries travels in the header the model binds
        // it to, which is what decides whether the create needs that setting's permission
        // beside the create one.
        let headers: Vec<(&str, &str)> = row
            .object_ownership
            .map(|ownership| vec![("x-amz-object-ownership", ownership)])
            .unwrap_or_default();
        let (status, body) = s3(&router, &session, "PUT", &format!("/{bucket}"), &headers).await;

        match row.expected {
            Expect::Served => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the documents in force allow the create, so it must be \
                     served, got {status}: {body}"
                );
                // The bucket really came into being: the account's own credential, which no
                // identity-based document bounds, reads it back.
                let (head, head_body) =
                    s3(&router, AMBIENT_KEY, "HEAD", &format!("/{bucket}"), &[]).await;
                assert_eq!(
                    head, 200,
                    "case {case:?}: the created bucket must read back, got {head}: {head_body}"
                );
            }
            Expect::NoPolicyAllows(action) | Expect::Denied(action) => {
                assert_eq!(
                    status, 403,
                    "case {case:?}: expected HTTP 403, got {status}: {body}"
                );
                assert_eq!(
                    element(&body, "Code"),
                    ACCESS_DENIED_CODE,
                    "case {case:?}: expected code {ACCESS_DENIED_CODE}, got {body}"
                );
                let expected = match row.expected {
                    Expect::Denied(_) => explicit_deny(&role, action, &bucket),
                    _ => no_identity_policy_allows(&role, action, &bucket),
                };
                assert_eq!(
                    message_of(&body),
                    expected,
                    "case {case:?}: the refusal must name the session, the action and the \
                     resource, got {body}"
                );
                // No bucket came into being, so the account's own credential finds none.
                let (head, head_body) =
                    s3(&router, AMBIENT_KEY, "HEAD", &format!("/{bucket}"), &[]).await;
                assert_eq!(
                    head, 404,
                    "case {case:?}: a refused create must leave no bucket behind, got {head}: \
                     {head_body}"
                );
            }
        }
    }
}
