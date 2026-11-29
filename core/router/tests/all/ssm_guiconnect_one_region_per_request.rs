// SPDX-License-Identifier: CC0-1.0

//! ONE request to SSM GUI Connect is read for ONE Region, by every gate it passes.
//!
//! The rule under test: the Region a request addresses is the one its SigV4 credential
//! scope names when that text could be the name of a Region — non-empty, no longer than the
//! 64 characters a Region name is modelled at, and carrying nothing outside the letters,
//! digits and hyphens a Region name is written with — and the emulator's default Region for
//! every other scope; and that ONE reading is what the caller's IAM decision, the
//! account-level just-in-time node access gate and the per-Region record a call reaches are
//! all taken with. The scope's region field is caller-controlled text that the SigV4 scope
//! parser only requires to be non-empty, so a request can present text no Region name
//! carries — and that text lands inside the resource ARN the IAM decision is taken against,
//! where a `*` would be matched LITERALLY (only a policy's own `*` is a wildcard), and in
//! the key the account's record is held under.
//!
//! Two consequences this suite pins, over a table of scope texts spanning what the rule
//! generalises over (IAM's two wildcard characters, a space, an underscore, an ARN field
//! separator, a dot, a name one character past the length bound — beside well-formed names
//! at both length bounds and in several Regions):
//!
//! * an identity-based `Deny` scoped to one Region's instances cannot be dodged by signing
//!   the same call for text that could not be a Region, and
//! * the enrollment gate and the stored record of such a call answer for the same Region the
//!   IAM decision did, so the call that is served writes the record a read of that Region
//!   reports.
//!
//! This is a CROSS-SERVICE rule and only a cross-service suite can pin it: the principal is
//! made with IAM's and STS's OWN operations over the same engine (`CreateUser` +
//! `PutUserPolicy` + `CreateAccessKey`), so the documents the decision reads are the ones
//! IAM wrote, and the account's just-in-time node access enrollment is created through
//! Systems Manager's own `CreateDocument`, so the Region the enrollment is filed under is
//! the one that service stored it in. It lives here rather than in the owning crate because
//! that crate still roots its integration tests at a hand-declared `tests/all.rs`, which a
//! fix may not edit; the router's `tests/all/` picks a new suite up automatically.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// SSM GUI Connect's SigV4 signing name, which is what routes a request to it and is also
/// the namespace its IAM actions are published under.
const SIGNING_NAME: &str = "ssm-guiconnect";

/// Systems Manager's signing name and awsJson1_1 target prefix: the service whose
/// access-request approval policy IS the account's just-in-time node access enrollment.
const SSM_SIGNING_NAME: &str = "ssm";
const SSM_TARGET_PREFIX: &str = "AmazonSSM";

/// IAM's signing name and awsQuery version, for the principal the decisions are taken about.
const IAM_SIGNING_NAME: &str = "iam";
const IAM_VERSION: &str = "2010-05-08";

/// The Region the emulator's own shared AWS config names, which is the Region a request
/// carrying no readable scope region is read for.
const DEFAULT_REGION: &str = "us-east-1";

/// A well-formed Region OTHER than the default, read exactly as it is written.
const ANOTHER_REGION: &str = "eu-west-3";

/// The operations this suite calls (`smithy_query(query="digest")`).
const UPDATE: &str = "UpdateConnectionRecordingPreferences";
const GET: &str = "GetConnectionRecordingPreferences";

/// The access-key id standing for the account's own published credential: neither STS nor
/// IAM holds a record for it, so it resolves to the account's ambient identity, which holds
/// no IAM policies — the position AWS account root credentials are in.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// A `KMSKeyArn` inside its modelled `@length(1, 2048)`.
const KEY_ARN: &str =
    "arn:aws:kms:us-east-1:123456789012:key/1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

/// The denial sentence of the account-level just-in-time node access gate — the OTHER cause
/// of a 403 here. Written out rather than read from the crate, so an assertion does not
/// compare the implementation with itself.
const JIT_DENIAL: &str = "Just-in-time node access is not enabled. You must set up \
     just-in-time node access to record RDP connections.";

/// The name the enrollment's approval policy is created under. Nothing addresses it by name:
/// it is its PRESENCE in a Region that is the enrollment.
const APPROVAL_POLICY_NAME: &str = "ConnectionRecordingApprovalPolicy";

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The `__type` of a restJson1 error body, shortened to the shape name, or the empty
    /// string on a success.
    code: String,
    /// The `message` of an error body, or the empty string when it carries none.
    message: String,
    body: Value,
}

/// The emulator these rows drive: SSM GUI Connect beside the IAM and STS services the
/// principal and its policies are made with, and the Systems Manager service the account's
/// enrollment lives in — all on ONE engine, as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite signs nothing: the `Authorization` header carries only the credential scope,
    // which is where a service reads the caller's key id and the Region from.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ssmguiconnect_ssmguiconnect::EmulatedService::new(Arc::clone(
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
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope presents `access_key_id`, names
/// `region` in its region field and `service` in its service field. The scope's REGION field
/// is the only place a request states a Region, and the text here is passed through
/// unaltered — which is what lets a row present something no Region name carries.
fn authorization(access_key_id: &str, region: &str, service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// One restJson1 call to SSM GUI Connect's `operation`, signed with `access_key_id` for the
/// scope region `region`.
///
/// The request is addressed by its PATH and routed by the credential scope's service field,
/// the way every signed AWS SDK request is, so the endpoint host says nothing about the
/// Region under test.
async fn gui_connect(
    router: &MultiServiceRouter,
    region: &str,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> Reply {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("/{operation}"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            authorization(access_key_id, region, SIGNING_NAME),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let body: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    Reply {
        status,
        code: body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit(['#', '/'])
            .next()
            .unwrap_or_default()
            .to_string(),
        message: body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        body,
    }
}

/// One awsQuery call to IAM, signed with the account's own credential, which must succeed:
/// these are the suite's setup legs.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, String)]) -> String {
    let mut body = format!("Action={action}&Version={IAM_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            authorization(ACCOUNT_KEY, DEFAULT_REGION, IAM_SIGNING_NAME),
        )
        .body(Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {action:?}: the setup call must succeed, got {status} with {text}"
    );
    text
}

/// Create an IAM user carrying `policy` as its inline policy, mint a long-term access key
/// for it, and answer that key id beside the user's own ARN — what a refusal must blame it
/// by.
async fn user(router: &MultiServiceRouter, user_name: &str, policy: &str) -> (String, String) {
    let created = iam(router, "CreateUser", &[("UserName", user_name.to_string())]).await;
    let arn = element(&created, "Arn");
    iam(
        router,
        "PutUserPolicy",
        &[
            ("UserName", user_name.to_string()),
            ("PolicyName", "inline".to_string()),
            ("PolicyDocument", policy.to_string()),
        ],
    )
    .await;
    let minted = iam(
        router,
        "CreateAccessKey",
        &[("UserName", user_name.to_string())],
    )
    .await;
    (element(&minted, "AccessKeyId"), arn)
}

/// Enroll the account in just-in-time node access in `region`, over the wire: the enrollment
/// IS an access-request approval policy Systems Manager holds, so it is created through that
/// service's own `CreateDocument` and there is no in-process back door.
async fn enroll(router: &MultiServiceRouter, region: &str) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{SSM_TARGET_PREFIX}.CreateDocument"),
        )
        .header(
            "authorization",
            authorization(ACCOUNT_KEY, region, SSM_SIGNING_NAME),
        )
        .body(Bytes::from(
            serde_json::to_vec(&json!({
                "Name": APPROVAL_POLICY_NAME,
                "DocumentType": "AutoApprovalPolicy",
                "Content": r#"{"schemaVersion":"1.0","description":"who may approve"}"#,
            }))
            .expect("the request body serializes"),
        ))
        .expect("a well-formed awsJson1_1 request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case \"enroll {region}\": creating the approval policy must succeed, got {status} with \
         {text}"
    );
}

/// The resource a decision for this service is taken against in `region`: the account's EC2
/// instance space. Spelled out here rather than read from the crate, so an assertion does
/// not compare the implementation with itself.
fn instances_of(region: &str) -> String {
    format!(
        "arn:aws:ec2:{region}:{}:instance/*",
        ::engine::emulator_account_id()
    )
}

/// The IAM action an operation of this service is performed under.
fn action_of(operation: &str) -> String {
    format!("{SIGNING_NAME}:{operation}")
}

/// IAM's own sentence for a request an explicit `Deny` in an identity-based document
/// refuses. Its fixed text is written out here; every variable part comes from the request
/// and the signing identity.
fn explicit_deny(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         with an explicit deny in an identity-based policy"
    )
}

/// IAM's own sentence for a principal no identity-based document grants the action to.
fn no_policy_allows(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         because no identity-based policy allows the {action} action"
    )
}

/// A well-formed Update body carrying `token`.
fn update_body(token: &str) -> Value {
    json!({
        "ConnectionRecordingPreferences": {
            "RecordingDestinations": {
                "S3Buckets": [{ "BucketOwner": "123456789012", "BucketName": "rdp-recordings" }],
            },
            "KMSKeyArn": KEY_ARN,
        },
        "ClientToken": token,
    })
}

/// The scope region texts that could NOT be the name of a Region, each with the case it
/// stands for. Every one of them is text the SigV4 scope parser accepts — it requires only a
/// non-empty field free of the separators it splits on — and text an ARN may not carry, or
/// may carry only as a value this emulator would then match literally.
fn texts_that_could_not_name_a_region() -> Vec<(&'static str, String)> {
    vec![
        ("IAM's any-run wildcard", "*".to_string()),
        ("IAM's single-character wildcard", "?".to_string()),
        (
            "a wildcard inside a Region-shaped name",
            "us-east-*".to_string(),
        ),
        ("a name holding a space", "us east 1".to_string()),
        ("a name holding an underscore", "us_east_1".to_string()),
        (
            "a name holding an ARN field separator",
            "us-east-1:0".to_string(),
        ),
        ("a name holding a dot", "us-east-1.".to_string()),
        // The upper bound is the one a Region name is modelled at
        // (`smithy_query(query="shape",shape="NodeRegion",
        // model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json")`:
        // `length 1..64`), so one character past it could name no Region either.
        ("one character past the length bound", "a".repeat(65)),
    ]
}

/// RULE: a request whose credential scope's region field could not name a Region is decided
/// for the DEFAULT Region, so an identity-based `Deny` scoped to that Region's instances
/// refuses it exactly as it refuses the same call signed for the Region by name — and the
/// refused call writes nothing.
#[tokio::test]
async fn a_region_scoped_deny_is_not_dodged_by_a_scope_region_no_region_could_carry() {
    let router = build_router();
    // The account IS enrolled in the default Region, so nothing but the caller's own
    // documents can refuse a call read for it.
    enroll(&router, DEFAULT_REGION).await;
    // Allowed the whole namespace, and denied it on ONE Region's instances: the shape a
    // Region-scoped withdrawal takes.
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": format!("{SIGNING_NAME}:*"), "Resource": "*" },
            {
                "Effect": "Deny",
                "Action": format!("{SIGNING_NAME}:*"),
                "Resource": instances_of(DEFAULT_REGION),
            },
        ],
    })
    .to_string();
    let (access_key_id, arn) = user(&router, "denied-in-one-region", &policy).await;

    // (case, the scope region the call presents) — the Region it is read for is the default
    // one in every row: the first names it, the rest could name no Region at all.
    let mut rows: Vec<(&str, String)> = vec![(
        "the Region named by its own name",
        DEFAULT_REGION.to_string(),
    )];
    rows.extend(texts_that_could_not_name_a_region());

    for (case, scope_region) in &rows {
        let reply = gui_connect(
            &router,
            scope_region,
            &access_key_id,
            UPDATE,
            &update_body("deny-probe"),
        )
        .await;
        assert_eq!(
            reply.status, 403,
            "case {case:?}: expected the Region-scoped deny to refuse the call with 403, got \
             {reply:?}"
        );
        assert_eq!(
            reply.code, "AccessDeniedException",
            "case {case:?}: expected AccessDeniedException, got {reply:?}"
        );
        let expected = explicit_deny(&arn, &action_of(UPDATE), &instances_of(DEFAULT_REGION));
        assert_eq!(
            reply.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            reply.message
        );
        // A refused call writes nothing: the Region it was decided for still holds no record.
        let read_back = gui_connect(&router, DEFAULT_REGION, ACCOUNT_KEY, GET, &json!({})).await;
        assert_eq!(
            read_back.status, 404,
            "case {case:?}: expected the refused call to have written nothing, got {read_back:?}"
        );
        assert_eq!(
            read_back.code, "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException from the read back, got \
             {read_back:?}"
        );
    }
}

/// RULE: every gate of ONE request answers for the SAME Region — the one its scope names when
/// that text could name a Region, and the default Region otherwise — so a call read for the
/// default Region is decided by that Region's grant, admitted by that Region's enrollment and
/// writes that Region's record, while a call signed for another well-formed Region is decided,
/// gated and keyed for THAT Region.
#[tokio::test]
async fn one_requests_decision_enrollment_and_record_are_all_the_same_region() {
    let router = build_router();
    // Enrolled in the DEFAULT Region only, so the enrollment gate's answer differs between
    // the two well-formed Regions below and shows which Region it was asked about.
    enroll(&router, DEFAULT_REGION).await;
    // A grant scoped to the default Region's instances only, so the IAM decision's answer
    // differs between them too.
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": format!("{SIGNING_NAME}:*"),
            "Resource": instances_of(DEFAULT_REGION),
        }],
    })
    .to_string();
    let (access_key_id, arn) = user(&router, "granted-in-one-region", &policy).await;

    // Every row read for the default Region: the Region by name, and each text that could
    // name no Region.
    let mut served: Vec<(&str, String)> = vec![(
        "the Region named by its own name",
        DEFAULT_REGION.to_string(),
    )];
    served.extend(texts_that_could_not_name_a_region());

    for (index, (case, scope_region)) in served.iter().enumerate() {
        let token = format!("served-{index}");
        let reply = gui_connect(
            &router,
            scope_region,
            &access_key_id,
            UPDATE,
            &update_body(&token),
        )
        .await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected the default Region's grant and enrollment to serve the \
             call, got {reply:?}"
        );
        assert_eq!(
            reply.body["ClientToken"].as_str(),
            Some(token.as_str()),
            "case {case:?}: expected the token the call carried, got {reply:?}"
        );
        // The record it wrote is the DEFAULT Region's: a read of that Region reports this
        // call's own write.
        let read_back = gui_connect(&router, DEFAULT_REGION, ACCOUNT_KEY, GET, &json!({})).await;
        assert_eq!(
            read_back.status, 200,
            "case {case:?}: expected the default Region to hold the record the call wrote, got \
             {read_back:?}"
        );
        assert_eq!(
            read_back.body["ClientToken"].as_str(),
            Some(token.as_str()),
            "case {case:?}: expected the default Region's record to be this call's, got \
             {read_back:?}"
        );
        assert_eq!(
            read_back.body["ConnectionRecordingPreferences"]["RecordingDestinations"]["S3Buckets"]
                [0]["BucketName"]
                .as_str(),
            Some("rdp-recordings"),
            "case {case:?}: expected the stored bucket, got {read_back:?}"
        );
    }

    // A well-formed Region is honoured as it is written, so the SAME call signed for another
    // Region is refused by that Region's own decision — and that Region holds no record.
    let elsewhere = gui_connect(
        &router,
        ANOTHER_REGION,
        &access_key_id,
        UPDATE,
        &update_body("elsewhere"),
    )
    .await;
    assert_eq!(
        elsewhere.status, 403,
        "case \"another well-formed Region\": expected the grant to cover that Region's \
         instances and no other, got {elsewhere:?}"
    );
    assert_eq!(
        elsewhere.message,
        no_policy_allows(&arn, &action_of(UPDATE), &instances_of(ANOTHER_REGION)),
        "case \"another well-formed Region\": expected the refusal to name that Region's \
         resource, got {elsewhere:?}"
    );
    let elsewhere_read = gui_connect(&router, ANOTHER_REGION, ACCOUNT_KEY, GET, &json!({})).await;
    assert_eq!(
        elsewhere_read.status, 404,
        "case \"another well-formed Region\": expected that Region to hold no record, got \
         {elsewhere_read:?}"
    );
}

/// RULE: the enrollment gate of a request read for a Region is that Region's own, so a caller
/// the IAM decision admits is still refused the account-level gate's sentence where the
/// Region it was read for holds no enrollment — whether that Region was named or defaulted
/// to.
#[tokio::test]
async fn the_enrollment_gate_answers_for_the_region_the_request_is_read_for() {
    let router = build_router();
    // Enrolled in ANOTHER Region only, so the default Region — the Region every row below is
    // read for — holds no enrollment.
    enroll(&router, ANOTHER_REGION).await;
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": format!("{SIGNING_NAME}:*"),
            "Resource": "*",
        }],
    })
    .to_string();
    let (access_key_id, _) = user(&router, "granted-everywhere", &policy).await;

    let mut rows: Vec<(&str, String)> = vec![(
        "the Region named by its own name",
        DEFAULT_REGION.to_string(),
    )];
    rows.extend(texts_that_could_not_name_a_region());

    for (case, scope_region) in &rows {
        let reply = gui_connect(
            &router,
            scope_region,
            &access_key_id,
            UPDATE,
            &update_body("unenrolled-probe"),
        )
        .await;
        assert_eq!(
            reply.status, 403,
            "case {case:?}: expected the unenrolled default Region to refuse the call, got \
             {reply:?}"
        );
        assert_eq!(
            reply.message, JIT_DENIAL,
            "case {case:?}: expected the account-level gate's own sentence, got {:?}",
            reply.message
        );
    }

    // The Region that IS enrolled serves the same caller, so the refusals above are the
    // enrollment's answer for the Region each call was read for and not a blanket one.
    let enrolled = gui_connect(
        &router,
        ANOTHER_REGION,
        &access_key_id,
        UPDATE,
        &update_body("enrolled-probe"),
    )
    .await;
    assert_eq!(
        enrolled.status, 200,
        "case \"the enrolled Region\": expected the call to be served, got {enrolled:?}"
    );
}
