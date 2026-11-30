// SPDX-License-Identifier: CC0-1.0

//! The asset-publishing role a toolkit bootstrap stack installs, and what a session of it may
//! really do to the staging bucket of the same stack.
//!
//! The rule under test: **a statement of an identity-based document a stack attaches to a role
//! authorizes a call of a session of that role exactly when one of the statement's `Action`
//! patterns covers the call's IAM action — a literal action, or a `*`-terminated family prefix
//! of it — AND one of its `Resource` ARNs covers the resource the call addresses: the BUCKET's
//! own ARN for a bucket-scoped action such as `s3:ListBucket`, and an ARN covering the object
//! KEY for an object-scoped one such as `s3:GetObject` or `s3:PutObject`. A call neither half
//! covers is refused 403 `AccessDenied`, naming the assumed-role session, the action nothing
//! granted and the resource it addressed.**
//!
//! That rule is what makes a toolkit bootstrap usable: the publishing role's document states
//! its bucket actions as families (`s3:List*`, `s3:GetObject*`, `s3:PutObject*`, `s3:Abort*`)
//! over the two ARNs of one bucket, and the client that publishes an asset runs a bucket
//! listing before it writes. Four crates have to agree for it to hold — CloudFormation embeds
//! the document in the role, IAM holds it, STS mints the session and S3 decides the call — so
//! the suite lives here: a crate-local suite only ever sees one side.
//!
//! The rows differ along what the rule generalises over: how the document states the actions (a
//! family wildcard, the literal action, the whole service namespace, and a family that does NOT
//! cover the call), which resources it names (the bucket and its objects, the bucket alone, the
//! objects alone), how the template spells the bucket's ARN (`Fn::GetAtt` with a joined suffix,
//! and an `Fn::Sub` dotted reference), and the qualifier the names of the bucket and the role
//! are composed from. Each row drives all three calls — one bucket-scoped and two
//! object-scoped — and the fully granted rows also publish an object and read it back through
//! the session, so a grant is shown to carry data rather than just a status.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The region every request here is signed for, and the one the stack's names carry.
const REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries, which owns every bucket it holds.
const ACCOUNT_ID: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The long-term key every emulator publishes, which is the account's own credential: what the
/// stack is deployed with, what the session is assumed from and what seeds the read rows'
/// object.
const AMBIENT_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The session name the publishing session is assumed under — the last segment of the
/// `assumed-role` principal a refusal names.
const SESSION_NAME: &str = "publisher";

/// How a stack read waits for the deployment's clock-owed span to come due: look again, with a
/// deadline generous enough that a loaded host still reaches it.
const POLL_INTERVAL: Duration = Duration::from_millis(250);
const POLL_ATTEMPTS: usize = 240;

/// The terminal status a created stack reports.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The key the account's own credential seeds in every row's bucket, which the read call
/// addresses and an authorized listing reports.
const SEEDED_KEY: &str = "assets/seeded.txt";

/// The key the write call publishes, and the bytes it publishes there — read back through the
/// session on the rows that may do both.
const PUBLISHED_KEY: &str = "assets/published.zip";
const PUBLISHED_BODY: &[u8] = b"an asset the session published";

/// The error code S3 refuses an unauthorized call with.
const ACCESS_DENIED_CODE: &str = "AccessDenied";

/// The four services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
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

/// Call one CloudFormation operation over its awsQuery wire, as the account's own credential.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    query(router, AMBIENT_KEY, "cloudformation", body).await
}

/// One S3 request, presented as signed by `access_key_id`.
async fn s3(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("content-type", "application/octet-stream")
        .header("authorization", authorization(access_key_id, "s3"))
        .body(Bytes::copy_from_slice(body))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// How the template states the staging bucket's ARN inside the role's document — the two
/// spellings a stack uses for the same value.
#[derive(Debug, Clone, Copy)]
enum ArnForm {
    /// `Fn::GetAtt` for the bucket's ARN, with the object suffix appended by `Fn::Join`.
    GetAtt,
    /// An `Fn::Sub` whose dotted `${Bucket.Arn}` reference reads the same attribute.
    Sub,
}

impl ArnForm {
    /// The `Resource` entry naming the BUCKET itself.
    fn bucket(self) -> Value {
        match self {
            Self::GetAtt => json!({ "Fn::GetAtt": ["StagingBucket", "Arn"] }),
            Self::Sub => json!({ "Fn::Sub": "${StagingBucket.Arn}" }),
        }
    }

    /// The `Resource` entry covering every OBJECT KEY of that bucket.
    fn objects(self) -> Value {
        match self {
            Self::GetAtt => json!({
                "Fn::Join": ["", [{ "Fn::GetAtt": ["StagingBucket", "Arn"] }, "/*"]]
            }),
            Self::Sub => json!({ "Fn::Sub": "${StagingBucket.Arn}/*" }),
        }
    }
}

/// Which of the bucket's two resource scopes the statement names.
#[derive(Debug, Clone, Copy)]
enum Scope {
    /// Both, as a publishing role's document states them.
    BucketAndObjects,
    /// The bucket's own ARN alone — no object key is covered.
    BucketOnly,
    /// The objects alone — the bucket's own ARN is not covered.
    ObjectsOnly,
}

impl Scope {
    /// The statement's `Resource` list under `form`.
    fn resources(self, form: ArnForm) -> Value {
        match self {
            Self::BucketAndObjects => json!([form.bucket(), form.objects()]),
            Self::BucketOnly => json!([form.bucket()]),
            Self::ObjectsOnly => json!([form.objects()]),
        }
    }
}

/// WHICH call the session makes over the bucket the stack created.
#[derive(Debug, Clone, Copy)]
enum Call {
    /// `ListObjectsV2`, authorized under `s3:ListBucket` on the BUCKET's ARN.
    List,
    /// `GetObject`, authorized under `s3:GetObject` on the key's ARN.
    Read,
    /// `PutObject`, authorized under `s3:PutObject` on the key's ARN.
    Write,
}

impl Call {
    /// The IAM action the call is authorized under, as S3 publishes it.
    fn action(self) -> &'static str {
        match self {
            Self::List => "s3:ListBucket",
            Self::Read => "s3:GetObject",
            Self::Write => "s3:PutObject",
        }
    }

    /// The ARN of the resource the call addresses in `bucket`.
    fn resource(self, bucket: &str) -> String {
        match self {
            Self::List => format!("arn:aws:s3:::{bucket}"),
            Self::Read => format!("arn:aws:s3:::{bucket}/{SEEDED_KEY}"),
            Self::Write => format!("arn:aws:s3:::{bucket}/{PUBLISHED_KEY}"),
        }
    }

    /// Make the call as `access_key_id`.
    async fn drive(
        self,
        router: &MultiServiceRouter,
        access_key_id: &str,
        bucket: &str,
    ) -> (u16, String) {
        match self {
            Self::List => {
                s3(
                    router,
                    access_key_id,
                    "GET",
                    &format!("/{bucket}?list-type=2"),
                    b"",
                )
                .await
            }
            Self::Read => {
                s3(
                    router,
                    access_key_id,
                    "GET",
                    &format!("/{bucket}/{SEEDED_KEY}"),
                    b"",
                )
                .await
            }
            Self::Write => {
                s3(
                    router,
                    access_key_id,
                    "PUT",
                    &format!("/{bucket}/{PUBLISHED_KEY}"),
                    PUBLISHED_BODY,
                )
                .await
            }
        }
    }
}

/// Every call a row drives, in the order a publishing client makes them: the listing preflight
/// first, then the object calls.
const CALLS: [Call; 3] = [Call::List, Call::Read, Call::Write];

/// The actions a toolkit bootstrap's publishing document states for its staging bucket, as
/// families rather than literal actions.
const PUBLISHING_FAMILIES: &[&str] = &[
    "s3:GetObject*",
    "s3:GetBucket*",
    "s3:GetEncryptionConfiguration",
    "s3:List*",
    "s3:DeleteObject*",
    "s3:PutObject*",
    "s3:Abort*",
];

/// One row: the document a stack attaches to its publishing role, and which of the three calls
/// a session of that role may then make.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// What the row is, quoted by every assertion it makes.
    case: &'static str,
    /// The qualifier the bucket's and the role's names are composed from.
    qualifier: &'static str,
    /// The statement's `Action` list.
    actions: &'static [&'static str],
    /// The statement's `Resource` list.
    scope: Scope,
    /// How the template spells the bucket's ARN inside it.
    form: ArnForm,
    /// Whether the listing, the read and the write are authorized, in [`CALLS`] order.
    allowed: [bool; 3],
}

/// The bucket a row's stack creates, named as a toolkit bootstrap names its staging bucket.
fn bucket_name(row: &Row) -> String {
    format!("cdk-{}-assets-{ACCOUNT_ID}-{REGION}", row.qualifier)
}

/// The role a row's stack creates, named as a toolkit bootstrap names its file-publishing role.
fn role_name(row: &Row) -> String {
    format!(
        "cdk-{}-file-publishing-role-{ACCOUNT_ID}-{REGION}",
        row.qualifier
    )
}

/// The `<Message>` of an error document, with the quotation marks S3 wraps a resource in read
/// back from the entity the XML document spells them as.
fn message_of(body: &str) -> String {
    element(body, "Message").replace("&quot;", "\"")
}

/// The refusal S3 answers a call no identity-based document allows with: the session that
/// signed, the action nothing granted and the resource the call addressed.
fn expected_denial(role: &str, action: &str, resource: &str) -> String {
    format!(
        "User: arn:aws:sts::{ACCOUNT_ID}:assumed-role/{role}/{SESSION_NAME} is not authorized \
         to perform: {action} on resource: \"{resource}\" because no identity-based policy \
         allows the {action} action"
    )
}

/// The template a row deploys: the staging bucket, the publishing role the account may assume,
/// and the row's document attached to that role as an `AWS::IAM::Policy` naming it — the shape
/// a toolkit bootstrap stack states them in.
fn template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "Qualifier": { "Type": "String", "Default": row.qualifier }
        },
        "Resources": {
            "StagingBucket": {
                "Type": "AWS::S3::Bucket",
                "Properties": {
                    "BucketName": {
                        "Fn::Sub": "cdk-${Qualifier}-assets-${AWS::AccountId}-${AWS::Region}"
                    }
                }
            },
            "FilePublishingRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Action": "sts:AssumeRole",
                            "Effect": "Allow",
                            "Principal": { "AWS": { "Ref": "AWS::AccountId" } }
                        }]
                    },
                    "RoleName": {
                        "Fn::Sub":
                            "cdk-${Qualifier}-file-publishing-role-${AWS::AccountId}-${AWS::Region}"
                    }
                }
            },
            "FilePublishingRoleDefaultPolicy": {
                "Type": "AWS::IAM::Policy",
                "Properties": {
                    "PolicyName": {
                        "Fn::Sub": "cdk-${Qualifier}-file-publishing-role-default-policy"
                    },
                    "Roles": [{ "Ref": "FilePublishingRole" }],
                    "PolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Action": row.actions,
                            "Resource": row.scope.resources(row.form)
                        }]
                    }
                }
            }
        },
        "Outputs": {
            "BucketName": { "Value": { "Ref": "StagingBucket" } },
            "RoleName": { "Value": { "Ref": "FilePublishingRole" } }
        }
    })
    .to_string()
}

/// Start `stack_name`'s deployment; the settling is waited for separately so the rows' stacks
/// come due alongside one another.
async fn create(router: &MultiServiceRouter, stack_name: &str, template: &str) {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            // The template names an IAM role, which is what this capability covers.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateStack for {stack_name} expected 200, got {status}: {body}"
    );
}

/// Re-read `stack_name` until it has stopped moving, and answer the status it settled in.
async fn settled_status(router: &MultiServiceRouter, stack_name: &str) -> String {
    let mut described = String::new();
    for attempt in 0..POLL_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "DescribeStacks for {stack_name} expected 200, got {status}: {body}"
        );
        described = body;
        if !described.contains("IN_PROGRESS") {
            break;
        }
    }
    element(&described, "StackStatus")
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

/// RULE: a session of a role a stack attached a document to may make exactly the calls one of
/// that document's statements covers in BOTH halves — an `Action` pattern covering the call's
/// action, and a `Resource` ARN covering what the call addresses — and every other call is
/// refused 403 naming the session, the action and the resource.
#[tokio::test]
async fn a_stack_attached_document_decides_each_publishing_call_by_action_and_resource() {
    let rows: &[Row] = &[
        Row {
            case: "the publishing families over the bucket and its objects",
            qualifier: "hnb659fds",
            actions: PUBLISHING_FAMILIES,
            scope: Scope::BucketAndObjects,
            form: ArnForm::GetAtt,
            allowed: [true, true, true],
        },
        Row {
            case: "the same grant with the bucket ARN read by a dotted Fn::Sub reference",
            qualifier: "subform",
            actions: PUBLISHING_FAMILIES,
            scope: Scope::BucketAndObjects,
            form: ArnForm::Sub,
            allowed: [true, true, true],
        },
        Row {
            case: "the literal actions rather than their families",
            qualifier: "literal",
            actions: &["s3:ListBucket", "s3:GetObject", "s3:PutObject"],
            scope: Scope::BucketAndObjects,
            form: ArnForm::Sub,
            allowed: [true, true, true],
        },
        Row {
            case: "the whole service namespace",
            qualifier: "allofs3",
            actions: &["s3:*"],
            scope: Scope::BucketAndObjects,
            form: ArnForm::GetAtt,
            allowed: [true, true, true],
        },
        Row {
            case: "the publishing families on the bucket's own ARN alone",
            qualifier: "bucketonly",
            actions: PUBLISHING_FAMILIES,
            scope: Scope::BucketOnly,
            form: ArnForm::GetAtt,
            allowed: [true, false, false],
        },
        Row {
            case: "the publishing families on the objects alone",
            qualifier: "objectsonly",
            actions: PUBLISHING_FAMILIES,
            scope: Scope::ObjectsOnly,
            form: ArnForm::Sub,
            allowed: [false, true, true],
        },
        Row {
            case: "a listing action of its own that does not cover the bucket listing",
            qualifier: "versions",
            actions: &["s3:ListBucketVersions", "s3:GetObject*", "s3:PutObject*"],
            scope: Scope::BucketAndObjects,
            form: ArnForm::Sub,
            allowed: [false, true, true],
        },
        Row {
            case: "a read-only family, which covers neither the listing nor the write",
            qualifier: "getonly",
            actions: &["s3:GetObject*"],
            scope: Scope::BucketAndObjects,
            form: ArnForm::GetAtt,
            allowed: [false, true, false],
        },
    ];

    let router = build_router();

    // Every row's stack is started first, so the clock-owed spans of the eight deployments come
    // due alongside one another rather than one after the other.
    let stacks: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(index, _)| format!("BootstrapGrant{index}"))
        .collect();
    for (row, stack) in rows.iter().zip(&stacks) {
        create(&router, stack, &template(row)).await;
    }

    for (row, stack) in rows.iter().zip(&stacks) {
        let case = row.case;
        let status = settled_status(&router, stack).await;
        assert_eq!(
            status, CREATE_COMPLETE,
            "case {case:?}: the stack must reach {CREATE_COMPLETE}, got {status:?}"
        );

        let bucket = bucket_name(row);
        let role = role_name(row);

        // The object the read call addresses is written by the account's own credential, which
        // no identity-based document bounds, so the row decides only the SESSION's access.
        let (seed_status, seed_body) = s3(
            &router,
            AMBIENT_KEY,
            "PUT",
            &format!("/{bucket}/{SEEDED_KEY}"),
            b"seeded by the account",
        )
        .await;
        assert_eq!(
            seed_status, 200,
            "case {case:?}: the seeded object must be written, got {seed_status}: {seed_body}"
        );

        let session = assume(&router, &role).await;
        for (call, allowed) in CALLS.into_iter().zip(row.allowed) {
            let action = call.action();
            let resource = call.resource(&bucket);
            let (status, body) = call.drive(&router, &session, &bucket).await;
            if allowed {
                assert_eq!(
                    status, 200,
                    "case {case:?} ({call:?}): expected HTTP 200 for the session, got {status}: \
                     {body}"
                );
                if matches!(call, Call::List) {
                    assert!(
                        body.contains(&format!("<Key>{SEEDED_KEY}</Key>")),
                        "case {case:?} ({call:?}): the listing must report {SEEDED_KEY}, got \
                         {body}"
                    );
                }
            } else {
                assert_eq!(
                    status, 403,
                    "case {case:?} ({call:?}): expected HTTP 403 for the session, got {status}: \
                     {body}"
                );
                assert_eq!(
                    element(&body, "Code"),
                    ACCESS_DENIED_CODE,
                    "case {case:?} ({call:?}): expected code {ACCESS_DENIED_CODE}, got {body}"
                );
                assert_eq!(
                    message_of(&body),
                    expected_denial(&role, action, &resource),
                    "case {case:?} ({call:?}): the refusal must name the session, the action and \
                     the resource, got {body}"
                );
            }
        }

        // A row that may both write and read publishes real bytes: the object the session put
        // is read back through the same session, which is what asset publication depends on.
        if row.allowed[1] && row.allowed[2] {
            let (status, body) = s3(
                &router,
                &session,
                "GET",
                &format!("/{bucket}/{PUBLISHED_KEY}"),
                b"",
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the published object must read back, got {status}: {body}"
            );
            assert_eq!(
                body.as_bytes(),
                PUBLISHED_BODY,
                "case {case:?}: expected the published bytes, got {body:?}"
            );
        }
    }
}
