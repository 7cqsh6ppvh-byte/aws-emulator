// SPDX-License-Identifier: CC0-1.0

//! Whether a Clean Rooms ML membership's ML configuration may be assigned at all, decided by
//! what the service access role it carries may WRITE.
//!
//! RULE: an `MLOutputConfiguration` names the place ML output is stored and the role it is
//! stored under — `MLOutputConfiguration$roleArn` is "the Amazon Resource Name (ARN) of the
//! service access role that is used to store the model artifacts", and
//! `CreateConfiguredAudienceModelRequest$outputConfig` states the requirement on such a role in
//! full ("the IAM Role must have s3:PutObject permission on the destination Amazon S3
//! location") — so an assignment is accepted only where the permissions in force on that role
//! admit Amazon S3's own write of the objects under the destination it names, and one they do
//! not is refused `AccessDeniedException` (HTTP 403) and persists NOTHING, which the read after
//! each refusal asserts.
//!
//! TWO documents are in force on such a write — the role's own identity-based policies and the
//! destination bucket's own policy — and within one account an `Allow` from either grants while
//! an explicit `Deny` from either refuses, so both sides decide an assignment here.
//!
//! Only what the account's records ANSWER refuses one: a configuration naming no destination at
//! all, and one naming a role this account's IAM holds nothing under, establish nothing and are
//! accepted — such a service access role is routinely provisioned out of band.
//!
//! This suite lives here because every record the decision reads belongs to another service and
//! is written through that service's own API on the SAME engine: the membership the
//! configuration belongs to through Clean Rooms' `CreateCollaboration` / `CreateMembership`,
//! the role and its policies through IAM's `CreateRole` / `PutRolePolicy`, and the bucket and
//! its policy through Amazon S3's `CreateBucket` / `PutBucketPolicy` — so what the handler reads
//! is what those services persisted and not a copy.
//!
//! The rows differ along what the rule generalises over: which side states the permission (the
//! role's documents, the bucket's policy, neither), the form of the statement (the action it
//! names, the resource it names, whether it is a wildcard, whether an explicit deny stands
//! beside it), and the form of the destination (a prefix, a deep path, a bucket root).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The region every request below is signed for, and the one its ARNs name.
const REGION: &str = "us-west-2";

/// The account every emulated resource belongs to.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The service principal Clean Rooms ML assumes a caller-supplied role as, as the crate states
/// it.
const SERVICE_PRINCIPAL: &str =
    service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::state::role_authorization::SERVICE_PRINCIPAL;

/// One emulator carrying the four services over ONE shared engine, exactly as the production
/// router builds them: Clean Rooms ML, the Clean Rooms that holds the membership, the IAM that
/// holds the role and the Amazon S3 that holds the destination bucket.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One request to the service `signing_name` serves; answers its status and body bytes. The
/// SigV4 credential scope is the routing key, so it is what sends a request to one service
/// rather than another.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        );
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, response.body().to_vec())
}

/// What one restJson1 call answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`, possibly namespace-qualified), or the empty string on a
    /// success.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit(['#', ':'])
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `message` of a failure body.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn at(&self, member: &str) -> Value {
        self.body.get(member).cloned().unwrap_or(Value::Null)
    }
}

/// One restJson1 call to `signing_name`'s endpoint.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let headers: &[(&str, &str)] = if payload.is_empty() {
        &[]
    } else {
        &[("content-type", "application/json")]
    };
    let (status, answered) = send(
        router,
        signing_name,
        method,
        uri,
        headers,
        payload.into_bytes(),
    )
    .await;
    let body = if answered.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&answered)
            )
        })
    };
    Answer { status, body }
}

/// One awsQuery call to IAM, answered with the HTTP status and the XML body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = send(
        router,
        "iam",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    )
    .await;
    (status, String::from_utf8_lossy(&answered).to_string())
}

/// A trust policy Clean Rooms ML can use: one `Allow` of `sts:AssumeRole` naming this service.
fn assumable_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity policy with one statement of `effect` over `action` on `resource`.
fn identity_policy(effect: &str, action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": effect, "Action": action, "Resource": resource }],
    })
    .to_string()
}

/// Create the role `name` in IAM, with `document` in force on it as its one inline policy when
/// a row states one, and hand back the ARN IAM minted.
async fn given_role(router: &MultiServiceRouter, name: &str, document: Option<&str>) -> String {
    let (status, created) = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &assumable_trust()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole({name:?}) must persist the role, got {status}: {created}"
    );
    if let Some(document) = document {
        let (status, answered) = iam(
            router,
            "PutRolePolicy",
            &[
                ("RoleName", name),
                ("PolicyName", "ml-output-write"),
                ("PolicyDocument", document),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "setup: PutRolePolicy({name:?}) must persist the policy, got {status}: {answered}"
        );
    }
    element(&created, "Arn")
}

/// `PUT /<bucket>` — Amazon S3's own `CreateBucket`, in the region this suite signs for.
async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let (status, answered) = send(
        router,
        "s3",
        "PUT",
        &format!("/{bucket}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup: CreateBucket({bucket:?}) must succeed, got {status}: {}",
        String::from_utf8_lossy(&answered)
    );
}

/// `PUT /<bucket>?policy` — Amazon S3's own `PutBucketPolicy`, whose write carries no body.
async fn given_bucket_policy(router: &MultiServiceRouter, bucket: &str, document: &Value) {
    let (status, answered) = send(
        router,
        "s3",
        "PUT",
        &format!("/{bucket}?policy"),
        &[("content-type", "application/json")],
        document.to_string().into_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: PutBucketPolicy({bucket:?}) must attach {document}, got {status}: {}",
        String::from_utf8_lossy(&answered)
    );
}

/// A bucket policy with one statement naming `principal`.
fn bucket_policy(effect: &str, principal: &str, action: &str, resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": { "AWS": principal },
            "Action": action,
            "Resource": resource,
        }],
    })
}

/// A membership of a fresh collaboration, both created through CLEAN ROOMS in this suite's
/// region. Answers the membership identifier the configuration is assigned to.
async fn given_membership(router: &MultiServiceRouter, name: &str) -> String {
    let created = json_call(
        router,
        "cleanrooms",
        "POST",
        "/collaborations",
        Some(json!({
            "name": name,
            "creatorDisplayName": "creator",
            "creatorMemberAbilities": ["CAN_QUERY"],
            "members": [],
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup {name:?}: CreateCollaboration must persist a collaboration, got {}: {:?}",
        created.status, created.body
    );
    let collaboration = created.body["collaboration"]["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup {name:?}: CreateCollaboration answered {:?}",
                created.body
            )
        })
        .to_string();

    let joined = json_call(
        router,
        "cleanrooms",
        "POST",
        "/memberships",
        Some(json!({
            "collaborationIdentifier": collaboration,
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        joined.status, 200,
        "setup {name:?}: CreateMembership must persist a membership, got {}: {:?}",
        joined.status, joined.body
    );
    joined.body["membership"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: CreateMembership answered {:?}", joined.body))
        .to_string()
}

/// One `MLOutputConfiguration`: `roleArn` is required, `destination` optional, and a
/// destination carries one `S3ConfigMap` whose `s3Uri` matches `^s3://.+$`
/// (`smithy_query(query="shape", shape="MLOutputConfiguration,Destination,S3ConfigMap")`).
fn output_location(role_arn: &str, s3_uri: Option<&str>) -> Value {
    match s3_uri {
        Some(uri) => json!({
            "roleArn": role_arn,
            "destination": { "s3Destination": { "s3Uri": uri } },
        }),
        None => json!({ "roleArn": role_arn }),
    }
}

/// `PUT /memberships/<membership>/ml-configurations`.
async fn put_configuration(
    router: &MultiServiceRouter,
    membership: &str,
    location: Value,
) -> Answer {
    json_call(
        router,
        "cleanrooms-ml",
        "PUT",
        &format!("/memberships/{membership}/ml-configurations"),
        Some(json!({ "defaultOutputLocation": location })),
    )
    .await
}

/// `GET /memberships/<membership>/ml-configurations`.
async fn get_configuration(router: &MultiServiceRouter, membership: &str) -> Answer {
    json_call(
        router,
        "cleanrooms-ml",
        "GET",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

/// The sentence a role that may not write the location is refused with, spelled out here rather
/// than imported so a changed template fails this suite.
fn write_denied(role_arn: &str, s3_uri: &str) -> String {
    format!("Role {role_arn} does not have write access to S3 URI {s3_uri}.")
}

/// Assert the read reports no configuration for `membership`: a refused assignment persists
/// nothing, so `GetMLConfiguration` resolves nothing for it.
async fn assert_nothing_persisted(router: &MultiServiceRouter, case: &str, membership: &str) {
    let reported = get_configuration(router, membership).await;
    assert_eq!(
        (reported.status, reported.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: a refused assignment must persist nothing, got {}: {:?}",
        reported.status,
        reported.body
    );
}

/// One row: which permission each side states, which destination the configuration names, and
/// whether the assignment is accepted.
struct Row {
    case: &'static str,
    /// Names this row's bucket and role, so rows cannot collide.
    name: &'static str,
    /// The path under the row's bucket the configuration points at; empty names the bucket root.
    prefix: &'static str,
    /// The inline policy in force on the row's role, rendered against the row's own bucket, or
    /// `None` for a role carrying no identity policy at all.
    identity: Option<fn(&str) -> String>,
    /// The policy the row's destination bucket carries, rendered against that bucket and the
    /// row's role ARN, or `None` for a bucket carrying no policy at all.
    bucket: Option<fn(&str, &str) -> Value>,
    /// Whether the assignment is accepted.
    accepted: bool,
}

/// Every object of `bucket`, as a policy names them.
fn objects_of(bucket: &str) -> String {
    format!("arn:aws:s3:::{bucket}/*")
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the write of every object under the destination prefix",
            name: "granted-prefix",
            prefix: "output/",
            identity: Some(|bucket| {
                identity_policy(
                    "Allow",
                    "s3:PutObject",
                    &format!("arn:aws:s3:::{bucket}/output/*"),
                )
            }),
            bucket: None,
            accepted: true,
        },
        Row {
            case: "every Amazon S3 action on every resource, against a deep path",
            name: "granted-wildcard",
            prefix: "deep/path/under/it",
            identity: Some(|_bucket| identity_policy("Allow", "s3:*", "*")),
            bucket: None,
            accepted: true,
        },
        Row {
            case: "the write of every object of the bucket, against the bucket root",
            name: "granted-root",
            prefix: "",
            identity: Some(|bucket| identity_policy("Allow", "s3:PutObject", &objects_of(bucket))),
            bucket: None,
            accepted: true,
        },
        Row {
            case: "no identity policy at all and a bucket carrying no policy",
            name: "stated-nowhere",
            prefix: "denied/",
            identity: None,
            bucket: None,
            accepted: false,
        },
        Row {
            case: "the write of another bucket's objects",
            name: "granted-elsewhere",
            prefix: "elsewhere/",
            identity: Some(|_bucket| {
                identity_policy(
                    "Allow",
                    "s3:PutObject",
                    "arn:aws:s3:::crml-mlcfg-somewhere-else/*",
                )
            }),
            bucket: None,
            accepted: false,
        },
        Row {
            case: "an Amazon S3 action that is not the write",
            name: "granted-read-only",
            prefix: "read-only/",
            identity: Some(|bucket| identity_policy("Allow", "s3:GetObject", &objects_of(bucket))),
            bucket: None,
            accepted: false,
        },
        Row {
            case: "the write denied beside a wildcard allow",
            name: "denied-explicitly",
            prefix: "under-deny/",
            identity: Some(|bucket| {
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        { "Effect": "Allow", "Action": "s3:*", "Resource": "*" },
                        {
                            "Effect": "Deny",
                            "Action": "s3:PutObject",
                            "Resource": format!("arn:aws:s3:::{bucket}/under-deny/*"),
                        },
                    ],
                })
                .to_string()
            }),
            bucket: None,
            accepted: false,
        },
        Row {
            case: "a bucket policy granting a role whose own documents state nothing",
            name: "granted-by-bucket",
            prefix: "by-bucket-policy/",
            identity: None,
            bucket: Some(|bucket, role_arn| {
                bucket_policy("Allow", role_arn, "s3:PutObject", &objects_of(bucket))
            }),
            accepted: true,
        },
        Row {
            case: "a bucket policy denying the write the role's own documents allow",
            name: "denied-by-bucket",
            prefix: "refused-by-bucket/",
            identity: Some(|_bucket| identity_policy("Allow", "s3:*", "*")),
            bucket: Some(|bucket, role_arn| {
                bucket_policy("Deny", role_arn, "s3:PutObject", &objects_of(bucket))
            }),
            accepted: false,
        },
    ]
}

/// An assignment is accepted only where the permissions in force on the configuration's service
/// access role admit the write of the destination it names, and is otherwise refused
/// `AccessDeniedException` (403) naming that role and that location — persisting nothing.
#[tokio::test]
async fn an_ml_configuration_is_assigned_only_where_its_role_may_write_the_destination() {
    let router = emulator();

    for row in rows() {
        let bucket = format!("crml-mlcfg-{}", row.name);
        let role_arn = given_role(
            &router,
            &format!("crml-mlcfg-{}", row.name),
            row.identity.map(|render| render(&bucket)).as_deref(),
        )
        .await;
        given_bucket(&router, &bucket).await;
        if let Some(render) = row.bucket {
            given_bucket_policy(&router, &bucket, &render(&bucket, &role_arn)).await;
        }
        let s3_uri = format!("s3://{bucket}/{}", row.prefix);
        let membership = given_membership(&router, row.name).await;
        let location = output_location(&role_arn, Some(&s3_uri));

        let assigned = put_configuration(&router, &membership, location.clone()).await;
        if row.accepted {
            assert_eq!(
                assigned.status, 200,
                "case {:?}: a role that may write {s3_uri:?} must be accepted, got {}: {:?}",
                row.case, assigned.status, assigned.body
            );
            let reported = get_configuration(&router, &membership).await;
            assert_eq!(
                reported.status, 200,
                "case {:?}: the accepted configuration must be reported, got {}: {:?}",
                row.case, reported.status, reported.body
            );
            assert_eq!(
                reported.at("defaultOutputLocation"),
                location,
                "case {:?}: expected the assigned location {location:?}, got {:?}",
                row.case,
                reported.at("defaultOutputLocation")
            );
        } else {
            assert_eq!(
                (assigned.status, assigned.error_code().as_str()),
                (403, "AccessDeniedException"),
                "case {:?}: a role that may not write {s3_uri:?} must be refused, got {}: {:?}",
                row.case,
                assigned.status,
                assigned.body
            );
            let expected = write_denied(&role_arn, &s3_uri);
            assert_eq!(
                assigned.message(),
                expected,
                "case {:?}: expected {expected:?}, got {:?}",
                row.case,
                assigned.message()
            );
            assert_nothing_persisted(&router, row.case, &membership).await;
        }
    }
}

/// What the account's records do not ANSWER refuses nothing: a configuration naming no
/// destination asks for no write at all, and one naming a role this account's IAM holds nothing
/// under says nothing about that role's permissions — such a service access role is routinely
/// provisioned out of band — so both are accepted and round-trip through the read.
///
/// The rows differ along which half is unanswerable and along the form of the value: a
/// destination-less configuration under a role with no write grant, a role ARN naming no role,
/// one naming a role under a path, and one naming a role whose name is a prefix of a held one.
#[tokio::test]
async fn an_unanswerable_output_location_is_assigned_rather_than_refused() {
    let router = emulator();

    // A role this account's IAM DOES hold, carrying no grant of the write, so a row that names
    // it tests the destination-less case rather than the absent-role one.
    let held = given_role(&router, "crml-mlcfg-no-grant", None).await;

    for (case, role_arn, s3_uri) in [
        (
            "a configuration naming no destination at all",
            held.clone(),
            None,
        ),
        (
            "a role nothing was created under",
            format!("arn:aws:iam::{ACCOUNT}:role/crml-mlcfg-does-not-exist"),
            Some("s3://crml-mlcfg-unheld-role/output/"),
        ),
        (
            "a role under a path IAM holds nothing under",
            format!("arn:aws:iam::{ACCOUNT}:role/service-role/crml-mlcfg-does-not-exist"),
            Some("s3://crml-mlcfg-unheld-path/output/"),
        ),
        (
            "a role name that is a prefix of one this account holds",
            format!("arn:aws:iam::{ACCOUNT}:role/crml-mlcfg-no-gra"),
            Some("s3://crml-mlcfg-prefix-role/output/"),
        ),
    ] {
        let membership = given_membership(&router, case).await;
        let location = output_location(&role_arn, s3_uri);

        let assigned = put_configuration(&router, &membership, location.clone()).await;
        assert_eq!(
            assigned.status, 200,
            "case {case:?}: nothing establishes that this location cannot be written, so the \
             assignment must be accepted, got {}: {:?}",
            assigned.status, assigned.body
        );
        let reported = get_configuration(&router, &membership).await;
        assert_eq!(
            reported.at("defaultOutputLocation"),
            location,
            "case {case:?}: expected the assigned location {location:?}, got {:?}",
            reported.at("defaultOutputLocation")
        );
    }
}

/// A refused assignment changes nothing the membership already held: the configuration a
/// previous, permitted assignment stored is still what the read reports, so the refusal is
/// taken before anything is written.
#[tokio::test]
async fn a_refused_assignment_leaves_the_configuration_in_force_untouched() {
    let router = emulator();

    let bucket = "crml-mlcfg-replacement";
    let writer = given_role(
        &router,
        "crml-mlcfg-replacement-writer",
        Some(&identity_policy(
            "Allow",
            "s3:PutObject",
            &objects_of(bucket),
        )),
    )
    .await;
    let silent = given_role(&router, "crml-mlcfg-replacement-silent", None).await;
    given_bucket(&router, bucket).await;
    let membership = given_membership(&router, "replacement").await;

    let in_force = output_location(&writer, Some(&format!("s3://{bucket}/in-force/")));
    let assigned = put_configuration(&router, &membership, in_force.clone()).await;
    assert_eq!(
        assigned.status, 200,
        "the permitted assignment must be accepted, got {}: {:?}",
        assigned.status, assigned.body
    );

    let refused_uri = format!("s3://{bucket}/refused/");
    let refused = put_configuration(
        &router,
        &membership,
        output_location(&silent, Some(&refused_uri)),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (403, "AccessDeniedException"),
        "a replacement the role may not write must be refused, got {}: {:?}",
        refused.status,
        refused.body
    );
    let expected = write_denied(&silent, &refused_uri);
    assert_eq!(
        refused.message(),
        expected,
        "expected {expected:?}, got {:?}",
        refused.message()
    );

    let reported = get_configuration(&router, &membership).await;
    assert_eq!(
        reported.status, 200,
        "the configuration in force must still be reported, got {}: {:?}",
        reported.status, reported.body
    );
    assert_eq!(
        reported.at("defaultOutputLocation"),
        in_force,
        "a refused replacement must leave {in_force:?} in force, got {:?}",
        reported.at("defaultOutputLocation")
    );
}
