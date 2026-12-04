// SPDX-License-Identifier: CC0-1.0

//! Attribute-based access control THROUGH an identity pool: what a user attribute mapped onto
//! a principal tag decides about the Amazon Cognito user-pool API call the vended credentials
//! make.
//!
//! RULE: `SetPrincipalTagAttributeMap` makes every sign-in's vended session carry
//! `aws:PrincipalTag/<key>` = the mapped attribute's value as the presented token carries it,
//! and an identity-based policy statement applies to a request only where its `Condition`
//! holds against the keys that request publishes — `aws:PrincipalTag/tag-key` being "the tag
//! attached to the principal making the request" (AWS General Reference, *Global condition
//! context keys*). So a role document allowing `cognito-idp:DescribeUserPool` on a pool ARN
//! under `StringEquals {"aws:PrincipalTag/<key>": "<allowed>"}` serves that read to a session
//! minted while the attribute equals the allowed value, refuses it — with the AWS-common
//! `AccessDeniedException` naming the action and the pool ARN — for a session minted after the
//! attribute changed, and serves it again once the attribute is restored.
//!
//! RULE: the tags are fixed AT VEND TIME — the exchange performs a tagged assume, and the
//! session it hands back carries the pairs that assume attached — so changing the attribute
//! leaves a session vended EARLIER able to read exactly as before. Each leg therefore vends
//! afresh.
//!
//! Only a cross-service suite can pin this: the user pool, its signing-in user and the
//! tag-gated read are Amazon Cognito Identity Provider's, the identity pool and its attribute
//! map Amazon Cognito Identity's, the role and its two documents IAM's, and the session the
//! read is signed with is minted by STS — four crates over ONE engine, as
//! `core/router/src/lib.rs` mounts them.
//!
//! The legs differ along what the rule generalises over: the value the mapped attribute
//! carries at the instant of the vend (the allowed one, another one, the allowed one again,
//! one spelled outside ASCII), and whether the reading session was vended before or after the
//! change.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for, and so the Region the pools live in.
const REGION: &str = "us-east-1";

/// The emulator's own address, for the unsigned legs: an address, so the `Host` header names no
/// service.
const EMULATOR_HOST: &str = "127.0.0.1:9297";

/// The access key id every signed SETUP call carries — a key no session and no IAM user holds,
/// which speaks for the account itself.
const SETUP_KEY_ID: &str = "AKIDTEST";

/// The awsQuery API versions of the two query services driven below.
const IAM_API_VERSION: &str = "2010-05-08";
const STS_API_VERSION: &str = "2011-06-15";

/// The service shapes the two Amazon Cognito models bind their `X-Amz-Target` to.
const IDENTITY_TARGET: &str = "AWSCognitoIdentityService";
const IDP_TARGET: &str = "AWSCognitoIdentityProviderService";

/// The issuer of an identity pool's own tokens, and the `Federated` principal a role's trust
/// policy names to admit one.
const COGNITO_IDENTITY_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The developer-defined attribute the pool maps onto a principal tag, and the tag key it is
/// mapped onto — the key the role's document is conditioned on.
const TENANT_SCHEMA_NAME: &str = "tenant";
const TENANT_ATTRIBUTE: &str = "custom:tenant";
const TENANT_TAG: &str = "tenant";

/// The value the document admits, and the two values it does not: a second tenant, and one
/// spelled outside ASCII — a tag value is text, so what the clause compares is the attribute's
/// text whatever script it is written in.
const ALLOWED_TENANT: &str = "tenant-a";
const OTHER_TENANT: &str = "tenant-b";
const UNICODE_TENANT: &str = "équipe-café";

/// The IAM actions this suite is about: the one the role's document gates, and the two its
/// trust policy must grant for a TAGGED web-identity assume.
const DESCRIBE_ACTION: &str = "cognito-idp:DescribeUserPool";
const ASSUME_ACTION: &str = "sts:AssumeRoleWithWebIdentity";
const TAG_SESSION_ACTION: &str = "sts:TagSession";

/// The error class an unauthorized call to the user-pool API is refused with, and the status
/// this `awsJson1_1` endpoint answers every refusal of the caller under.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 400;

/// The password the user signs in with.
const PASSWORD: &str = "Passw0rd!2026";

/// What one call answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// One element's text with the serializer's escaping undone — the suite's one reader of an
    /// awsQuery answer ([`crate::query_wire::elements`]).
    fn element(&self, name: &str) -> Option<String> {
        crate::query_wire::elements(&self.text(), name)
            .into_iter()
            .next()
    }
}

/// How a request is signed: for the service whose signing name it names, with the key id it
/// carries, or with no credential scope at all — which is how an SDK sends an operation whose
/// model lists no auth scheme.
#[derive(Clone, Copy, Debug)]
enum Signing<'a> {
    As {
        signing_name: &'a str,
        access_key_id: &'a str,
    },
    Anonymous,
}

/// A SETUP call's signing: the account's own key id, for `signing_name`.
fn as_setup(signing_name: &str) -> Signing<'_> {
    Signing::As {
        signing_name,
        access_key_id: SETUP_KEY_ID,
    }
}

/// Dispatch one request, addressed and signed as `signing` says.
fn dispatch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing: Signing<'_>,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: bytes::Bytes,
) -> Answer {
    let host = match signing {
        Signing::As { signing_name, .. } => format!("{signing_name}.{REGION}.amazonaws.com"),
        Signing::Anonymous => EMULATOR_HOST.to_string(),
    };
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host.clone());
    if let Signing::As {
        signing_name,
        access_key_id,
    } = signing
    {
        // The signature is never checked: this router runs with authentication off. What the
        // scope carries is the key id a handler reads the calling principal from.
        builder = builder.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={access_key_id}/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        );
    }
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(body).expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One awsJson1_1 call to `target`, signed as `signing` says.
fn rpc(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing: Signing<'_>,
    target: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        signing,
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", target),
        ],
        bytes::Bytes::from(body.to_string()),
    )
}

/// One awsQuery call, with every component percent-encoded so a policy document travels
/// verbatim.
fn query(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing: Signing<'_>,
    api_version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> Answer {
    let mut body = format!("Action={action}&Version={api_version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    dispatch(
        router,
        runtime,
        signing,
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        bytes::Bytes::from(body),
    )
}

/// Assert one setup call was served, naming it in the panic.
fn served(answer: &Answer, what: &str) -> Value {
    assert_eq!(
        answer.status,
        200,
        "setup: {what} must be served, got {} with {:?}",
        answer.status,
        answer.text()
    );
    answer.json()
}

/// The trust policy of the role the identity pool vends sessions of: the `Federated` Cognito
/// Identity principal, the web-identity assume, the `sts:TagSession` permission a TAGGED assume
/// needs beside it ("To pass session tags, the principal must have the `sts:TagSession`
/// permission", `AssumeRole$Tags`), and the `:aud` condition restricting the assume to the
/// users of this identity pool.
fn pool_trust_policy(pool_id: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Federated": COGNITO_IDENTITY_PROVIDER},
            "Action": [ASSUME_ACTION, TAG_SESSION_ACTION],
            "Condition": {"StringEquals": {
                format!("{COGNITO_IDENTITY_PROVIDER}:aud"): pool_id,
            }},
        }],
    })
    .to_string()
}

/// The ONE document in force on that role: the pool read, on the pool's own ARN, only for a
/// session whose mapped tag carries the admitted value. It never changes while the legs change
/// the user's attribute, so what it grants is decided by the tags each session carries.
fn tag_gated_document(user_pool_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": DESCRIBE_ACTION,
            "Resource": user_pool_arn,
            "Condition": {"StringEquals": {
                format!("aws:PrincipalTag/{TENANT_TAG}"): ALLOWED_TENANT,
            }},
        }],
    })
    .to_string()
}

/// One credential the vend handed back: the key id a later call signs with, and the
/// assumed-role session ARN `sts:GetCallerIdentity` reports for it — what a refusal of that
/// call must blame.
struct Vended {
    access_key_id: String,
    arn: String,
}

/// The federated estate a vend is made against.
struct Estate {
    user_pool_id: String,
    client_id: String,
    provider_name: String,
    pool_id: String,
    username: String,
}

/// Sign the user in, exchange its token for an identity of the pool and vend credentials for
/// it: a FRESH sign-in and a FRESH vend, so the tags the session carries are the ones the map
/// and the attribute in force at THIS vend resolve to. Answers the credential, with the
/// principal the token service reports for it.
fn vend(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    estate: &Estate,
    case: &str,
) -> Vended {
    let signed_in = rpc(
        router,
        runtime,
        as_setup("cognito-idp"),
        &format!("{IDP_TARGET}.AdminInitiateAuth"),
        &json!({
            "UserPoolId": &estate.user_pool_id,
            "ClientId": &estate.client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": {"USERNAME": &estate.username, "PASSWORD": PASSWORD},
        }),
    );
    assert_eq!(
        signed_in.status,
        200,
        "{case}: the sign-in must be served, got {} with {:?}",
        signed_in.status,
        signed_in.text()
    );
    let id_token = signed_in.json()["AuthenticationResult"]["IdToken"]
        .as_str()
        .unwrap_or_else(|| panic!("{case}: the sign-in issues an IdToken"))
        .to_string();
    let logins = json!({&estate.provider_name: &id_token});

    let identity = rpc(
        router,
        runtime,
        Signing::Anonymous,
        &format!("{IDENTITY_TARGET}.GetId"),
        &json!({"IdentityPoolId": &estate.pool_id, "Logins": &logins}),
    );
    assert_eq!(
        identity.status,
        200,
        "{case}: GetId must be served, got {} with {:?}",
        identity.status,
        identity.text()
    );
    let identity_id = identity.json()["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("{case}: GetId reports an IdentityId"))
        .to_string();

    // The vend itself must SETTLE — served, with a credential — rather than leaving the caller
    // to retry: a pool naming a role its trust policy admits a tagged assume by is a pool the
    // exchange can be performed for.
    let vended = rpc(
        router,
        runtime,
        Signing::Anonymous,
        &format!("{IDENTITY_TARGET}.GetCredentialsForIdentity"),
        &json!({"IdentityId": &identity_id, "Logins": &logins}),
    );
    assert_eq!(
        vended.status,
        200,
        "{case}: the vend must be served, got {} with {:?}",
        vended.status,
        vended.text()
    );
    let access_key_id = vended.json()["Credentials"]["AccessKeyId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !access_key_id.is_empty(),
        "{case}: the vend must carry an AccessKeyId, got {:?}",
        vended.text()
    );

    // Who that credential speaks for, read from the token service itself rather than spelled
    // out here: it is the principal the refusal of a call it signs names.
    let who = query(
        router,
        runtime,
        Signing::As {
            signing_name: "sts",
            access_key_id: &access_key_id,
        },
        STS_API_VERSION,
        "GetCallerIdentity",
        &[],
    );
    assert_eq!(
        who.status,
        200,
        "{case}: GetCallerIdentity under the vended credential must be served, got {} with {:?}",
        who.status,
        who.text()
    );
    let arn = who
        .element("Arn")
        .unwrap_or_else(|| panic!("{case}: GetCallerIdentity reports the session's Arn"));
    Vended {
        access_key_id,
        arn,
    }
}

/// Set the mapped attribute of the estate's user to `value`, so the NEXT sign-in's token
/// carries that claim.
fn set_attribute(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    estate: &Estate,
    value: &str,
    case: &str,
) {
    let updated = rpc(
        router,
        runtime,
        as_setup("cognito-idp"),
        &format!("{IDP_TARGET}.AdminUpdateUserAttributes"),
        &json!({
            "UserPoolId": &estate.user_pool_id,
            "Username": &estate.username,
            "UserAttributes": [{"Name": TENANT_ATTRIBUTE, "Value": value}],
        }),
    );
    assert_eq!(
        updated.status,
        200,
        "{case}: AdminUpdateUserAttributes must be served, got {} with {:?}",
        updated.status,
        updated.text()
    );
}

/// The tag-gated read, signed with one vended credential: served the pool it addressed, or
/// refused with the message IAM states for a request no identity-based policy allows.
fn assert_read(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    credential: &Vended,
    estate: &Estate,
    user_pool_arn: &str,
    expect_served: bool,
    case: &str,
) {
    let answer = rpc(
        router,
        runtime,
        Signing::As {
            signing_name: "cognito-idp",
            access_key_id: &credential.access_key_id,
        },
        &format!("{IDP_TARGET}.DescribeUserPool"),
        &json!({"UserPoolId": &estate.user_pool_id}),
    );
    if expect_served {
        assert_eq!(
            answer.status,
            200,
            "{case}: the tag-gated read must be served, got {} with {:?}",
            answer.status,
            answer.text()
        );
        assert_eq!(
            answer.json()["UserPool"]["Arn"].as_str(),
            Some(user_pool_arn),
            "{case}: the read must answer the pool it addressed, got {:?}",
            answer.text()
        );
        return;
    }
    let body = answer.json();
    assert_eq!(
        (answer.status, body["__type"].as_str().unwrap_or_default()),
        (ACCESS_DENIED_STATUS, ACCESS_DENIED),
        "{case}: the tag-gated read must be refused {ACCESS_DENIED}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    let expected = format!(
        "User: {} is not authorized to perform: {DESCRIBE_ACTION} on resource: {user_pool_arn} \
         because no identity-based policy allows the {DESCRIBE_ACTION} action",
        credential.arn
    );
    let actual = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        actual, expected,
        "{case}: expected {expected:?}, got {actual:?}"
    );
}

/// RULE: a user attribute mapped onto a principal tag governs what the credentials vended for
/// that user's identity may do — served while the attribute equals the admitted value, refused
/// once it changed, and served again once it is restored — while a session vended EARLIER keeps
/// the tags its own assume attached.
#[test]
fn a_mapped_user_attribute_gates_the_vended_sessions_user_pool_read() {
    std::thread::Builder::new()
        .name("cognito-principal-tag-gated-pool-read".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            const ROLE_NAME: &str = "xsvc-cognito-tag-gated-pool-reader";
            const POLICY_NAME: &str = "tag-gated-pool-read";
            const USERNAME: &str = "abac-user";

            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            // The user pool declaring the attribute the mapping reads, its app client, and the
            // one user that signs in.
            let created = served(
                &rpc(
                    &router,
                    &runtime,
                    as_setup("cognito-idp"),
                    &format!("{IDP_TARGET}.CreateUserPool"),
                    &json!({
                        "PoolName": "xsvc-tag-gated-users",
                        "Schema": [{
                            "Name": TENANT_SCHEMA_NAME,
                            "AttributeDataType": "String",
                            "Mutable": true,
                        }],
                    }),
                ),
                "CreateUserPool",
            );
            let user_pool_id = created["UserPool"]["Id"]
                .as_str()
                .expect("CreateUserPool reports the pool's Id")
                .to_string();
            let user_pool_arn = created["UserPool"]["Arn"]
                .as_str()
                .expect("CreateUserPool reports the pool's Arn")
                .to_string();
            let client = served(
                &rpc(
                    &router,
                    &runtime,
                    as_setup("cognito-idp"),
                    &format!("{IDP_TARGET}.CreateUserPoolClient"),
                    &json!({
                        "UserPoolId": &user_pool_id,
                        "ClientName": "xsvc-tag-gated-app",
                        "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH"],
                    }),
                ),
                "CreateUserPoolClient",
            );
            let client_id = client["UserPoolClient"]["ClientId"]
                .as_str()
                .expect("CreateUserPoolClient reports a ClientId")
                .to_string();
            for (operation, request) in [
                (
                    "AdminCreateUser",
                    json!({
                        "UserPoolId": &user_pool_id,
                        "Username": USERNAME,
                        "UserAttributes": [{"Name": TENANT_ATTRIBUTE, "Value": ALLOWED_TENANT}],
                    }),
                ),
                (
                    "AdminSetUserPassword",
                    json!({
                        "UserPoolId": &user_pool_id,
                        "Username": USERNAME,
                        "Password": PASSWORD,
                        "Permanent": true,
                    }),
                ),
            ] {
                served(
                    &rpc(
                        &router,
                        &runtime,
                        as_setup("cognito-idp"),
                        &format!("{IDP_TARGET}.{operation}"),
                        &request,
                    ),
                    operation,
                );
            }
            let provider_name = format!("cognito-idp.{REGION}.amazonaws.com/{user_pool_id}");

            // The identity pool federating that app client.
            let pool = served(
                &rpc(
                    &router,
                    &runtime,
                    as_setup("cognito-identity"),
                    &format!("{IDENTITY_TARGET}.CreateIdentityPool"),
                    &json!({
                        "IdentityPoolName": "xsvc-tag-gated-pool-read",
                        "AllowUnauthenticatedIdentities": false,
                        "CognitoIdentityProviders": [
                            {"ProviderName": &provider_name, "ClientId": &client_id},
                        ],
                    }),
                ),
                "CreateIdentityPool",
            );
            let pool_id = pool["IdentityPoolId"]
                .as_str()
                .expect("CreateIdentityPool reports an IdentityPoolId")
                .to_string();

            // The role the pool vends sessions of, its trust policy and the one tag-gated
            // document in force on it.
            let role = query(
                &router,
                &runtime,
                as_setup("iam"),
                IAM_API_VERSION,
                "CreateRole",
                &[
                    ("RoleName", ROLE_NAME),
                    ("AssumeRolePolicyDocument", &pool_trust_policy(&pool_id)),
                ],
            );
            assert_eq!(
                role.status,
                200,
                "setup: CreateRole must be served, got {} with {:?}",
                role.status,
                role.text()
            );
            let role_arn = role
                .element("Arn")
                .expect("CreateRole reports the role's Arn");
            let written = query(
                &router,
                &runtime,
                as_setup("iam"),
                IAM_API_VERSION,
                "PutRolePolicy",
                &[
                    ("RoleName", ROLE_NAME),
                    ("PolicyName", POLICY_NAME),
                    ("PolicyDocument", &tag_gated_document(&user_pool_arn)),
                ],
            );
            assert_eq!(
                written.status,
                200,
                "setup: PutRolePolicy must be served, got {} with {:?}",
                written.status,
                written.text()
            );
            served(
                &rpc(
                    &router,
                    &runtime,
                    as_setup("cognito-identity"),
                    &format!("{IDENTITY_TARGET}.SetIdentityPoolRoles"),
                    &json!({
                        "IdentityPoolId": &pool_id,
                        "Roles": {"authenticated": &role_arn},
                    }),
                ),
                "SetIdentityPoolRoles",
            );
            served(
                &rpc(
                    &router,
                    &runtime,
                    as_setup("cognito-identity"),
                    &format!("{IDENTITY_TARGET}.SetPrincipalTagAttributeMap"),
                    &json!({
                        "IdentityPoolId": &pool_id,
                        "IdentityProviderName": &provider_name,
                        "UseDefaults": false,
                        "PrincipalTags": {TENANT_TAG: TENANT_ATTRIBUTE},
                    }),
                ),
                "SetPrincipalTagAttributeMap",
            );

            let estate = Estate {
                user_pool_id,
                client_id,
                provider_name,
                pool_id,
                username: USERNAME.to_string(),
            };

            // One leg: the case, the value the mapped attribute carries at the vend, and
            // whether the read that session makes must be served.
            let legs: &[(&str, &str, bool)] = &[
                ("the attribute equals the admitted value", ALLOWED_TENANT, true),
                ("the attribute changed to another tenant", OTHER_TENANT, false),
                ("the attribute restored to the admitted value", ALLOWED_TENANT, true),
                ("the attribute changed to a value outside ASCII", UNICODE_TENANT, false),
            ];

            let mut first_served: Option<Vended> = None;
            for (case, attribute, expect_served) in legs {
                set_attribute(&router, &runtime, &estate, attribute, case);
                let credential = vend(&router, &runtime, &estate, case);
                assert_read(
                    &router,
                    &runtime,
                    &credential,
                    &estate,
                    &user_pool_arn,
                    *expect_served,
                    case,
                );
                // The session vended while the attribute was admitted keeps its tags: the
                // assume attached them, so a later change to the attribute is not a change to
                // this session.
                match &first_served {
                    None if *expect_served => first_served = Some(credential),
                    Some(earlier) => assert_read(
                        &router,
                        &runtime,
                        earlier,
                        &estate,
                        &user_pool_arn,
                        true,
                        &format!("{case}, read by the session vended first"),
                    ),
                    None => {}
                }
            }
            assert!(
                first_served.is_some(),
                "the admitted leg must have vended a session that could read"
            );
        })
        .expect("spawn the cognito-principal-tag-gated-pool-read thread")
        .join()
        .expect("a mapped user attribute must gate the vended session's user-pool read");
}
