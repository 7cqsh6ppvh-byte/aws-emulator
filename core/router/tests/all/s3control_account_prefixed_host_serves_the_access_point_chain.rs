// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS an S3 Control call is made at, and the access-point chain a client drives
//! through it.
//!
//! # The rule under test, first half: the address
//!
//! **Every operation of S3 Control carries the modelled endpoint host prefix `{AccountId}.`
//! and binds `AccountId` as both `@httpHeader("x-amz-account-id")` and `@hostLabel`
//! (`@pattern ^\d{12}$`), so a client addresses `<12-digit account id>.<whatever endpoint
//! authority it resolved>` — and a request addressed that way is served by the same handlers,
//! with the same answers, as one addressed to the bare authority.**
//!
//! `smithy_query(query="operation", operation="CreateAccessPoint")` carries that binding:
//! `endpoint.hostPrefix` is `{AccountId}.`, `AccountId` is `@required`, `hostLabel` and
//! `httpHeader: x-amz-account-id`. An AWS SDK applies that prefix UNCONDITIONALLY — to the
//! public `s3-control.<region>.amazonaws.com` endpoint and to an endpoint it was configured
//! with alike — so the authority a client of this emulator dials carries the account ahead of
//! it, and nothing about the request behind the host changes.
//!
//! The rows span what that generalises over: the authority the prefix sits ahead of (a
//! loopback address with and without the port, the public endpoint, and a named host), both
//! the reads and the writes of the chain, and the bare authority as the control every prefixed
//! answer is compared against — byte for byte, for the reads of ONE access point.
//!
//! # The rule under test, second half: what that address carries
//!
//! **An access point is a named data path onto one bucket, with a policy of its own that is
//! evaluated in addition to the bucket's, so a read made THROUGH the access point is served
//! when at least one of the three documents in force on that path — the caller's
//! identity-based documents, the bucket's policy and the access point's own — allows the
//! action over a resource the request addresses, and none of them explicitly denies it;
//! otherwise it is refused HTTP 403 `AccessDenied`, naming the access point's own resource
//! `<access-point-arn>/object/<key>`.**
//!
//! "Access points are named network endpoints that are attached to buckets that you can use to
//! perform S3 object operations", and "access point policies … are evaluated in addition to
//! the bucket policy" (Amazon S3 User Guide, *Managing data access with Amazon S3 access
//! points*); a bucket policy conditioned on `s3:DataAccessPointAccount` is how a bucket
//! delegates access control to its access points (*Access point policy examples*); "an
//! explicit deny in any policy overrides any allows" and a request no document allows is
//! refused (IAM User Guide, *Policy evaluation logic*).
//!
//! The second table's rows differ along WHERE the allow lives and where a deny lives — the
//! session's own identity policy, the access point's policy, a delegating bucket policy, both
//! resource documents, a deny in the bucket's policy under an access-point allow, a deny in
//! the access point's policy under an identity allow, and no grant anywhere — and every S3
//! Control call it makes is addressed at the account-prefixed authority, which is the address
//! an SDK builds.
//!
//! # Why the suite lives here
//!
//! Four crates have to agree: S3 Control creates the access point and holds its policy, S3
//! resolves the access point's address and takes the decision, IAM holds the role the session
//! is of, and STS mints the session the reads are signed as. The S3 Control crate's own
//! `account_authorization` suite pins which ACCOUNT a prefixed request names; the S3 crate's
//! `access_point_data_plane` suite pins the decision over the address forms and the policy
//! shapes; what only this suite reaches is the whole chain driven at the prefixed address
//! through both services' own APIs.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request here is signed for and every ARN below carries.
const REGION: &str = "us-east-1";

/// The account this emulator serves: the one the host prefix and the `x-amz-account-id`
/// header carry, and the one every ARN below names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The access-key id standing for the account's own published credential, which creates every
/// resource and writes every fixture: no identity-based document bounds it.
const ACCOUNT_KEY: &str = "AKIDEMULATOR";

/// `iam`'s and `sts`' own awsQuery API versions, the `Version` each setup call carries.
const IAM_API_VERSION: &str = "2010-05-08";
const STS_API_VERSION: &str = "2011-06-15";

/// The XML namespace S3 Control's model declares.
const S3CONTROL_XMLNS: &str = "http://awss3control.amazonaws.com/doc/2018-08-20/";

/// The port a client of this emulator dials, which an authority it was configured with
/// carries and which the modelled host prefix sits ahead of.
const PORT: u16 = 9297;

/// The IAM action a read of an object's current version is authorized under.
const GET_OBJECT: &str = "s3:GetObject";

/// The code and status S3 answers an authorization refusal with (Amazon S3 "Error responses":
/// `AccessDenied`, HTTP 403).
const ACCESS_DENIED: &str = "AccessDenied";
const ACCESS_DENIED_STATUS: u16 = 403;

/// The reason clause IAM publishes for a request a resource-based document explicitly denies.
const RESOURCE_DENY: &str = "with an explicit deny in a resource-based policy";

/// The condition key a bucket policy delegating access control to its access points is
/// written over (Amazon S3 User Guide, *Access point policy examples*).
const DATA_ACCESS_POINT_ACCOUNT: &str = "s3:DataAccessPointAccount";

/// The bytes every fixture object holds, and the key it is held under.
const BODY: &[u8] = b"the object behind the access point";
const KEY: &str = "reports/quarter.csv";

/// The four services that have to agree, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Nothing here signs: the `Authorization` header carries only the credential scope, which
    // is where a service reads the Region and the caller's access key id.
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
    router.register_service(
        service_com_amazonaws_s3control_awss3controlservicev20180820::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and whose
/// credential is `access_key_id` — the key a service reads the caller's identity from. S3 and
/// S3 Control share the signing name `s3`, so the PATH is what tells them apart.
fn authorization(access_key_id: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One answer: the status and the body as text.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// The refusal's error code, or the empty string for an answer carrying none.
    fn code(&self) -> String {
        opt_element(&self.body, "Code").unwrap_or_default()
    }

    /// The refusal's sentence, with the serializer's XML escaping undone — the resource it
    /// names travels in quotes, which the wire carries as `&quot;`.
    fn message(&self) -> String {
        self.text("Message")
    }

    /// The text of the first `<name>` element, with the escaping undone — a policy document's
    /// quotes travel as `&quot;` too.
    fn text(&self, name: &str) -> String {
        elements(&self.body, name).into_iter().next().unwrap_or_default()
    }
}

/// One request to `authority`, signed with `access_key_id`, carrying `headers` beside the
/// credential scope.
async fn dispatch(
    router: &MultiServiceRouter,
    access_key_id: &str,
    authority: &str,
    method: &str,
    path: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> Answer {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{authority}{path}"))
        .header("host", authority)
        .header("authorization", authorization(access_key_id, "s3"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).into_owned(),
    }
}

/// One S3 Control call to `authority`, as an SDK sends it: the account in the
/// `x-amz-account-id` header the model binds `AccountId` to, and — where `authority` carries
/// it — in the modelled host prefix ahead of the endpoint.
async fn s3control(
    router: &MultiServiceRouter,
    authority: &str,
    method: &str,
    path: &str,
    body: &[u8],
) -> Answer {
    dispatch(
        router,
        ACCOUNT_KEY,
        authority,
        method,
        path,
        body,
        &[("x-amz-account-id", ACCOUNT)],
    )
    .await
}

/// One S3 request to `authority`, signed with `access_key_id`.
async fn s3(
    router: &MultiServiceRouter,
    access_key_id: &str,
    authority: &str,
    method: &str,
    path: &str,
    body: &[u8],
) -> Answer {
    dispatch(router, access_key_id, authority, method, path, body, &[]).await
}

/// The Region's path-style S3 endpoint, whose own host names no bucket.
fn path_style_host() -> String {
    format!("s3.{REGION}.amazonaws.com")
}

/// One awsQuery call to IAM or STS, as the account's own credential; the setup calls must all
/// succeed, so the body is answered and the status asserted here.
async fn query(router: &MultiServiceRouter, signing_name: &str, body: String) -> String {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(ACCOUNT_KEY, signing_name))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "setup: the {signing_name} call must succeed, got {status} with {answered}"
    );
    answered
}

/// Create `bucket` and store the one fixture both tables read, as the account.
async fn bucket_holding_the_fixture(router: &MultiServiceRouter, bucket: &str) {
    let created = s3(
        router,
        ACCOUNT_KEY,
        &path_style_host(),
        "PUT",
        &format!("/{bucket}"),
        b"",
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateBucket({bucket:?}) must succeed, got {} with {}",
        created.status, created.body
    );
    let written = s3(
        router,
        ACCOUNT_KEY,
        &path_style_host(),
        "PUT",
        &format!("/{bucket}/{KEY}"),
        BODY,
    )
    .await;
    assert_eq!(
        written.status, 200,
        "setup: PutObject({KEY:?}) must succeed, got {} with {}",
        written.status, written.body
    );
}

/// `PUT /v20180820/accesspoint/<name>` at `authority` — S3 Control's `CreateAccessPoint`.
async fn create_access_point(
    router: &MultiServiceRouter,
    authority: &str,
    name: &str,
    bucket: &str,
) -> Answer {
    s3control(
        router,
        authority,
        "PUT",
        &format!("/v20180820/accesspoint/{name}"),
        format!(
            "<CreateAccessPointRequest xmlns=\"{S3CONTROL_XMLNS}\">\
             <Bucket>{bucket}</Bucket></CreateAccessPointRequest>"
        )
        .as_bytes(),
    )
    .await
}

/// `GET /v20180820/accesspoint/<name>` at `authority` — S3 Control's `GetAccessPoint`.
async fn get_access_point(router: &MultiServiceRouter, authority: &str, name: &str) -> Answer {
    s3control(
        router,
        authority,
        "GET",
        &format!("/v20180820/accesspoint/{name}"),
        b"",
    )
    .await
}

/// `PUT /v20180820/accesspoint/<name>/policy` at `authority` — S3 Control's
/// `PutAccessPointPolicy`.
async fn put_access_point_policy(
    router: &MultiServiceRouter,
    authority: &str,
    name: &str,
    document: &str,
) -> Answer {
    s3control(
        router,
        authority,
        "PUT",
        &format!("/v20180820/accesspoint/{name}/policy"),
        format!(
            "<PutAccessPointPolicyRequest xmlns=\"{S3CONTROL_XMLNS}\">\
             <Policy>{}</Policy></PutAccessPointPolicyRequest>",
            crate::query_wire::xml_escape(document)
        )
        .as_bytes(),
    )
    .await
}

/// `GET /v20180820/accesspoint/<name>/policy` at `authority` — S3 Control's
/// `GetAccessPointPolicy`.
async fn get_access_point_policy(
    router: &MultiServiceRouter,
    authority: &str,
    name: &str,
) -> Answer {
    s3control(
        router,
        authority,
        "GET",
        &format!("/v20180820/accesspoint/{name}/policy"),
        b"",
    )
    .await
}

/// `PUT /<bucket>?policy` as the account — S3's `PutBucketPolicy`.
async fn put_bucket_policy(router: &MultiServiceRouter, bucket: &str, document: &str) {
    let stored = s3(
        router,
        ACCOUNT_KEY,
        &path_style_host(),
        "PUT",
        &format!("/{bucket}?policy"),
        document.as_bytes(),
    )
    .await;
    assert_eq!(
        stored.status, 204,
        "setup: PutBucketPolicy({bucket:?}) must succeed, got {} with {}",
        stored.status, stored.body
    );
}

/// The ARN an access point named `name` is minted under in this emulator's account and Region.
fn access_point_arn(name: &str) -> String {
    format!("arn:aws:s3:{REGION}:{ACCOUNT}:accesspoint/{name}")
}

/// The resource an access point policy names one of its objects by:
/// `<access-point-arn>/object/<key>` (Amazon S3 User Guide, *Access point policy examples*).
fn access_point_object(name: &str, key: &str) -> String {
    format!("{}/object/{key}", access_point_arn(name))
}

/// A policy document carrying exactly `statements`.
fn document(statements: Vec<Value>) -> String {
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// One role session a row reads as.
struct Session {
    /// The access key id the read is signed with, which is where this emulator reads WHO is
    /// calling.
    access_key_id: String,
    /// The assumed-role session ARN STS reports for it, which a refusal names.
    arn: String,
    /// The ARN of the role the session is of — the principal an access point policy names.
    role_arn: String,
}

/// Hold a role named `role`, give it `policy` as its inline document when a row asks for one,
/// assume it, and answer the session that mint produced.
async fn assumed_role(
    router: &MultiServiceRouter,
    role: &str,
    policy: Option<String>,
) -> Session {
    let role_arn = format!("arn:aws:iam::{ACCOUNT}:role/{role}");
    let trust = document(vec![json!({
        "Effect": "Allow",
        "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
        "Action": "sts:AssumeRole",
    })]);
    query(
        router,
        "iam",
        format!(
            "Action=CreateRole&Version={IAM_API_VERSION}&RoleName={role}\
             &AssumeRolePolicyDocument={}",
            form_encode(&trust)
        ),
    )
    .await;
    if let Some(policy) = &policy {
        query(
            router,
            "iam",
            format!(
                "Action=PutRolePolicy&Version={IAM_API_VERSION}&RoleName={role}\
                 &PolicyName=inline&PolicyDocument={}",
                form_encode(policy)
            ),
        )
        .await;
    }
    let assumed = query(
        router,
        "sts",
        format!(
            "Action=AssumeRole&Version={STS_API_VERSION}&RoleArn={}&RoleSessionName={role}",
            form_encode(&role_arn)
        ),
    )
    .await;
    Session {
        access_key_id: element(&assumed, "AccessKeyId"),
        arn: element(&assumed, "Arn"),
        role_arn,
    }
}

/// Read `KEY` through the access point named `name`, signed as `session` — addressed at the
/// access point's own endpoint host, which is what an AWS SDK rewrites an access point ARN
/// into.
async fn read_through_access_point(
    router: &MultiServiceRouter,
    session: &Session,
    name: &str,
) -> Answer {
    let host = format!("{name}-{ACCOUNT}.s3-accesspoint.{REGION}.amazonaws.com");
    s3(
        router,
        &session.access_key_id,
        &host,
        "GET",
        &format!("/{KEY}"),
        b"",
    )
    .await
}

/// The sentence S3 refuses a read with: who was refused, the action, the resource the decision
/// was taken over, and the clause naming what decided it. Written out here rather than taken
/// from the service's own helper so the wording has something to be wrong about.
fn denial_message(principal: &str, resource: &str, reason: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {GET_OBJECT} on resource: \
         \"{resource}\" {reason}"
    )
}

/// The clause IAM publishes for a request no document in force grants.
fn no_grant() -> String {
    format!("because no identity-based policy allows the {GET_OBJECT} action")
}

/// One ADDRESS a client of this emulator reaches S3 Control at: the case, the authority, and
/// the slug the row's own resources are named with so no row reads what another left behind.
struct Addressing {
    case: &'static str,
    slug: &'static str,
    authority: String,
}

/// Every authority an SDK pointed at this emulator sends an S3 Control call to: the bare one
/// it was configured with (the control), and the modelled `{AccountId}.` prefix ahead of a
/// loopback address with and without the port, ahead of the public endpoint, and ahead of a
/// named host — a client prepends the prefix to WHATEVER endpoint authority it resolved.
fn addressings() -> Vec<Addressing> {
    vec![
        Addressing {
            case: "the bare authority the client was configured with",
            slug: "bare",
            authority: format!("127.0.0.1:{PORT}"),
        },
        Addressing {
            case: "the account prefix ahead of a loopback authority with its port",
            slug: "prefixed-loopback-port",
            authority: format!("{ACCOUNT}.127.0.0.1:{PORT}"),
        },
        Addressing {
            case: "the account prefix ahead of a loopback authority",
            slug: "prefixed-loopback",
            authority: format!("{ACCOUNT}.127.0.0.1"),
        },
        Addressing {
            case: "the account prefix ahead of the public endpoint",
            slug: "prefixed-public",
            authority: format!("{ACCOUNT}.s3-control.{REGION}.amazonaws.com"),
        },
        Addressing {
            case: "the account prefix ahead of a named host",
            slug: "prefixed-named",
            authority: format!("{ACCOUNT}.emulator.test:{PORT}"),
        },
    ]
}

/// The authority an SDK builds against an endpoint this emulator is reached on: the account
/// ahead of the loopback address and port, which is the second table's address.
fn prefixed_authority() -> String {
    format!("{ACCOUNT}.127.0.0.1:{PORT}")
}

/// Rule, first half: every authority the modelled host prefix sits ahead of is served, and
/// the reads of one access point answer the SAME body at every one of them.
#[tokio::test]
async fn the_modelled_account_host_prefix_is_served_at_every_authority_a_client_resolves() {
    let router = build_router();
    let bucket = "front-door-shared-bucket";
    bucket_holding_the_fixture(&router, bucket).await;

    // One access point, created and governed through the BARE authority, whose reads every
    // prefixed authority must answer identically.
    let shared = "front-door-shared";
    let created = create_access_point(&router, &format!("127.0.0.1:{PORT}"), shared, bucket).await;
    assert_eq!(
        created.status, 200,
        "setup: CreateAccessPoint({shared:?}) must succeed, got {} with {}",
        created.status, created.body
    );
    let shared_policy = document(vec![json!({
        "Effect": "Allow",
        "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
        "Action": GET_OBJECT,
        "Resource": access_point_object(shared, "*"),
    })]);
    let stored = put_access_point_policy(
        &router,
        &format!("127.0.0.1:{PORT}"),
        shared,
        &shared_policy,
    )
    .await;
    assert_eq!(
        stored.status, 204,
        "setup: PutAccessPointPolicy({shared:?}) must succeed, got {} with {}",
        stored.status, stored.body
    );
    let control_read = get_access_point(&router, &format!("127.0.0.1:{PORT}"), shared).await;
    let control_policy = get_access_point_policy(&router, &format!("127.0.0.1:{PORT}"), shared).await;

    for addressing in addressings() {
        let case = addressing.case;

        // The READS of the shared access point: the same status and the same body, whichever
        // authority the prefix sits ahead of.
        let read = get_access_point(&router, &addressing.authority, shared).await;
        assert_eq!(
            (read.status, read.body.as_str()),
            (control_read.status, control_read.body.as_str()),
            "case {case:?}: GetAccessPoint must answer exactly what the bare authority \
             answers, got {} with {}",
            read.status,
            read.body
        );
        let policy = get_access_point_policy(&router, &addressing.authority, shared).await;
        assert_eq!(
            (policy.status, policy.body.as_str()),
            (control_policy.status, control_policy.body.as_str()),
            "case {case:?}: GetAccessPointPolicy must answer exactly what the bare authority \
             answers, got {} with {}",
            policy.status,
            policy.body
        );

        // And the WRITES: an access point of this row's own, created and governed at this
        // authority, then read back through it.
        let name = format!("front-door-{}", addressing.slug);
        let created = create_access_point(&router, &addressing.authority, &name, bucket).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateAccessPoint must be served 200, got {} with {}",
            created.status, created.body
        );
        assert_eq!(
            created.text("AccessPointArn"),
            access_point_arn(&name),
            "case {case:?}: CreateAccessPoint must answer the access point's own ARN, got {}",
            created.body
        );
        assert!(
            !created.text("Alias").is_empty(),
            "case {case:?}: CreateAccessPoint must answer the access point's Alias, got {}",
            created.body
        );
        let row_policy = document(vec![json!({
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT}:root")},
            "Action": GET_OBJECT,
            "Resource": access_point_object(&name, "*"),
        })]);
        let stored = put_access_point_policy(&router, &addressing.authority, &name, &row_policy).await;
        assert_eq!(
            stored.status, 204,
            "case {case:?}: PutAccessPointPolicy must be served 204, got {} with {}",
            stored.status, stored.body
        );
        let read_back = get_access_point(&router, &addressing.authority, &name).await;
        assert_eq!(
            (read_back.status, read_back.text("Bucket").as_str()),
            (200, bucket),
            "case {case:?}: GetAccessPoint must report the access point this row created over \
             {bucket:?}, got {} with {}",
            read_back.status,
            read_back.body
        );
        let policy_back = get_access_point_policy(&router, &addressing.authority, &name).await;
        assert_eq!(
            (policy_back.status, policy_back.text("Policy").as_str()),
            (200, row_policy.as_str()),
            "case {case:?}: GetAccessPointPolicy must report the document this row put, got {} \
             with {}",
            policy_back.status,
            policy_back.body
        );
    }
}

/// Where the grant a row installs lives, and what the read through the access point then is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Some document in force allows the read and none denies it.
    Served,
    /// No document in force allows it.
    RefusedWithNoGrant,
    /// A resource-based document explicitly denies it.
    RefusedByAnExplicitDeny,
}

/// One combination of the three documents in force on a read through an access point: which of
/// them the row installs, and what the read is then answered with.
struct Combination {
    case: &'static str,
    /// The slug this row's bucket, access point and role are named with, so no row depends on
    /// what another left behind.
    slug: &'static str,
    /// The session's own inline identity document, built over the row's access point name.
    identity: Option<fn(&str, &str) -> String>,
    /// The bucket's own policy, built over the row's bucket name and access point name.
    bucket: Option<fn(&str, &str) -> String>,
    /// The access point's own policy, built over the row's access point name and the ARN of
    /// the role the session is of.
    access_point: Option<fn(&str, &str) -> String>,
    outcome: Outcome,
}

/// An identity document granting the read over both resources it addresses — the bucket's own
/// and the access point's — which is what an IAM policy for using an access point grants.
fn identity_grant(bucket: &str, name: &str) -> String {
    document(vec![json!({
        "Effect": "Allow",
        "Action": GET_OBJECT,
        "Resource": [
            format!("arn:aws:s3:::{bucket}/*"),
            access_point_object(name, "*"),
        ],
    })])
}

/// A bucket policy DELEGATING access control to the account's access points: the condition is
/// answered only by a request that really came through one.
fn bucket_delegates_to_its_access_points(bucket: &str, _name: &str) -> String {
    document(vec![json!({
        "Effect": "Allow",
        "Principal": {"AWS": "*"},
        "Action": "*",
        "Resource": [
            format!("arn:aws:s3:::{bucket}"),
            format!("arn:aws:s3:::{bucket}/*"),
        ],
        "Condition": {"StringEquals": {DATA_ACCESS_POINT_ACCOUNT: ACCOUNT}},
    })])
}

/// A bucket policy explicitly DENYING the read of every object of the bucket.
fn bucket_denies_the_read(bucket: &str, _name: &str) -> String {
    document(vec![json!({
        "Effect": "Deny",
        "Principal": "*",
        "Action": GET_OBJECT,
        "Resource": format!("arn:aws:s3:::{bucket}/*"),
    })])
}

/// The access point's own policy granting the read to the role the session is of.
fn access_point_grants_the_role(name: &str, role_arn: &str) -> String {
    document(vec![json!({
        "Effect": "Allow",
        "Principal": {"AWS": role_arn},
        "Action": GET_OBJECT,
        "Resource": access_point_object(name, "*"),
    })])
}

/// The access point's own policy explicitly DENYING the read through it.
fn access_point_denies_the_read(name: &str, _role_arn: &str) -> String {
    document(vec![json!({
        "Effect": "Deny",
        "Principal": "*",
        "Action": GET_OBJECT,
        "Resource": access_point_object(name, "*"),
    })])
}

/// The combinations the rule is run over: where the allow lives, where a deny lives, and the
/// one row with no grant at all.
fn combinations() -> Vec<Combination> {
    vec![
        Combination {
            case: "the session's own identity document is the only grant",
            slug: "identity-only",
            identity: Some(identity_grant),
            bucket: None,
            access_point: None,
            outcome: Outcome::Served,
        },
        Combination {
            case: "the access point's own policy is the only grant",
            slug: "access-point-only",
            identity: None,
            bucket: None,
            access_point: Some(access_point_grants_the_role),
            outcome: Outcome::Served,
        },
        Combination {
            case: "a bucket policy delegating to its access points is the only grant",
            slug: "delegating-bucket",
            identity: None,
            bucket: Some(bucket_delegates_to_its_access_points),
            access_point: None,
            outcome: Outcome::Served,
        },
        Combination {
            case: "the access point's policy and the bucket's policy both allow it",
            slug: "both-resource-grants",
            identity: None,
            bucket: Some(bucket_delegates_to_its_access_points),
            access_point: Some(access_point_grants_the_role),
            outcome: Outcome::Served,
        },
        Combination {
            case: "no document in force allows it",
            slug: "no-grant",
            identity: None,
            bucket: None,
            access_point: None,
            outcome: Outcome::RefusedWithNoGrant,
        },
        Combination {
            case: "the access point's policy allows it and the bucket's policy denies it",
            slug: "bucket-deny",
            identity: None,
            bucket: Some(bucket_denies_the_read),
            access_point: Some(access_point_grants_the_role),
            outcome: Outcome::RefusedByAnExplicitDeny,
        },
        Combination {
            case: "the session's identity document allows it and the access point's policy \
                   denies it",
            slug: "access-point-deny",
            identity: Some(identity_grant),
            bucket: None,
            access_point: Some(access_point_denies_the_read),
            outcome: Outcome::RefusedByAnExplicitDeny,
        },
    ]
}

/// Rule, both halves at once: an access point created and governed through S3 Control at the
/// account-prefixed authority an SDK builds, and the read a role session makes through it
/// decided by the three documents in force on that path.
#[tokio::test]
async fn allow_combinations_decide_a_role_sessions_read_through_a_prefixed_access_point() {
    let router = build_router();
    let authority = prefixed_authority();

    for row in combinations() {
        let case = row.case;
        let bucket = format!("apcombo-{}-bucket", row.slug);
        let name = format!("apcombo-{}", row.slug);
        let role = format!("apcombo-{}-role", row.slug);
        bucket_holding_the_fixture(&router, &bucket).await;

        // The whole control plane of the row, driven at the account-prefixed authority.
        let created = create_access_point(&router, &authority, &name, &bucket).await;
        assert_eq!(
            (created.status, created.text("AccessPointArn").as_str()),
            (200, access_point_arn(&name).as_str()),
            "case {case:?}: CreateAccessPoint at {authority} must answer the access point's \
             own ARN, got {} with {}",
            created.status,
            created.body
        );
        let session = assumed_role(
            &router,
            &role,
            row.identity.map(|build| build(&bucket, &name)),
        )
        .await;
        if let Some(build) = row.access_point {
            let document = build(&name, &session.role_arn);
            let stored = put_access_point_policy(&router, &authority, &name, &document).await;
            assert_eq!(
                stored.status, 204,
                "case {case:?}: PutAccessPointPolicy at {authority} must be served 204, got {} \
                 with {}",
                stored.status, stored.body
            );
            let read_back = get_access_point_policy(&router, &authority, &name).await;
            assert_eq!(
                (read_back.status, read_back.text("Policy").as_str()),
                (200, document.as_str()),
                "case {case:?}: GetAccessPointPolicy at {authority} must report the document \
                 that was put, got {} with {}",
                read_back.status,
                read_back.body
            );
        }
        if let Some(build) = row.bucket {
            put_bucket_policy(&router, &bucket, &build(&bucket, &name)).await;
        }

        // The read the row grades: made through the access point, as the session.
        let read = read_through_access_point(&router, &session, &name).await;
        match row.outcome {
            Outcome::Served => assert_eq!(
                (read.status, read.body.as_bytes()),
                (200, BODY),
                "case {case:?}: the read through the access point must serve the object's \
                 bytes, got {} with {}",
                read.status,
                read.body
            ),
            Outcome::RefusedWithNoGrant | Outcome::RefusedByAnExplicitDeny => {
                let reason = match row.outcome {
                    Outcome::RefusedByAnExplicitDeny => RESOURCE_DENY.to_string(),
                    _ => no_grant(),
                };
                assert_eq!(
                    (read.status, read.code().as_str()),
                    (ACCESS_DENIED_STATUS, ACCESS_DENIED),
                    "case {case:?}: the read through the access point must be refused \
                     {ACCESS_DENIED_STATUS} {ACCESS_DENIED}, got {} with {}",
                    read.status,
                    read.body
                );
                assert_eq!(
                    read.message(),
                    denial_message(&session.arn, &access_point_object(&name, KEY), &reason),
                    "case {case:?}: the refusal must name the session, the action, the access \
                     point's own resource and what decided it, got {}",
                    read.body
                );
                assert!(
                    !read.body.contains(&String::from_utf8_lossy(BODY).into_owned()),
                    "case {case:?}: a refused read must carry none of the object's bytes, got {}",
                    read.body
                );
            }
        }
    }
}
