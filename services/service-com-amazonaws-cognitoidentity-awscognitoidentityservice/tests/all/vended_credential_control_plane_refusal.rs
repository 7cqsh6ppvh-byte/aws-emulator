// SPDX-License-Identifier: CC0-1.0

//! What a credential an identity pool VENDED may ask of this service's own API.
//!
//! RULE: a credential an identity pool vends stands for an END USER of that pool, while the
//! signed half of this API is the account's developer surface ("You must use Amazon Web
//! Services developer credentials to call this operation"), so a request to one of those
//! operations signed with such a credential is refused by this endpoint itself —
//! `AccessDeniedException` (HTTP 403) with the whole message `These credentials are not
//! valid for accessing this resource` — however broadly the role the session is of is
//! granted, and nothing of the account is read or written. The decision is taken AFTER the
//! identity-based policies, so the same credential on a role that grants the action nothing
//! is still told that first: the two sentences are different things and a client branches on
//! which one it was answered with. A credential of any other origin is untouched — a session
//! of the SAME role, with the SAME grant, minted by `sts:AssumeRole` rather than by the
//! pool's vend, is served.
//!
//! The rows differ along what the rule generalises over: WHICH operation the vended
//! credential asks for (one that names no pool, one that names the pool, and a mutation of
//! it), WHAT the role the session is of grants (nothing, exactly the action asked for, every
//! action of this service), WHICH flow vended the credential (a guest exchange and an
//! authenticated one), and WHERE the credential came from (the pool's vend, `sts:AssumeRole`
//! of the same role, and the account's own published key).
//!
//! The vend, the session and the IAM documents all live in the one shared engine
//! (`crate::vended_role_session::Emulator`, this target's harness for exactly that), so the
//! credential a row presents is the one the vend minted and the policies the decision reads
//! are the ones IAM holds.

use serde_json::{json, Value};

use service_com_amazonaws_cognitoidentity_awscognitoidentityservice::state::{
    authorization::IDENTITY_POOL_CREDENTIAL_MESSAGE, identity_pool_arn, ARN_NAMESPACE,
    IDENTITY_POOL_RESOURCE_TYPE,
};
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam;

use crate::developer_credentials_authorization::{form_encode, xml_element};
use crate::vended_role_session::{expected_session_arn, trust_policy, vended, Emulator};

/// The Region the harness signs every call for, and so the Region the resources a decision
/// is taken over live in.
const REGION: &str = "us-east-1";

/// The wire code and status of an authorization refusal of this service: the AWS-common
/// error, which this service's model declares no shape of.
const ACCESS_DENIED: (u16, &str) = (403, "AccessDeniedException");

/// A public login provider the pool below declares, so an AUTHENTICATED vend can be made
/// against it: a declared provider's token is an opaque string this service does not verify.
const LOGIN_PROVIDER: &str = "graph.facebook.com";

/// One operation a row drives, with a request satisfying its modelled input and the resource
/// an identity-based decision about it names.
struct Asked {
    operation: &'static str,
    request: Value,
    resource: String,
}

/// The three operations the rows span: a listing that addresses no one pool, a read of the
/// pool, and a mutation of it — all three in the signed, developer-credentials half of this
/// API.
fn asked(pool_id: &str, role_arn: &str) -> Vec<Asked> {
    vec![
        Asked {
            operation: "ListIdentityPools",
            request: json!({"MaxResults": 1}),
            resource: pool_less_resource(),
        },
        Asked {
            operation: "DescribeIdentityPool",
            request: json!({"IdentityPoolId": pool_id}),
            resource: identity_pool_arn(pool_id),
        },
        Asked {
            operation: "SetIdentityPoolRoles",
            request: json!({
                "IdentityPoolId": pool_id,
                "Roles": {"authenticated": role_arn, "unauthenticated": role_arn},
            }),
            resource: identity_pool_arn(pool_id),
        },
    ]
}

/// The resource an identity-based decision about a call that names no single pool is taken
/// over: this service's identity-pool resource with an EMPTY id segment, the ARN of a request
/// that addresses no instance.
fn pool_less_resource() -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        REGION,
        &format!("{IDENTITY_POOL_RESOURCE_TYPE}/"),
    )
}

/// The refusal an identity-based decision is worded with when no policy in force allows the
/// action — the sentence a vended credential must NOT be answered with once its role grants
/// the action.
fn no_policy_allows(principal: &str, action: &str, resource: &str) -> String {
    let action = format!("{ARN_NAMESPACE}:{action}");
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         because no identity-based policy allows the {action} action"
    )
}

/// A policy document allowing `action` on every resource.
fn allow(action: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": action, "Resource": "*"}],
    })
}

/// A trust policy admitting BOTH the identity pool `audience` (the web-identity assume a
/// vend makes) and the account itself (the `sts:AssumeRole` a developer makes), so one role
/// can be reached through either credential path and the only difference between two rows is
/// which path minted the session.
fn trusted_by_the_pool_and_the_account(audience: &str) -> Value {
    let mut policy = trust_policy(audience);
    let statements = policy["Statement"]
        .as_array_mut()
        .expect("the shared trust policy states its statements as an array");
    statements.push(json!({
        "Effect": "Allow",
        "Principal": {"AWS": format!("arn:aws:iam::{}:root", ::engine::emulator_account_id())},
        "Action": "sts:AssumeRole",
    }));
    policy
}

/// Write `document` into the IAM store of the shared engine as an inline policy of
/// `role_name` — the record `iam:PutRolePolicy` writes, which is where the decision reads the
/// documents in force on the role a session speaks for.
fn put_role_policy(emulator: &Emulator, role_name: &str, document: &Value) {
    emulator
        .engine
        .state::<iam::ComAmazonawsIamAwsidentitymanagementv20100508State>()
        .lock()
        .role_inline_policies
        .entry(iam::state::name_key(role_name))
        .or_default()
        .insert(
            iam::state::name_key("inline"),
            iam::state::InlinePolicy {
                policy_name: "inline".to_string(),
                policy_document: document.to_string(),
            },
        );
}

/// One awsJson1_1 call to this service signed with `access_key_id`, as a client holding that
/// credential makes it.
async fn call_as(
    emulator: &Emulator,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://cognito-identity.{REGION}.amazonaws.com/"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityService.{operation}"),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/\
                 cognito-identity/aws4_request, SignedHeaders=host;x-amz-target, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the request builds");
    let (status, text) = emulator.dispatch(request).await;
    let parsed = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code an awsJson response carries, and the empty string for a response that is
/// no error at all — a served call is asserted to be no refusal, so this answers about a
/// success body too.
fn code_of(body: &Value) -> String {
    body["__type"].as_str().unwrap_or_default().to_string()
}

/// The message an error response carries, under either casing an envelope may write.
fn message_of(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// `sts:AssumeRole` of `role_name` by the account itself, answering the session's access key
/// id and the ARN it speaks for: a session of the same role the pool vends, minted by a
/// credential path that is not the pool's vend.
async fn assume_role(emulator: &Emulator, role_name: &str) -> (String, String) {
    let body = format!(
        "Action=AssumeRole&Version=2011-06-15&RoleArn={}&RoleSessionName=developer",
        form_encode(&format!(
            "arn:aws:iam::{}:role/{role_name}",
            ::engine::emulator_account_id()
        ))
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("https://sts.amazonaws.com/")
        .header("host", "sts.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=EMULATORTESTKEY12345/20260101/{REGION}/sts/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("the request builds");
    let (status, text) = emulator.dispatch(request).await;
    assert_eq!(
        status, 200,
        "setup: sts:AssumeRole of {role_name} must succeed, got {status} with {text}"
    );
    (
        xml_element(&text, "AccessKeyId")
            .unwrap_or_else(|| panic!("AssumeRole answers an AccessKeyId, got {text}")),
        xml_element(&text, "Arn")
            .unwrap_or_else(|| panic!("AssumeRole answers the session's Arn, got {text}")),
    )
}

/// Vend a credential for an identity of `pool_id`, through the guest exchange when `logins`
/// is `None` and through an authenticated one when it is not, and answer its access key id.
async fn vend(emulator: &Emulator, pool_id: &str, logins: Option<Value>) -> String {
    let identity_id = emulator.identity(pool_id, logins.clone()).await;
    let mut request = json!({"IdentityId": identity_id});
    if let Some(logins) = logins {
        request["Logins"] = logins;
    }
    let issued = emulator.ok("GetCredentialsForIdentity", &request).await;
    vended(&issued).0.to_string()
}

/// RULE: once the role a vended session is of grants the action, the vended credential is
/// still refused — by the credential it is, with AWS's own sentence — while a session of that
/// same role minted another way, and the account's own key, are served.
#[tokio::test]
async fn a_vended_credential_is_refused_this_services_own_api() {
    let emulator = Emulator::new();
    let pool_id = emulator
        .pool_with_providers("vended-credential-guard", &[LOGIN_PROVIDER])
        .await;
    let role_name = "vended-credential-guard-role";
    let role_arn = emulator.seed_role(
        role_name,
        Some(trusted_by_the_pool_and_the_account(&pool_id)),
    );
    emulator
        .ok(
            "SetIdentityPoolRoles",
            &json!({
                "IdentityPoolId": &pool_id,
                "Roles": {"authenticated": &role_arn, "unauthenticated": &role_arn},
            }),
        )
        .await;

    // Nothing is granted on the role yet: a vended credential is answered the
    // IDENTITY-BASED refusal, which is the decision taken before the credential's own.
    let ungranted = vend(&emulator, &pool_id, None).await;
    let session_arn = expected_session_arn(role_name);
    for asked in asked(&pool_id, &role_arn) {
        let case = format!("{} with nothing granted on the role", asked.operation);
        let (status, body) = call_as(&emulator, &ungranted, asked.operation, &asked.request).await;
        assert_eq!(
            (status, code_of(&body).as_str()),
            ACCESS_DENIED,
            "case {case:?}: expected {ACCESS_DENIED:?}, got {status} with {body}"
        );
        assert_eq!(
            message_of(&body),
            no_policy_allows(&session_arn, asked.operation, &asked.resource),
            "case {case:?}: expected the identity-based sentence, got {body}"
        );
    }

    // The role is granted what each row asks for, one grant at a time: every one of them is
    // in force for the role, and the vended credential is refused all the same.
    let grants = [
        ("exactly the action asked for", None),
        ("every action of this service", Some("*")),
    ];
    for (grant, wildcard) in grants {
        for asked in asked(&pool_id, &role_arn) {
            let action = wildcard.unwrap_or(asked.operation);
            put_role_policy(
                &emulator,
                role_name,
                &allow(&format!("{ARN_NAMESPACE}:{action}")),
            );
            // Two flows vend a credential, and the guard is about the credential rather
            // than about the identity it was vended to.
            let flows = [
                ("a guest exchange", None),
                (
                    "an authenticated exchange",
                    Some(json!({LOGIN_PROVIDER: "a.login.token"})),
                ),
            ];
            for (flow, logins) in flows {
                let case = format!("{} under {flow}, granted {grant}", asked.operation);
                let vended_key = vend(&emulator, &pool_id, logins.clone()).await;
                let (status, body) =
                    call_as(&emulator, &vended_key, asked.operation, &asked.request).await;
                assert_eq!(
                    (status, code_of(&body).as_str()),
                    ACCESS_DENIED,
                    "case {case:?}: expected {ACCESS_DENIED:?}, got {status} with {body}"
                );
                assert_eq!(
                    message_of(&body),
                    IDENTITY_POOL_CREDENTIAL_MESSAGE,
                    "case {case:?}: expected the vended-credential sentence, got {body}"
                );
            }

            // The contrast: the SAME role, the SAME grant, a session minted by
            // `sts:AssumeRole` instead of by the vend — and the account's own key, which no
            // policy bounds. Both are served.
            let (developer_key, _) = assume_role(&emulator, role_name).await;
            for (origin, key) in [
                ("a session of the same role, assumed by the account", developer_key.as_str()),
                ("the account's own published key", "EMULATORTESTKEY12345"),
            ] {
                let case = format!("{} under {origin}, granted {grant}", asked.operation);
                let (status, body) =
                    call_as(&emulator, key, asked.operation, &asked.request).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the call to be served, got {status} with {body}"
                );
                assert_eq!(
                    code_of(&body),
                    "",
                    "case {case:?}: a served call carries no error code, got {body}"
                );
            }
        }
    }
}

/// RULE, the effect half: a mutation refused for the credential it was signed with changes
/// nothing — the pool's roles still read as they did before the refused call.
#[tokio::test]
async fn a_mutation_refused_for_the_credential_changes_nothing() {
    let emulator = Emulator::new();
    let pool_id = emulator.pool("vended-credential-guard-effect").await;
    let role_name = "vended-credential-guard-effect-role";
    let role_arn = emulator.seed_role(role_name, Some(trust_policy(&pool_id)));
    let other = emulator.seed_role(
        "vended-credential-guard-effect-other",
        Some(trust_policy(&pool_id)),
    );
    emulator
        .ok(
            "SetIdentityPoolRoles",
            &json!({
                "IdentityPoolId": &pool_id,
                "Roles": {"unauthenticated": &role_arn},
            }),
        )
        .await;
    // The role may do everything of this service, so only the credential can refuse the
    // mutation below.
    put_role_policy(
        &emulator,
        role_name,
        &allow(&format!("{ARN_NAMESPACE}:*")),
    );

    let vended_key = vend(&emulator, &pool_id, None).await;
    let (status, body) = call_as(
        &emulator,
        &vended_key,
        "SetIdentityPoolRoles",
        &json!({
            "IdentityPoolId": &pool_id,
            "Roles": {"unauthenticated": &other},
        }),
    )
    .await;
    assert_eq!(
        (status, code_of(&body).as_str()),
        ACCESS_DENIED,
        "the vended credential must be refused the mutation, got {status} with {body}"
    );
    assert_eq!(
        message_of(&body),
        IDENTITY_POOL_CREDENTIAL_MESSAGE,
        "the refusal must carry the vended-credential sentence, got {body}"
    );

    let read = emulator
        .ok("GetIdentityPoolRoles", &json!({"IdentityPoolId": &pool_id}))
        .await;
    assert_eq!(
        read["Roles"]["unauthenticated"].as_str(),
        Some(role_arn.as_str()),
        "the refused mutation must have changed nothing, got {read}"
    );
}
