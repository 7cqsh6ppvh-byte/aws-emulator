// SPDX-License-Identifier: CC0-1.0

//! The Amazon SES identity a user pool's email is sent FROM, over the wire, with
//! Amazon SES mounted beside this service on ONE shared engine — exactly as the
//! assembled emulator mounts them — so every identity is created, authorized and
//! verified through Amazon SES's own wire and judged through the same state Amazon
//! SES serves its own reads from.
//!
//! The rule under test: a write that names an Amazon SES identity as the sender of a
//! pool's email — `EmailConfiguration.SourceArn` on `CreateUserPool` and
//! `UpdateUserPool`, `AccountTakeoverRiskConfiguration.NotifyConfiguration.SourceArn`
//! on `SetRiskConfiguration` — is served only once Amazon SES answers that the ARN
//! names an email identity of this account, that the identity's
//! sending-authorization policies let Amazon Cognito send through it for this pool,
//! and that Amazon SES has verified it for sending. Each of the three answers is
//! refused with the error class that operation models for it, and a refused write
//! stores NOTHING: no pool for a create, the email configuration the pool already
//! held for an update, and the risk configuration the level already held for a
//! risk-configuration write.
//!
//! The rows span what the rule generalises over rather than one recorded request: the
//! SERVICE the ARN names, the ACCOUNT it names, whether the account holds the
//! identity at all, whether the identity carries a sending-authorization policy, which
//! POOLS that policy's conditions cover, the CLASS of identity (a domain, an address)
//! and its verification state. Every assertion names the case and reports the actual
//! value.
//!
//! Nothing here waits a fixed span for the verification Amazon SES owes the clock: the
//! one wait is a poll loop that looks again until Amazon SES reports the identity
//! verified.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The Region every request below is signed for, and the one each ARN names.
const REGION: &str = "us-east-1";

/// A request's SigV4 credential scope is what routes it to a service. The signature
/// is never checked here: the suite turns request authentication off.
const COGNITO_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The same, for the `ses` signing name Amazon SES's two surfaces share.
const SES_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/ses/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// What a write naming an ARN that is no email identity of this account is refused
/// with.
const FOREIGN_EMAIL_ARN: &str = "Email arn does not belong to your account.";

/// What a USER-POOL write naming an identity that grants Amazon Cognito no send is
/// refused with.
const IDENTITY_NOT_ALLOWED: &str = "Cognito is not allowed to use your email identity";

/// What a RISK-CONFIGURATION write naming such an identity is refused with.
const NOTIFY_SENDING_AUTHORIZATION: &str =
    "'cognito-idp.amazonaws.com' principal is not authorized to send emails from the configured \
     'from email address'. Please review sending authorization policy on your Amazon SES identity";

/// How long a poll for the verification Amazon SES owes the clock keeps looking
/// before it gives up. Generous: what is waited for is Amazon SES's own answer, and
/// the row is about that answer rather than about how fast the host reaches it.
const VERIFIED_BUDGET: Duration = Duration::from_secs(120);

/// How long that poll waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The most pools one `ListUserPools` page serves (`QueryLimitType`'s range
/// maximum, `smithy_query(query="operation",operation="ListUserPools")`).
const MAX_RESULTS: usize = 60;

/// This account's id, as every ARN of this emulator is minted with.
fn account() -> &'static str {
    ::engine::emulator_account_id()
}

/// The ARN of the email identity `identity` names in this account's Amazon SES.
fn identity_arn(identity: &str) -> String {
    format!("arn:aws:ses:{REGION}:{}:identity/{identity}", account())
}

/// One emulator with this service and Amazon SES's v2 surface on one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_sesv2_simpleemailservice_v2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.set_request_authentication(false);
    router
}

/// Call a cognito-idp `operation` with `body`, and return its status and JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cognito-idp.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", COGNITO_AUTHORIZATION)
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, payload)
}

/// Call a cognito-idp `operation`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Call Amazon SES's v2 surface at `path`, and return its status and JSON body.
async fn ses(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = match &body {
        Some(value) => Bytes::from(value.to_string()),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://email.{REGION}.amazonaws.com{path}"))
        .header("host", format!("email.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", SES_AUTHORIZATION)
        .body(payload)
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `CreateEmailIdentity`: start verifying `identity`, so the account holds it.
async fn create_identity(router: &MultiServiceRouter, identity: &str) {
    let (status, payload) = ses(
        router,
        "POST",
        "/v2/email/identities",
        Some(json!({ "EmailIdentity": identity })),
    )
    .await;
    assert_eq!(
        status, 200,
        "Amazon SES must record the identity {identity:?}, got {status} with {payload}"
    );
}

/// `CreateEmailIdentityPolicy`: attach `document` to `identity` under `name`.
async fn attach_policy(
    router: &MultiServiceRouter,
    identity: &str,
    name: &str,
    document: &str,
) {
    let (status, payload) = ses(
        router,
        "POST",
        &format!("/v2/email/identities/{identity}/policies/{name}"),
        Some(json!({ "Policy": document })),
    )
    .await;
    assert_eq!(
        status, 200,
        "Amazon SES must attach the policy {name:?} to {identity:?}, got {status} with {payload}"
    );
}

/// A sending-authorization policy that lets Amazon Cognito's email sender send
/// through `identity_arn` for the pools `source_arn` names, written the way the
/// service principal's grant is documented: the principal, the Amazon SES send
/// action, the identity as the resource, and the call's source account and source
/// ARN as its conditions.
fn sending_policy(identity_arn: &str, source_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AuthorizeCognitoToSend",
            "Effect": "Allow",
            "Principal": { "Service": "email.cognito-idp.amazonaws.com" },
            "Action": "ses:SendEmail",
            "Resource": identity_arn,
            "Condition": {
                "StringEquals": { "aws:SourceAccount": account() },
                "ArnLike": { "aws:SourceArn": source_arn }
            }
        }]
    })
    .to_string()
}

/// Look again until Amazon SES reports `identity` verified for sending — the
/// transition Amazon SES owes the clock — rather than waiting a fixed span for it.
async fn poll_until_verified(router: &MultiServiceRouter, identity: &str) {
    let deadline = Instant::now() + VERIFIED_BUDGET;
    loop {
        let (status, payload) = ses(
            router,
            "GET",
            &format!("/v2/email/identities/{identity}"),
            None,
        )
        .await;
        if payload["VerifiedForSendingStatus"] == json!(true) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Amazon SES must report {identity:?} verified for sending, got {status} with {payload}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// What Amazon SES answers about one sender, which is what decides the refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The identity authorizes Amazon Cognito and is verified: the write is served.
    Usable,
    /// The value names no email identity of this account.
    ForeignArn,
    /// The account's identity grants Amazon Cognito no send through it.
    WithholdsSending,
    /// It authorizes Amazon Cognito and Amazon SES has not verified it.
    Unverified,
}

/// One row: the sender a write names and what Amazon SES answers about it.
struct SenderCase {
    case: &'static str,
    source_arn: String,
    verdict: Verdict,
}

/// The table, with every identity it names created — and authorized, and verified —
/// through Amazon SES's own wire first.
///
/// The rows differ along the service and account the ARN names, whether the account
/// holds the identity, whether it carries a sending-authorization policy, which pools
/// that policy covers, and the class and verification state of the identity.
async fn senders(router: &MultiServiceRouter) -> Vec<SenderCase> {
    let account = account();
    // Every user pool of this account in this Region, and one pool that is not the
    // one each write below configures.
    let any_pool = format!("arn:aws:cognito-idp:{REGION}:{account}:userpool/*");
    let another_pool = format!("arn:aws:cognito-idp:{REGION}:{account}:userpool/{REGION}_1a2b3c4d5");

    // An identity the account holds that carries no sending-authorization policy.
    create_identity(router, "no-policy.example.com").await;
    // One whose policy authorizes Amazon Cognito for another pool only.
    create_identity(router, "other-pool.example.com").await;
    attach_policy(
        router,
        "other-pool.example.com",
        "AuthorizeCognitoToSend",
        &sending_policy(&identity_arn("other-pool.example.com"), &another_pool),
    )
    .await;
    // A DOMAIN identity whose policy authorizes this account's pools and whose
    // verification is still waiting on the records its owner was told to publish.
    create_identity(router, "pending.example.com").await;
    attach_policy(
        router,
        "pending.example.com",
        "AuthorizeCognitoToSend",
        &sending_policy(&identity_arn("pending.example.com"), &any_pool),
    )
    .await;
    // An ADDRESS identity whose policy authorizes this account's pools and which
    // Amazon SES goes on to verify.
    create_identity(router, "sender@example.com").await;
    attach_policy(
        router,
        "sender@example.com",
        "AuthorizeCognitoToSend",
        &sending_policy(&identity_arn("sender@example.com"), &any_pool),
    )
    .await;
    poll_until_verified(router, "sender@example.com").await;

    vec![
        SenderCase {
            case: "an Amazon SNS ARN of this account",
            source_arn: format!("arn:aws:sns:{REGION}:{account}:risk-notifications"),
            verdict: Verdict::ForeignArn,
        },
        SenderCase {
            case: "a user-pool ARN of this account",
            source_arn: format!(
                "arn:aws:cognito-idp:{REGION}:{account}:userpool/{REGION}_9z8y7x6w5"
            ),
            verdict: Verdict::ForeignArn,
        },
        SenderCase {
            case: "an Amazon SES identity ARN of another account",
            source_arn: format!("arn:aws:ses:{REGION}:111111111111:identity/elsewhere.example.com"),
            verdict: Verdict::ForeignArn,
        },
        SenderCase {
            case: "an Amazon SES ARN addressing no identity",
            source_arn: format!("arn:aws:ses:{REGION}:{account}:configuration-set/newsletters"),
            verdict: Verdict::ForeignArn,
        },
        SenderCase {
            case: "an email identity this account does not hold",
            source_arn: identity_arn("never-created.example.com"),
            verdict: Verdict::WithholdsSending,
        },
        SenderCase {
            case: "an identity with no sending-authorization policy",
            source_arn: identity_arn("no-policy.example.com"),
            verdict: Verdict::WithholdsSending,
        },
        SenderCase {
            case: "an identity whose policy authorizes another pool",
            source_arn: identity_arn("other-pool.example.com"),
            verdict: Verdict::WithholdsSending,
        },
        SenderCase {
            case: "an authorized domain identity Amazon SES has not verified",
            source_arn: identity_arn("pending.example.com"),
            verdict: Verdict::Unverified,
        },
        SenderCase {
            case: "an authorized address identity Amazon SES has verified",
            source_arn: identity_arn("sender@example.com"),
            verdict: Verdict::Usable,
        },
    ]
}

/// The sentence Amazon SES's own refusal to send from an unverified identity is
/// surfaced in: fixed text up to the colon, with the Region of the request in upper
/// case and the ARN the request carried.
fn unverified_message(source_arn: &str) -> String {
    format!(
        "Cognito received the following error from Amazon SES when attempting to send email: \
         Email address is not verified. The following identities failed the check in region {}: \
         {source_arn}",
        REGION.to_uppercase()
    )
}

/// What a USER-POOL write answers for `verdict`: the status, the modelled error code
/// and the message, or `None` where the write is served.
///
/// Every client refusal of this service is served as a 400 whatever status its shape
/// models (`src/service/error_wire.rs`), so the class a refusal is told apart by is
/// the error code.
fn pool_write_refusal(case: &SenderCase) -> Option<(u16, &'static str, String)> {
    match case.verdict {
        Verdict::Usable => None,
        Verdict::ForeignArn => Some((400, "NotAuthorizedException", FOREIGN_EMAIL_ARN.to_string())),
        Verdict::WithholdsSending => Some((
            400,
            "InvalidEmailRoleAccessPolicyException",
            IDENTITY_NOT_ALLOWED.to_string(),
        )),
        Verdict::Unverified => Some((
            400,
            "InvalidParameterException",
            unverified_message(&case.source_arn),
        )),
    }
}

/// What a RISK-CONFIGURATION write answers for `verdict`, which words the withheld
/// send differently and surfaces Amazon SES's refusal as a delivery failure.
fn notify_write_refusal(case: &SenderCase) -> Option<(u16, &'static str, String)> {
    match case.verdict {
        Verdict::Usable => None,
        Verdict::ForeignArn => Some((400, "NotAuthorizedException", FOREIGN_EMAIL_ARN.to_string())),
        Verdict::WithholdsSending => Some((
            400,
            "InvalidEmailRoleAccessPolicyException",
            NOTIFY_SENDING_AUTHORIZATION.to_string(),
        )),
        Verdict::Unverified => Some((
            400,
            "CodeDeliveryFailureException",
            unverified_message(&case.source_arn),
        )),
    }
}

/// Assert `payload` is the refusal `expected` names.
fn assert_refusal(case: &str, status: u16, payload: &Value, expected: (u16, &str, String)) {
    let code = payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    let message = payload
        .get("message")
        .or_else(|| payload.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>");
    assert_eq!(
        (status, code, message),
        (expected.0, expected.1, expected.2.as_str()),
        "case {case:?}: expected {expected:?}, got {status} with {payload}"
    );
}

/// The pool `user_pool_id` names, as `DescribeUserPool` renders it.
async fn described(router: &MultiServiceRouter, user_pool_id: &str) -> Value {
    ok(
        router,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await["UserPool"]
        .clone()
}

/// Whether any pool this account holds carries `pool_name`.
async fn pool_is_listed(router: &MultiServiceRouter, pool_name: &str) -> (bool, Value) {
    let listed = ok(router, "ListUserPools", &json!({ "MaxResults": MAX_RESULTS })).await;
    let named = listed["UserPools"]
        .as_array()
        .expect("a listing of pools")
        .iter()
        .any(|entry| entry["Name"] == json!(pool_name));
    (named, listed)
}

#[tokio::test]
async fn create_user_pool_takes_the_sender_amazon_ses_admits() {
    let router = emulator();
    for (index, case) in senders(&router).await.iter().enumerate() {
        let label = case.case;
        let pool_name = format!("ses-sender-create-{index}");
        let (status, payload) = call(
            &router,
            "CreateUserPool",
            &json!({
                "PoolName": pool_name,
                "EmailConfiguration": {
                    "EmailSendingAccount": "COGNITO_DEFAULT",
                    "SourceArn": case.source_arn,
                },
            }),
        )
        .await;

        match pool_write_refusal(case) {
            Some(expected) => {
                assert_refusal(label, status, &payload, expected);
                // A refused create leaves no pool behind.
                let (listed, listing) = pool_is_listed(&router, &pool_name).await;
                assert!(
                    !listed,
                    "case {label:?}: a refused create stores no pool, got {listing}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: CreateUserPool must serve this sender, got {status} with \
                     {payload}"
                );
                let user_pool_id = payload["UserPool"]["Id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {label:?}: a minted pool id: {payload}"));
                let stored = described(&router, user_pool_id).await;
                assert_eq!(
                    stored["EmailConfiguration"]["SourceArn"],
                    json!(case.source_arn),
                    "case {label:?}: the created pool must hold the sender it named, got {stored}"
                );
            }
        }
    }
}

#[tokio::test]
async fn update_user_pool_takes_the_sender_amazon_ses_admits() {
    let router = emulator();
    // What every row's pool starts from: the built-in sender, with no identity of
    // this account named at all, so a refused update is visible as the pool still
    // holding exactly this.
    let starting_configuration = json!({ "EmailSendingAccount": "COGNITO_DEFAULT" });

    for (index, case) in senders(&router).await.iter().enumerate() {
        let label = case.case;
        let created = ok(
            &router,
            "CreateUserPool",
            &json!({ "PoolName": format!("ses-sender-update-{index}") }),
        )
        .await;
        let user_pool_id = created["UserPool"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {label:?}: a minted pool id: {created}"))
            .to_string();
        let before = described(&router, &user_pool_id).await;
        assert_eq!(
            before["EmailConfiguration"], starting_configuration,
            "case {label:?}: the pool must start from the built-in sender, got {before}"
        );

        let (status, payload) = call(
            &router,
            "UpdateUserPool",
            &json!({
                "UserPoolId": user_pool_id,
                "EmailConfiguration": {
                    "EmailSendingAccount": "COGNITO_DEFAULT",
                    "SourceArn": case.source_arn,
                },
            }),
        )
        .await;

        let stored = described(&router, &user_pool_id).await;
        match pool_write_refusal(case) {
            Some(expected) => {
                assert_refusal(label, status, &payload, expected);
                // A refused update leaves the pool's email configuration as it was.
                assert_eq!(
                    stored["EmailConfiguration"], starting_configuration,
                    "case {label:?}: a refused update stores no sender, got {stored}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: UpdateUserPool must serve this sender, got {status} with \
                     {payload}"
                );
                assert_eq!(
                    stored["EmailConfiguration"]["SourceArn"],
                    json!(case.source_arn),
                    "case {label:?}: the updated pool must hold the sender it named, got {stored}"
                );
            }
        }
    }
}

#[tokio::test]
async fn set_risk_configuration_takes_the_notify_sender_amazon_ses_admits() {
    let router = emulator();
    // The configuration every row's pool starts from: adaptive-authentication
    // actions that notify nobody, so no sender is named and a refused write is
    // visible as the level still holding exactly this.
    let starting_configuration = json!({
        "Actions": { "HighAction": { "Notify": false, "EventAction": "BLOCK" } }
    });

    for (index, case) in senders(&router).await.iter().enumerate() {
        let label = case.case;
        let created = ok(
            &router,
            "CreateUserPool",
            &json!({ "PoolName": format!("ses-notify-sender-{index}") }),
        )
        .await;
        let user_pool_id = created["UserPool"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {label:?}: a minted pool id: {created}"))
            .to_string();
        ok(
            &router,
            "SetRiskConfiguration",
            &json!({
                "UserPoolId": user_pool_id,
                "AccountTakeoverRiskConfiguration": starting_configuration,
            }),
        )
        .await;

        let (status, payload) = call(
            &router,
            "SetRiskConfiguration",
            &json!({
                "UserPoolId": user_pool_id,
                "AccountTakeoverRiskConfiguration": {
                    "NotifyConfiguration": {
                        "From": "security@example.com",
                        "SourceArn": case.source_arn,
                    },
                    "Actions": { "HighAction": { "Notify": true, "EventAction": "BLOCK" } },
                },
            }),
        )
        .await;

        let stored = ok(
            &router,
            "DescribeRiskConfiguration",
            &json!({ "UserPoolId": user_pool_id }),
        )
        .await["RiskConfiguration"]["AccountTakeoverRiskConfiguration"]
            .clone();
        match notify_write_refusal(case) {
            Some(expected) => {
                assert_refusal(label, status, &payload, expected);
                // A refused write leaves the stored configuration as it was.
                assert_eq!(
                    stored, starting_configuration,
                    "case {label:?}: a refused write stores no notifying configuration, got \
                     {stored}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: SetRiskConfiguration must serve this sender, got {status} \
                     with {payload}"
                );
                assert_eq!(
                    stored["NotifyConfiguration"]["SourceArn"],
                    json!(case.source_arn),
                    "case {label:?}: the stored configuration must hold the sender it named, got \
                     {stored}"
                );
            }
        }
    }
}
