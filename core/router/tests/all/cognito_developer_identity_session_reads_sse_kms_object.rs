// SPDX-License-Identifier: CC0-1.0

//! The DEVELOPER-authenticated leg of a Cognito-vended session, end to end: the token the
//! account's own back end mints, the credentials it is exchanged for, and what the session
//! those credentials speak for may read.
//!
//! RULE: `GetCredentialsForIdentity` honours a `Logins` entry keyed by the Cognito Identity
//! principal whenever it carries an OpenID token THIS pool issued for the identity named,
//! inside the window its issuance recorded — "If the token is for
//! cognito-identity.amazonaws.com, it will be passed through to Security Token Service with
//! the appropriate role for the token"
//! (`smithy_query(query="doc",shape="GetCredentialsForIdentityInput")`) — whichever of this
//! service's mints issued it, so the token `GetOpenIdTokenForDeveloperIdentity` hands its
//! caller back is redeemed for the credentials of a session of the role the pool resolves for
//! that authenticated exchange. The fixed sentence `Invalid login token. Not a Cognito token.`
//! stays reserved for a value presented under that same provider name that NO issuance of the
//! pool resolves.
//!
//! RULE, the half that follows from it: the credentials such an exchange answers are an
//! `sts:AssumeRoleWithWebIdentity` session of that role and nothing weaker, so a request the
//! session signs is decided by the documents in force on that role and on the resource it
//! reaches — the role's own identity policy for the read, and the object's key policy for the
//! `kms:Decrypt` that serving an SSE-KMS object's bytes performs — and by nothing about how
//! the session was obtained.
//!
//! Only a cross-service suite can pin this: the developer-identity mint and the exchange are
//! `cognito-identity`'s, the role and its policy are `iam`'s, the session is STS's, the key
//! and its policy are KMS's, and the read is S3's — five services over ONE engine, as
//! `core/router/src/lib.rs` mounts them. The `cognito-identity` crate's own
//! `developer_only_pool_vend` suite tables the exchange over the pool shapes and token
//! windows it generalises over; what only the assembled router can show is that the session
//! the exchange answers is a principal other services decide against, which is the positive
//! control a client on this path actually needs.
//!
//! The rows differ along what each rule generalises over: for the exchange, the window the
//! mint is asked for (the member's absence, each published bound of the modelled
//! `@range 1..86400`, and one in between) and the form of the developer user identifier it is
//! minted for, plus the kinds of value no issuance resolves; for the read, WHICH authority
//! decides it — the role's prefix-scoped identity policy, the key policy's
//! encryption-context-scoped grant, and both together.
//!
//! Every call goes over the wire. The exchange carries no credential scope at all (its model
//! makes auth optional, which is how a client with no credential sends it); the developer
//! mint and the setup legs carry one, on a router with request authentication off as every
//! suite in this crate runs it.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.
//!
//! The wire harness is read from the suites that already publish theirs: the dispatch, role,
//! caller-identity and XML helpers from `cognito_group_role_mapping`, and the object ARN a
//! read is decided over from `sts_session_credential_refusals`. What is local here is what no
//! sibling publishes — the developer-provider pool and its amr-conditioned role, the
//! encryption-context-scoped key policy, and the S3 dispatcher, S3 being reached by method and
//! path rather than by a target.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cognito_group_role_mapping::{
    caller_arn, ok, query, rpc, session_arn, xml_element, Answer, BOOT_STACK_SIZE,
    IAM_API_VERSION, REGION, SETUP_KEY_ID,
};
use crate::sts_session_credential_refusals::object_arn;

/// The awsJson1_1 target prefix every call to this service carries.
const IDENTITY_TARGET: &str = "AWSCognitoIdentityService";

/// The `Logins` provider name a token THIS service minted is handed back under — the Amazon
/// Cognito Identity principal. Spelled as a literal so the wire-visible name is pinned by the
/// test rather than by the code under test.
const COGNITO_IDENTITY_PROVIDER: &str = "cognito-identity.amazonaws.com";

/// The pool's own `DeveloperProviderName` — the "domain" by which Cognito refers to the users
/// of the account's own back end, which is the name the MINT's `Logins` entry is keyed by.
const DEVELOPER_PROVIDER: &str = "login.example.backend";

/// The authentication method a developer-authenticated exchange is made under, which the
/// `cognito-identity.amazonaws.com:amr` condition of the trust policy the Amazon Cognito
/// Developer Guide publishes for an authenticated role tests for.
const AUTHENTICATED_METHOD: &str = "authenticated";

/// The HTTP status this service answers every modelled client error with, whatever
/// `@httpError` the shape carries (the modelled `NotAuthorizedException` is annotated 403).
/// Which status its error envelope travels with is the identity crate's own rule, owned by its
/// `service` module and pinned by its `wire_error_envelope` suite; what THIS suite pins about a
/// refusal is the error code and the message, which is what a client branches on.
const REFUSED_STATUS: u16 = 400;

/// AWS's fixed sentence for a value presented under this service's own provider name that is
/// no Cognito token of the pool at all. Fixed text, with no part taken from the request or
/// from state, so it is spelled out here.
const NOT_A_COGNITO_TOKEN: &str = "Invalid login token. Not a Cognito token.";

/// S3's refusal of a read nothing in force granted, and the status it travels with.
const ACCESS_DENIED: &str = "AccessDenied";
const ACCESS_DENIED_STATUS: u16 = 403;

/// The encryption-context ENTRY NAME S3 binds an object's data key under, which is what a key
/// policy conditions a `kms:Decrypt` of such a key by.
const ARN_CONTEXT_ENTRY: &str = "aws:s3:arn";

/// The bucket the read legs stand up, and the three objects in it: the one the grants reach,
/// its sibling under the SAME prefix and the same key (so only the encryption context tells
/// them apart), and one outside the prefix the role's identity policy names.
const BUCKET: &str = "developer-session-reports";
const GRANTED_KEY: &str = "open/report.csv";
const SIBLING_KEY: &str = "open/sibling.csv";
const UNREACHED_KEY: &str = "closed/report.csv";

/// The two headers an SSE-KMS write names its algorithm and its key with.
const ALGORITHM_HEADER: &str = "x-amz-server-side-encryption";
const KEY_ID_HEADER: &str = "x-amz-server-side-encryption-aws-kms-key-id";
const SSE_KMS: &str = "aws:kms";

/// One identity-service target.
fn target(operation: &str) -> String {
    format!("{IDENTITY_TARGET}.{operation}")
}

/// Dispatch one S3 request, signed with `access_key_id` for S3's signing name.
///
/// S3 is reached by method and path rather than by an `X-Amz-Target`, so this suite builds
/// its own request; the signature is never checked, as this router runs with request
/// authentication off, and what the credential scope carries is the access key id the read
/// speaks for.
fn s3(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    access_key_id: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: bytes::Bytes,
) -> Answer {
    let host = format!("s3.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host.clone())
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={access_key_id}/20260101/{REGION}/s3/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        );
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

/// A role trust policy admitting the Cognito Identity principal for the pool `audience`, as
/// the Amazon Cognito Developer Guide publishes one for an AUTHENTICATED role: the audience
/// condition that keeps one pool out of another pool's role, and the
/// `cognito-identity.amazonaws.com:amr` condition that admits only an exchange made with a
/// login.
///
/// Compact and free of the characters that are significant in an
/// `application/x-www-form-urlencoded` body (`&`, `=`, `+`, `%`, space), so it needs no
/// encoding.
fn developer_trust_policy(audience: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Federated": COGNITO_IDENTITY_PROVIDER},
            "Action": "sts:AssumeRoleWithWebIdentity",
            "Condition": {
                "StringEquals": {"cognito-identity.amazonaws.com:aud": audience},
                "ForAnyValue:StringLike": {
                    "cognito-identity.amazonaws.com:amr": AUTHENTICATED_METHOD,
                },
            },
        }],
    })
    .to_string()
}

/// `iam:CreateRole` for the role an identity pool vends sessions of, with `policy` as its
/// inline identity policy when one is given, answering its ARN.
fn create_pool_role(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    role_name: &str,
    pool_id: &str,
    policy: Option<&str>,
) -> String {
    let document = developer_trust_policy(pool_id);
    let created = query(
        router,
        runtime,
        "iam",
        SETUP_KEY_ID,
        format!(
            "Action=CreateRole&Version={IAM_API_VERSION}&RoleName={role_name}\
             &AssumeRolePolicyDocument={document}"
        ),
    );
    assert_eq!(
        created.status,
        200,
        "setup: CreateRole({role_name:?}) must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
    if let Some(policy) = policy {
        let attached = query(
            router,
            runtime,
            "iam",
            SETUP_KEY_ID,
            format!(
                "Action=PutRolePolicy&Version={IAM_API_VERSION}&RoleName={role_name}\
                 &PolicyName=read-the-granted-prefix&PolicyDocument={policy}"
            ),
        );
        assert_eq!(
            attached.status,
            200,
            "setup: PutRolePolicy({role_name:?}) must succeed, got {} with {:?}",
            attached.status,
            attached.text()
        );
    }
    xml_element(&created.text(), "Arn")
}

/// `cognito-identity:CreateIdentityPool` for a pool whose only configured provider is its
/// DEVELOPER one and that admits no guest at all, answering its id.
fn create_developer_pool(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    pool_name: &str,
) -> String {
    ok(
        router,
        runtime,
        Some("cognito-identity"),
        &target("CreateIdentityPool"),
        &json!({
            "IdentityPoolName": pool_name,
            "AllowUnauthenticatedIdentities": false,
            "DeveloperProviderName": DEVELOPER_PROVIDER,
        }),
    )["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool reports an IdentityPoolId")
        .to_string()
}

/// `cognito-identity:SetIdentityPoolRoles` binding `role_arn` as the pool's authenticated
/// role — the role an exchange that presents a login resolves to.
fn set_authenticated_role(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    pool_id: &str,
    role_arn: &str,
) {
    ok(
        router,
        runtime,
        Some("cognito-identity"),
        &target("SetIdentityPoolRoles"),
        &json!({
            "IdentityPoolId": pool_id,
            "Roles": {"authenticated": role_arn},
        }),
    );
}

/// `cognito-identity:GetOpenIdTokenForDeveloperIdentity` for the developer user `identifier`,
/// asking for `token_duration` where the row carries one. Answers the `IdentityId` and the
/// `Token` the mint handed back.
///
/// SIGNED: the mint is the account's own back end calling, which holds a credential, so it is
/// sent with one — unlike the exchange below.
fn mint_developer_identity(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    pool_id: &str,
    identifier: &str,
    token_duration: Option<i64>,
) -> (String, String) {
    let mut request = json!({
        "IdentityPoolId": pool_id,
        "Logins": {DEVELOPER_PROVIDER: identifier},
    });
    if let Some(token_duration) = token_duration {
        request["TokenDuration"] = json!(token_duration);
    }
    let minted = rpc(
        router,
        runtime,
        Some("cognito-identity"),
        &target("GetOpenIdTokenForDeveloperIdentity"),
        &request,
    );
    assert_eq!(
        minted.status,
        200,
        "case {case:?}: the developer-identity mint must be served, got {} with {:?}",
        minted.status,
        minted.text()
    );
    let answered = minted.json();
    let identity_id = answered["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the mint reports an IdentityId: {answered}"))
        .to_string();
    let token = answered["Token"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the mint reports a Token: {answered}"))
        .to_string();
    assert!(
        !token.is_empty(),
        "case {case:?}: the mint must answer a non-empty Token, got {answered}"
    );
    (identity_id, token)
}

/// `cognito-identity:GetCredentialsForIdentity` for `identity_id`, presenting `presented`
/// under this service's own provider name — sent UNSIGNED, the way a client holding no
/// credential sends the exchange that is supposed to give it one.
fn exchange(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    identity_id: &str,
    presented: &str,
) -> Answer {
    rpc(
        router,
        runtime,
        None,
        &target("GetCredentialsForIdentity"),
        &json!({
            "IdentityId": identity_id,
            "Logins": {COGNITO_IDENTITY_PROVIDER: presented},
        }),
    )
}

/// The access key id of the session a served exchange answered, with every member a client
/// needs to sign with asserted present.
fn vended_access_key_id(case: &str, vended: &Value) -> String {
    let access_key_id = vended["Credentials"]["AccessKeyId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !access_key_id.is_empty(),
        "case {case:?}: the vend must carry an AccessKeyId, but the member was absent or empty"
    );
    // A client cannot sign without the session's secret and token either, so each must be
    // there — asserted by presence alone, so no secret reaches the assertion text.
    for member in ["SecretKey", "SessionToken"] {
        assert!(
            !vended["Credentials"][member]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "case {case:?}: the vended session must carry {member}, but the member was absent \
             or empty"
        );
    }
    assert!(
        vended["Credentials"]["Expiration"]
            .as_f64()
            .is_some_and(|expiration| expiration > 0.0),
        "case {case:?}: the vend must carry the instant its credentials expire, got {vended}"
    );
    access_key_id
}

/// One row of the exchange table: the window the mint is asked for and the form of the
/// developer user identifier it is minted for.
struct MintRow {
    case: &'static str,
    identifier: &'static str,
    token_duration: Option<i64>,
}

/// The windows and identifiers the exchange rule is asserted over: the member's absence, each
/// published bound of the modelled `@range 1..86400`
/// (`smithy_query(query="operation",operation="GetOpenIdTokenForDeveloperIdentity")`), and one
/// in between, against identifiers of different forms.
fn mint_rows() -> Vec<MintRow> {
    vec![
        MintRow {
            case: "no TokenDuration at all",
            identifier: "backend-user-1",
            token_duration: None,
        },
        MintRow {
            case: "the shortest window the member admits",
            identifier: "u",
            token_duration: Some(1),
        },
        MintRow {
            case: "a window in between, for an address-shaped identifier",
            identifier: "user@example.com",
            token_duration: Some(900),
        },
        MintRow {
            case: "the longest window the member admits, for a path-shaped identifier",
            identifier: "ou=people/uid=42",
            token_duration: Some(86_400),
        },
    ]
}

/// RULE: the token `GetOpenIdTokenForDeveloperIdentity` hands back is redeemed by
/// `GetCredentialsForIdentity` for the credentials of a session of the pool's authenticated
/// role, whatever window the mint was asked for and whatever identifier it was minted for —
/// and a value presented under that same provider name that no issuance of the pool resolves
/// keeps AWS's fixed refusal.
#[test]
fn a_developer_authenticated_token_is_redeemed_for_a_session_of_the_pools_role() {
    std::thread::Builder::new()
        .name("cognito-developer-identity-vend".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            let pool_id = create_developer_pool(&router, &runtime, "developer-vend-pool");
            let role_name = "developer-vend-pool-auth";
            let role_arn = create_pool_role(&router, &runtime, role_name, &pool_id, None);
            set_authenticated_role(&router, &runtime, &pool_id, &role_arn);

            // A second pool of the same shape, whose own mint is where the token of ANOTHER
            // pool comes from.
            let other_pool_id = create_developer_pool(&router, &runtime, "developer-vend-other");
            let other_role_arn = create_pool_role(
                &router,
                &runtime,
                "developer-vend-other-auth",
                &other_pool_id,
                None,
            );
            set_authenticated_role(&router, &runtime, &other_pool_id, &other_role_arn);

            for row in mint_rows() {
                let case = row.case;
                let (identity_id, token) = mint_developer_identity(
                    &router,
                    &runtime,
                    case,
                    &pool_id,
                    row.identifier,
                    row.token_duration,
                );

                let vended = exchange(&router, &runtime, &identity_id, &token);
                assert_eq!(
                    vended.status,
                    200,
                    "case {case:?}: the exchange of a token this pool minted must be served, \
                     got {} with {:?}",
                    vended.status,
                    vended.text()
                );
                let body = vended.json();
                assert_eq!(
                    body["IdentityId"].as_str(),
                    Some(identity_id.as_str()),
                    "case {case:?}: the vend must name the identity it was asked for, got {body}"
                );
                let access_key_id = vended_access_key_id(case, &body);

                // The session the vend minted, read back from the service that OWNS it: a
                // credential nothing resolves cannot pass this.
                let arn = caller_arn(&router, &runtime, case, &access_key_id);
                assert_eq!(
                    arn,
                    session_arn(role_name),
                    "case {case:?}: expected a session of {role_name}, got {arn}"
                );
            }

            // The complement: under that same provider name, a value NO issuance of this pool
            // resolves buys nothing and carries AWS's fixed sentence for a value that is no
            // Cognito token of this pool.
            let (identity_id, own_token) = mint_developer_identity(
                &router,
                &runtime,
                "the pool's own mint",
                &pool_id,
                "backend-user-2",
                Some(900),
            );
            let (_, foreign_token) = mint_developer_identity(
                &router,
                &runtime,
                "another pool's mint",
                &other_pool_id,
                "backend-user-2",
                Some(900),
            );
            let unresolved: Vec<(&str, String)> = vec![
                (
                    "the developer user identifier the identity is registered under",
                    "backend-user-2".to_string(),
                ),
                (
                    "an opaque credential of the caller's own back end",
                    "an-opaque-backend-token".to_string(),
                ),
                (
                    "a token another identity pool's mint handed back",
                    foreign_token,
                ),
            ];
            for (case, presented) in &unresolved {
                let refused = exchange(&router, &runtime, &identity_id, presented);
                assert_eq!(
                    refused.status,
                    REFUSED_STATUS,
                    "case {case:?}: expected HTTP {REFUSED_STATUS} for a refused exchange, got \
                     {} with {:?}",
                    refused.status,
                    refused.text()
                );
                let body = refused.json();
                let code = body["__type"].as_str().unwrap_or_default();
                assert!(
                    code.ends_with("NotAuthorizedException"),
                    "case {case:?}: expected NotAuthorizedException, got {code:?} in {body}"
                );
                let message = body["message"]
                    .as_str()
                    .or_else(|| body["Message"].as_str())
                    .unwrap_or_default();
                assert_eq!(
                    message, NOT_A_COGNITO_TOKEN,
                    "case {case:?}: expected the fixed sentence {NOT_A_COGNITO_TOKEN:?}, got \
                     {message:?}"
                );
                assert!(
                    body.get("Credentials").is_none(),
                    "case {case:?}: a refused exchange vends nothing, got {body}"
                );
            }

            // The control: the pool's OWN token, presented for that same identity, is served —
            // so each row above was refused for the value it presented and not for the pool,
            // the identity or the role.
            let served = exchange(&router, &runtime, &identity_id, &own_token);
            assert_eq!(
                served.status,
                200,
                "the control: the pool's own token must be exchanged, got {} with {:?}",
                served.status,
                served.text()
            );
            let arn = caller_arn(
                &router,
                &runtime,
                "the control",
                &vended_access_key_id("the control", &served.json()),
            );
            assert_eq!(
                arn,
                session_arn(role_name),
                "the control: expected a session of {role_name}, got {arn}"
            );
        })
        .expect("spawn the developer-identity vend thread")
        .join()
        .expect("a developer-identity token must be redeemed for a session of the pool's role");
}

/// `kms:CreateKey` carrying `policy` as the key's own key policy, answering its key id.
///
/// The document is the one UNDER TEST: it names the role the case is about and need not leave
/// the creating caller a path to a later `kms:PutKeyPolicy`, which KMS's policy-lockout safety
/// check otherwise requires — so the key is created the way the KMS model provides for.
fn create_key_with_policy(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    policy: &str,
) -> String {
    ok(
        router,
        runtime,
        Some("kms"),
        "TrentService.CreateKey",
        &json!({
            "Description": "the CMK whose policy decides the vended session's read",
            "Policy": policy,
            "BypassPolicyLockoutSafetyCheck": true,
        }),
    )["KeyMetadata"]["KeyId"]
        .as_str()
        .expect("CreateKey reports a KeyId")
        .to_string()
}

/// A key policy granting `kms:Decrypt` to `role_arn`, scoped to `context` when the case
/// scopes it — beside the statement every manageable key carries, which delegates every other
/// decision to this account's own identity-based policies.
fn key_policy(role_arn: &str, context: Option<&str>) -> String {
    let account = engine::emulator_account_id();
    let mut grant = json!({
        "Effect": "Allow",
        "Principal": {"AWS": role_arn},
        "Action": "kms:Decrypt",
        "Resource": "*",
    });
    if let Some(context) = context {
        grant["Condition"] = json!({
            "StringEquals": {
                format!("kms:EncryptionContext:{ARN_CONTEXT_ENTRY}"): context,
            },
        });
    }
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "EnableIAMUserPermissions",
                "Effect": "Allow",
                "Principal": {"AWS": format!("arn:aws:iam::{account}:root")},
                "Action": "kms:*",
                "Resource": "*",
            },
            grant,
        ],
    })
    .to_string()
}

/// `kms:PutKeyPolicy`, rewriting the key's policy between the legs that read under it.
fn put_key_policy(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    key_id: &str,
    policy: &str,
) {
    ok(
        router,
        runtime,
        Some("kms"),
        "TrentService.PutKeyPolicy",
        &json!({
            "KeyId": key_id,
            "Policy": policy,
            "BypassPolicyLockoutSafetyCheck": true,
        }),
    );
}

/// `s3:CreateBucket`, and one SSE-KMS `s3:PutObject` under `key_id`: the setup legs, signed
/// with this process's own fixture credential rather than with any vended session.
fn create_bucket(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, bucket: &str) {
    let created = s3(
        router,
        runtime,
        SETUP_KEY_ID,
        "PUT",
        &format!("/{bucket}"),
        &[("content-type", "application/xml")],
        bytes::Bytes::new(),
    );
    assert_eq!(
        created.status,
        200,
        "setup: CreateBucket({bucket:?}) must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
}

fn put_sse_kms_object(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    bucket: &str,
    key: &str,
    key_id: &str,
    payload: &str,
) {
    let written = s3(
        router,
        runtime,
        SETUP_KEY_ID,
        "PUT",
        &format!("/{bucket}/{key}"),
        &[(ALGORITHM_HEADER, SSE_KMS), (KEY_ID_HEADER, key_id)],
        bytes::Bytes::from(payload.to_string()),
    );
    assert_eq!(
        written.status,
        200,
        "setup: the SSE-KMS write of {key:?} must succeed, got {} with {:?}",
        written.status,
        written.text()
    );
}

/// What a row expects of one read the vended session signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expected {
    Served,
    Refused,
}

/// One read row: the object the session asks for, which authority decides it, and what the
/// session must then be answered.
struct ReadRow {
    case: &'static str,
    key: &'static str,
    expected: Expected,
}

#[test]
fn a_developer_authenticated_sessions_read_is_decided_by_the_documents_in_force() {
    std::thread::Builder::new()
        .name("cognito-developer-identity-read".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            // The pool and the role a developer-authenticated exchange of it resolves to. The
            // role's identity policy reaches the objects under ONE prefix and carries no
            // `kms:Decrypt` of its own, so what decides a read inside that prefix is the
            // object's KEY policy and what decides one outside it is the role's own document.
            let pool_id = create_developer_pool(&router, &runtime, "developer-read-pool");
            let role_name = "developer-read-pool-auth";
            let granted_prefix = format!("arn:aws:s3:::{BUCKET}/open/*");
            let role_policy = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Action": "s3:GetObject",
                    "Resource": granted_prefix,
                }],
            })
            .to_string();
            let role_arn = create_pool_role(
                &router,
                &runtime,
                role_name,
                &pool_id,
                Some(&role_policy),
            );
            set_authenticated_role(&router, &runtime, &pool_id, &role_arn);

            // The key, whose grant to that role is scoped to the encryption context of ONE
            // object, and the three objects stored under it.
            let scoped_to = object_arn(BUCKET, GRANTED_KEY);
            let key_id =
                create_key_with_policy(&router, &runtime, &key_policy(&role_arn, Some(&scoped_to)));
            create_bucket(&router, &runtime, BUCKET);
            let payloads = [
                (GRANTED_KEY, "the bytes the grant reaches"),
                (SIBLING_KEY, "the bytes beside them"),
                (UNREACHED_KEY, "the bytes outside the prefix"),
            ];
            for (key, payload) in payloads {
                put_sse_kms_object(&router, &runtime, BUCKET, key, &key_id, payload);
            }

            // The session every read below is signed with: one developer-authenticated
            // exchange, nothing more.
            let (identity_id, token) = mint_developer_identity(
                &router,
                &runtime,
                "the session under test",
                &pool_id,
                "backend-reader",
                Some(900),
            );
            let vended = exchange(&router, &runtime, &identity_id, &token);
            assert_eq!(
                vended.status,
                200,
                "the developer-authenticated exchange must be served, got {} with {:?}",
                vended.status,
                vended.text()
            );
            let access_key_id = vended_access_key_id("the session under test", &vended.json());
            let arn = caller_arn(&router, &runtime, "the session under test", &access_key_id);
            assert_eq!(
                arn,
                session_arn(role_name),
                "the session must speak for {role_name}, got {arn}"
            );

            // (what decides this read, the object, the answer owed)
            let rows = vec![
                ReadRow {
                    case: "the object the role's prefix reaches and the key's grant is scoped \
                           to",
                    key: GRANTED_KEY,
                    expected: Expected::Served,
                },
                ReadRow {
                    case: "its sibling under the same prefix, outside the grant's encryption \
                           context",
                    key: SIBLING_KEY,
                    expected: Expected::Refused,
                },
                ReadRow {
                    case: "an object outside the prefix the role's identity policy names",
                    key: UNREACHED_KEY,
                    expected: Expected::Refused,
                },
            ];
            for row in &rows {
                assert_read(&router, &runtime, &access_key_id, row, &payloads);
            }

            // The one call that changes a decision: the key policy now grants the role the
            // decrypt for every context, so the sibling's read is served at the very next
            // attempt — while the object outside the role's own prefix stays refused, which is
            // what shows each refusal above was the authority the row names and not the
            // session.
            put_key_policy(
                &router,
                &runtime,
                &key_id,
                &key_policy(&role_arn, None),
            );
            for row in [
                ReadRow {
                    case: "the sibling, once the key policy grants the role unconditionally",
                    key: SIBLING_KEY,
                    expected: Expected::Served,
                },
                ReadRow {
                    case: "the object outside the prefix, which no key policy reaches",
                    key: UNREACHED_KEY,
                    expected: Expected::Refused,
                },
            ] {
                assert_read(&router, &runtime, &access_key_id, &row, &payloads);
            }
        })
        .expect("spawn the developer-identity read thread")
        .join()
        .expect("a developer-authenticated session's read must follow the documents in force");
}

/// Drive one read the vended session signs and assert the answer the row expects.
fn assert_read(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    access_key_id: &str,
    row: &ReadRow,
    payloads: &[(&str, &str)],
) {
    let case = row.case;
    let payload = payloads
        .iter()
        .find(|(key, _)| *key == row.key)
        .map(|(_, payload)| *payload)
        .unwrap_or_else(|| panic!("case {case:?}: {} is one of the stored objects", row.key));
    let read = s3(
        router,
        runtime,
        access_key_id,
        "GET",
        &format!("/{BUCKET}/{}", row.key),
        &[],
        bytes::Bytes::new(),
    );
    match row.expected {
        Expected::Served => {
            assert_eq!(
                read.status,
                200,
                "case {case:?}: the read must be served, got {} with {:?}",
                read.status,
                read.text()
            );
            assert_eq!(
                read.text(),
                payload,
                "case {case:?}: the served read must answer the stored bytes, got {:?}",
                read.text()
            );
        }
        Expected::Refused => {
            assert_eq!(
                read.status,
                ACCESS_DENIED_STATUS,
                "case {case:?}: the read must be refused with HTTP {ACCESS_DENIED_STATUS}, got \
                 {} with {:?}",
                read.status,
                read.text()
            );
            let answered = read.text();
            assert_eq!(
                xml_element(&answered, "Code"),
                ACCESS_DENIED,
                "case {case:?}: the refusal must carry S3's {ACCESS_DENIED} code, got \
                 {answered:?}"
            );
            assert!(
                !answered.contains(payload),
                "case {case:?}: a refused read must carry none of the object's bytes, got \
                 {answered:?}"
            );
        }
    }
}
