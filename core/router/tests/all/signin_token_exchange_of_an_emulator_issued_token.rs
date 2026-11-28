// SPDX-License-Identifier: CC0-1.0

//! The SignIn token exchange acts on a token THIS EMULATOR issued, across two services on
//! one engine.
//!
//! RULE: `signin:CreateOAuth2TokenWithTokenExchange` is modelled anonymous — it lists no
//! auth scheme, so nothing before the handler authenticates its caller — so what the
//! exchange acts on has to authenticate the request itself: it mints an access token only
//! for a presented token this emulator can VOUCH for, which is one it issued. The evidence
//! is the issuance registry the service that minted the token wrote
//! (`cognito-identity:GetOpenIdToken` here), in place of the issuer's published verification
//! key, which this emulator fetches from nowhere. A value no issuance covers — a well-formed
//! JSON Web Token a caller signed itself, which is every token an outside issuer signed as
//! far as this emulator can tell — is refused with the modelled `InvalidGrantException`, and
//! nothing is minted for it.
//!
//! Only a cross-service suite can pin this: the token is minted by Amazon Cognito Identity,
//! and the exchange plus the introspection that reads the minted token back are SignIn's —
//! two services over ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every signed call below is signed for.
const REGION: &str = "us-east-1";

/// The emulator's own address: an address, so the `Host` header names no service — the shape
/// an unsigned request from a client pointed at this emulator has.
const EMULATOR_HOST: &str = "127.0.0.1:9297";

/// The access key id every signed setup call carries.
const SETUP_KEY_ID: &str = "AKIDTEST";

/// SignIn's token-exchange route, and the introspection route that reads a minted token
/// back (`smithy_query(query="digest")` on the signin model).
const TOKEN_EXCHANGE_PATH: &str = "/v1/token?x-amz-oauth-token-method=token-exchange";
const INTROSPECT_PATH: &str = "/v1/introspect?x-amz-client-auth-method=iam";

/// The RFC 8693 grant of `TokenExchangeGrantType`, the one subject-token type that exchange
/// reads, and the type it reports for the token it issued.
const TOKEN_EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const JWT_SUBJECT_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";
const ISSUED_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

/// The resource the exchanged token is scoped to: a service principal, as that grant's
/// `resource` documents ("Must be a service principal. Example: "glue.amazonaws.com"").
const RESOURCE: &str = "glue.amazonaws.com";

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

    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> String {
        self.json()["__type"]
            .as_str()
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }
}

/// Dispatch one `POST path` request, signed for `signing_name` or UNSIGNED when that is
/// `None` — which is how a client sends an operation whose model lists no auth scheme.
fn dispatch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: Option<&str>,
    path: &str,
    headers: &[(&str, &str)],
    body: bytes::Bytes,
) -> Answer {
    let host = match signing_name {
        Some(name) => format!("{name}.{REGION}.amazonaws.com"),
        None => EMULATOR_HOST.to_string(),
    };
    let mut builder = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}{path}"))
        .header("host", host.clone());
    if let Some(signing_name) = signing_name {
        // The signature is never checked: this router runs with authentication off. What
        // the scope carries is the key id and the Region a handler reads.
        builder = builder.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={SETUP_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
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

/// One `awsJson1_1` call to `target` — Amazon Cognito Identity's wire form.
fn rpc(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: Option<&str>,
    target: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        signing_name,
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", target),
        ],
        bytes::Bytes::from(body.to_string()),
    )
}

/// One `restJson1` call to SignIn's `path`.
fn signin(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: Option<&str>,
    path: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        signing_name,
        path,
        &[("content-type", "application/json")],
        bytes::Bytes::from(body.to_string()),
    )
}

/// `cognito-identity:CreateIdentityPool`, answering the pool's id.
fn create_pool(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    pool_name: &str,
) -> String {
    let created = rpc(
        router,
        runtime,
        Some("cognito-identity"),
        "AWSCognitoIdentityService.CreateIdentityPool",
        &json!({"IdentityPoolName": pool_name, "AllowUnauthenticatedIdentities": true}),
    );
    assert_eq!(
        created.status,
        200,
        "setup: CreateIdentityPool({pool_name:?}) must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
    created.json()["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool reports an IdentityPoolId")
        .to_string()
}

/// An unsigned `GetId`, answering the identity it minted.
fn get_id(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, pool_id: &str) -> String {
    let minted = rpc(
        router,
        runtime,
        None,
        "AWSCognitoIdentityService.GetId",
        &json!({"IdentityPoolId": pool_id}),
    );
    assert_eq!(
        minted.status,
        200,
        "setup: an unsigned GetId must be served, got {} with {:?}",
        minted.status,
        minted.text()
    );
    minted.json()["IdentityId"]
        .as_str()
        .expect("GetId reports an IdentityId")
        .to_string()
}

/// An unsigned `GetOpenIdToken`, answering the web identity token this emulator issued for
/// the identity.
fn open_id_token(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    identity_id: &str,
) -> String {
    let issued = rpc(
        router,
        runtime,
        None,
        "AWSCognitoIdentityService.GetOpenIdToken",
        &json!({"IdentityId": identity_id}),
    );
    assert_eq!(
        issued.status,
        200,
        "setup: an unsigned GetOpenIdToken must be served, got {} with {:?}",
        issued.status,
        issued.text()
    );
    issued.json()["Token"]
        .as_str()
        .expect("GetOpenIdToken reports a Token")
        .to_string()
}

/// The exchange request presenting `subject_token`.
fn exchange_of(subject_token: &str) -> Value {
    json!({
        "grant_type": TOKEN_EXCHANGE_GRANT,
        "subject_token": subject_token,
        "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
        "resource": RESOURCE,
    })
}

#[test]
fn the_signin_token_exchange_acts_on_a_token_this_emulator_issued() {
    std::thread::Builder::new()
        .name("signin-token-exchange-issued-token".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            let pool = create_pool(&router, &runtime, "signin-token-exchange");
            let identity_id = get_id(&router, &runtime, &pool);
            let issued = open_id_token(&router, &runtime, &identity_id);

            // The served leg: a token this emulator issued, presented UNSIGNED, as the
            // client of an operation that lists no auth scheme sends it.
            let exchanged = signin(
                &router,
                &runtime,
                None,
                TOKEN_EXCHANGE_PATH,
                &exchange_of(&issued),
            );
            let answered = exchanged.json();
            assert_eq!(
                exchanged.status, 200,
                "the exchange of a token this emulator issued must be served, got {} with \
                 {:?}",
                exchanged.status,
                exchanged.text()
            );
            assert_eq!(
                (
                    answered["token_type"].as_str(),
                    answered["issued_token_type"].as_str()
                ),
                (Some("Bearer"), Some(ISSUED_ACCESS_TOKEN_TYPE)),
                "the exchange reports the token type it minted, got {answered:?}"
            );
            let minted = answered["access_token"]
                .as_str()
                .unwrap_or_else(|| panic!("the exchange reports an access_token, got {answered:?}"))
                .to_string();
            let lifetime = answered["expires_in"].as_i64().unwrap_or_default();
            assert!(
                (1..=3600).contains(&lifetime),
                "the lifetime is the minimum of the presented token's validity and an hour, \
                 got {lifetime}"
            );

            // The minted token is a token of SignIn's own: its introspection reports it as
            // active and scoped to the resource the grant named, so what the exchange
            // answered is backed by the record it wrote.
            let claims = signin(
                &router,
                &runtime,
                Some("signin"),
                INTROSPECT_PATH,
                &json!({"token": minted}),
            );
            let reported = claims.json();
            assert_eq!(
                (
                    claims.status,
                    reported["active"].as_bool(),
                    reported["aud"].as_str()
                ),
                (200, Some(true), Some(RESOURCE)),
                "the minted token must introspect as active and scoped to the resource, got \
                 {} with {reported:?}",
                claims.status
            );
            let session = reported["signin_session"]
                .as_str()
                .unwrap_or_else(|| panic!("the minted token names its sign-in session, got {reported:?}"))
                .to_string();

            // And the refused leg: the same token with one character more in its signature
            // segment is still a well-formed compact JWS, and no issuance of this emulator
            // covers it — so it is a grant the exchange cannot act on, and it mints nothing.
            let forged = format!("{issued}x");
            let refused = signin(
                &router,
                &runtime,
                None,
                TOKEN_EXCHANGE_PATH,
                &exchange_of(&forged),
            );
            assert_eq!(
                (refused.status, refused.error_code().as_str()),
                (400, "InvalidGrantException"),
                "a token no issuance of this emulator covers must be refused, got {} with \
                 {:?}",
                refused.status,
                refused.text()
            );

            // Nothing was minted for it: the only session of the caller is still the one the
            // served exchange opened.
            let sessions = signin(
                &router,
                &runtime,
                Some("signin"),
                "/list-sessions",
                &json!({}),
            );
            let listed = sessions.json();
            let arns: Vec<&str> = listed["items"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item["sessionArn"].as_str().unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                (sessions.status, arns),
                (200, vec![session.as_str()]),
                "the refused exchange must have opened no session, got {} with {listed:?}",
                sessions.status
            );
        })
        .expect("the sized thread starts")
        .join()
        .expect("the suite's thread does not panic");
}
