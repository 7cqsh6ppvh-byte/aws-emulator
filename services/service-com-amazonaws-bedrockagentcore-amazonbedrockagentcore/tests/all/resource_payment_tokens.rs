// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the AgentCore identity plane's `GetResourcePaymentToken`.
//!
//! The rule under test: the call is answered from the PAYMENT CREDENTIAL PROVIDER the account
//! holds and from the request the token authorizes — never from the bytes of the request alone.
//! The vendor of the held provider decides which member of `paymentTokenRequest` may be
//! carried, and each token is produced from the credentials that provider keeps, read out of
//! the Secrets Manager secrets they live in:
//!
//! * a Coinbase Developer Platform provider answers the bearer token its API is called with,
//!   signed with the Ed25519 API key secret the provider stored, and — for a request asking for
//!   one — the wallet authentication token, signed with its P-256 wallet secret;
//! * a Privy provider answers the HTTP Basic credential over its app and app secret, and — for
//!   a request asking for one — the ECDSA P-256 authorization signature over the call being
//!   made, with the instant that signature expires;
//! * a request carrying another vendor's member than the provider it names is refused
//!   `ValidationException` (400);
//! * a name the account holds no payment credential provider under is `ResourceNotFoundException`
//!   (404) with the one sentence this plane refuses a resource-credential miss with, and a
//!   `workloadIdentityToken` no live issuance stands behind is `AccessDeniedException` (403)
//!   before any provider is looked up at all.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves with,
//! over the three services the rule spans on ONE engine — this plane, the CONTROL plane that
//! owns the account's token vault, and the Secrets Manager the credentials themselves live in —
//! so a provider under test is created through its own API and its secrets are really stored.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// `KeyPair`, for the public half of a generated key pair, which is what a signature a case
// checks is verified under.
use aws_lc_rs::signature::KeyPair as _;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control;

/// `GetResourcePaymentToken`: `POST /identities/payment/token` (source: smithy_query
/// query="operation" operation="GetResourcePaymentToken": `http`).
const TOKEN_ROUTE: &str = "/identities/payment/token";

/// `GetWorkloadAccessToken`: the mint of the token a first-party call presents back.
const WORKLOAD_TOKEN_ROUTE: &str = "/identities/GetWorkloadAccessToken";

/// The control plane's payment credential provider routes (source: smithy_query
/// query="operation" operation="CreatePaymentCredentialProvider,\
/// DeletePaymentCredentialProvider": `http`).
const CREATE_PROVIDER_ROUTE: &str = "/identities/CreatePaymentCredentialProvider";
const DELETE_PROVIDER_ROUTE: &str = "/identities/DeletePaymentCredentialProvider";

/// The region every case signs for.
const REGION: &str = "us-east-1";

/// The workload identity every case's token is obtained from.
const WORKLOAD: &str = "demo.payments";

/// The sentence this plane refuses a credential provider the account does not hold with: fixed
/// text carrying no part of the request. Spelled out here rather than read off the emulator, so
/// the assertion states the expectation instead of restating the code.
const PROVIDER_NOT_FOUND: &str = "Resource Credential Provider not found";

/// The one sentence this plane refuses a presented workload identity token with.
const WORKLOAD_TOKEN_REFUSED: &str = "Invalid workload access token";

/// The host the Coinbase Developer Platform API is published at, which a request naming none is
/// addressed to (source: smithy_query query="shape" shape="CoinbaseCdpTokenRequestInput": the
/// `requestHost` doc; the Privy half's own default, `api.privy.io`, is spelled out in the URL
/// each row of that suite expects a signature over).
const COINBASE_DEFAULT_HOST: &str = "api.cdp.coinbase.com";

/// How long a payment token this plane issues is valid for, in seconds: the window the identity
/// plane states for one, which every issued token's claims have to agree with.
const TOKEN_WINDOW_SECONDS: i64 = 120;

/// The emulator: the identity plane under test, the CONTROL plane that owns the account's token
/// vault, and the Secrets Manager the credentials of a provider live in — all three over one
/// engine, exactly as `router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(control::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router
}

/// Send one AgentCore request and return its status and parsed JSON body (`Value::Null` for an
/// empty body). The SigV4 credential scope is what routes the request.
async fn post(router: &MultiServiceRouter, route: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.{REGION}.amazonaws.com{route}"
        ))
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The modelled error code of a refusal, as the `restJson1` envelope carries it.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The control plane's workload identity route (source: smithy_query query="operation"
/// operation="CreateWorkloadIdentity": `http`).
const CREATE_IDENTITY_ROUTE: &str = "/identities/CreateWorkloadIdentity";

/// A workload access token of this plane's own minting, which a first-party call presents back.
///
/// The identity it is obtained for is created through the CONTROL plane first, because that is
/// the plane that owns workload identities: a mint for a name this account does not hold is
/// refused before anything is minted.
async fn workload_token(router: &MultiServiceRouter) -> String {
    let (status, created) = post(router, CREATE_IDENTITY_ROUTE, json!({"name": WORKLOAD})).await;
    assert_eq!(
        status, 201,
        "creating the workload identity answers 201: {created}"
    );
    let (status, body) = post(
        router,
        WORKLOAD_TOKEN_ROUTE,
        json!({"workloadName": WORKLOAD}),
    )
    .await;
    assert_eq!(status, 200, "the workload token mint answers 200: {body}");
    body["workloadAccessToken"]
        .as_str()
        .expect("the minted token")
        .to_string()
}

/// One Ed25519 key pair as a vendor issues it: the base64 of the 64-byte private key (the seed
/// followed by the public key it derives), and the public half a signature is verified with.
fn ed25519_key(seed: &[u8; 32]) -> (String, Vec<u8>) {
    let pair = aws_lc_rs::signature::Ed25519KeyPair::from_seed_unchecked(seed)
        .expect("an Ed25519 key pair from the seed");
    let public = pair.public_key().as_ref().to_vec();
    let material: Vec<u8> = seed.iter().copied().chain(public.iter().copied()).collect();
    (aws_smithy_types::base64::encode(&material), public)
}

/// One P-256 key pair as a vendor issues it: the base64 of its PKCS#8 private key, and the
/// public point a signature is verified with.
fn p256_key() -> (String, Vec<u8>) {
    let algorithm = &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING;
    let pkcs8 = aws_lc_rs::signature::EcdsaKeyPair::generate_pkcs8(
        algorithm,
        &aws_lc_rs::rand::SystemRandom::new(),
    )
    .expect("a P-256 key pair");
    let pair = aws_lc_rs::signature::EcdsaKeyPair::from_pkcs8(algorithm, pkcs8.as_ref())
        .expect("the generated key loads");
    (
        aws_smithy_types::base64::encode(pkcs8.as_ref()),
        pair.public_key().as_ref().to_vec(),
    )
}

/// The three parts of a compact JWS: its header, its claims, and the signature over the two
/// encoded segments joined by `.` (RFC 7515 §5.1).
fn jws(token: &str) -> (Value, Value, String, Vec<u8>) {
    let segments: Vec<&str> = token.split('.').collect();
    assert_eq!(
        segments.len(),
        3,
        "a compact JWS carries three segments, got {token:?}"
    );
    let decode = |segment: &str| -> Value {
        let bytes = service_common::jwt::decode_base64url(segment).expect("a base64url segment");
        serde_json::from_slice(&bytes).expect("a JSON segment")
    };
    (
        decode(segments[0]),
        decode(segments[1]),
        format!("{}.{}", segments[0], segments[1]),
        service_common::jwt::decode_base64url(segments[2]).expect("a base64url signature"),
    )
}

/// Whether `signature` over `message` verifies under the public key `public`, for the scheme
/// `algorithm` names.
fn verifies(
    algorithm: &'static dyn aws_lc_rs::signature::VerificationAlgorithm,
    public: &[u8],
    message: &str,
    signature: &[u8],
) -> bool {
    aws_lc_rs::signature::UnparsedPublicKey::new(algorithm, public)
        .verify(message.as_bytes(), signature)
        .is_ok()
}

/// Create a Coinbase Developer Platform payment credential provider whose two secrets the
/// SERVICE stores for it, and report the public half of each key it signs with.
async fn create_coinbase_provider(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    api_key_id: &str,
    seed: &[u8; 32],
) -> (Vec<u8>, Vec<u8>) {
    let (api_key_secret, api_key_public) = ed25519_key(seed);
    let (wallet_secret, wallet_public) = p256_key();
    let (status, body) = post(
        router,
        CREATE_PROVIDER_ROUTE,
        json!({
            "name": name,
            "credentialProviderVendor": "CoinbaseCDP",
            "providerConfigurationInput": {
                "coinbaseCdpConfiguration": {
                    "apiKeyId": api_key_id,
                    "apiKeySecret": api_key_secret,
                    "walletSecret": wallet_secret,
                },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: the fixture provider {name:?} must be created, got {status} {body}"
    );
    (api_key_public, wallet_public)
}

/// Create a Privy payment credential provider whose secrets the SERVICE stores for it, and
/// report the public half of the key its authorization signature is computed with.
async fn create_privy_provider(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    app_id: &str,
    app_secret: &str,
) -> Vec<u8> {
    let (authorization_private_key, authorization_public) = p256_key();
    let (status, body) = post(
        router,
        CREATE_PROVIDER_ROUTE,
        json!({
            "name": name,
            "credentialProviderVendor": "StripePrivy",
            "providerConfigurationInput": {
                "stripePrivyConfiguration": {
                    "appId": app_id,
                    "authorizationId": "authorization-1",
                    "appSecret": app_secret,
                    // The vendor issues an authorization key with this prefix in front of the
                    // key material, which the member's own pattern admits.
                    "authorizationPrivateKey": format!("wallet-auth:{authorization_private_key}"),
                },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: the fixture provider {name:?} must be created, got {status} {body}"
    );
    authorization_public
}

/// One row of the Privy suite: the case, the `stripePrivyTokenRequest` it sends, and — when a
/// signature is due — the URL and the body that signature is computed over.
type PrivyCase = (&'static str, Value, Option<(&'static str, Value)>);

/// Ask for a payment token of `provider`, presenting `token`, with the vendor member `request`.
async fn payment_token(
    router: &MultiServiceRouter,
    token: &str,
    provider: &str,
    request: Value,
) -> (u16, Value) {
    post(
        router,
        TOKEN_ROUTE,
        json!({
            "workloadIdentityToken": token,
            "resourceCredentialProviderName": provider,
            "paymentTokenRequest": request,
        }),
    )
    .await
}

/// A Coinbase provider's bearer token is the JWT its API is called with, SIGNED with the
/// Ed25519 API key secret the provider stored, and the wallet authentication token is produced
/// only for a request asking for one — over the very call that request describes.
///
/// The rows differ along the method, whether the request names a host or leaves the vendor's
/// own, the path, whether a wallet token is asked for, and whether a request body is sent.
#[tokio::test]
async fn a_coinbase_provider_signs_the_tokens_its_api_is_called_with() {
    let router = emulator();
    let (api_key_public, wallet_public) =
        create_coinbase_provider(&router, "the fixture", "cdp-provider", "api-key-1", &[5_u8; 32])
            .await;
    let token = workload_token(&router).await;

    // (case, the request member, the host expected in `uris`, whether a wallet token is due)
    let cases: Vec<(&str, Value, &str, Option<&str>)> = vec![
        (
            "a read with the vendor's own host",
            json!({"requestMethod": "GET", "requestPath": "/v2/accounts"}),
            COINBASE_DEFAULT_HOST,
            None,
        ),
        (
            "a read of another host the request named",
            json!({
                "requestMethod": "GET",
                "requestHost": "api.cdp.example",
                "requestPath": "/v2/accounts/acct-1",
            }),
            "api.cdp.example",
            None,
        ),
        (
            "a wallet write carrying a body",
            json!({
                "requestMethod": "POST",
                "requestPath": "/v2/wallets/w-1/send",
                "includeWalletAuthToken": true,
                "requestBody": r#"{"amount":"1.50","currency":"USDC"}"#,
            }),
            COINBASE_DEFAULT_HOST,
            Some(r#"{"amount":"1.50","currency":"USDC"}"#),
        ),
        (
            "a wallet write carrying no body at all",
            json!({
                "requestMethod": "DELETE",
                "requestPath": "/v2/wallets/w-1",
                "includeWalletAuthToken": true,
            }),
            COINBASE_DEFAULT_HOST,
            None,
        ),
    ];

    for (case, request, host, body) in cases {
        let method = request["requestMethod"].as_str().unwrap_or_default();
        let path = request["requestPath"].as_str().unwrap_or_default();
        let wallet_asked = request["includeWalletAuthToken"].as_bool().unwrap_or(false);
        let expected_uri = format!("{method} {host}{path}");

        let (status, answered) = payment_token(
            &router,
            &token,
            "cdp-provider",
            json!({"coinbaseCdpTokenRequest": request}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {answered}"
        );
        let response = &answered["paymentTokenResponse"]["coinbaseCdpTokenResponse"];
        let bearer = response["bearerToken"].as_str().unwrap_or_default();
        assert!(
            !bearer.is_empty(),
            "case {case:?}: expected the bearer token, got {answered}"
        );

        let (header, claims, signing_input, signature) = jws(bearer);
        assert_eq!(
            header["alg"],
            json!("EdDSA"),
            "case {case:?}: expected the scheme the Ed25519 API key signs under, got {header}"
        );
        assert_eq!(
            header["kid"],
            json!("api-key-1"),
            "case {case:?}: expected the API key the token is signed with, got {header}"
        );
        assert_eq!(
            claims["sub"],
            json!("api-key-1"),
            "case {case:?}: expected the provider's own API key id, got {claims}"
        );
        assert_eq!(
            claims["iss"],
            json!("cdp"),
            "case {case:?}: expected the platform as the issuer, got {claims}"
        );
        assert_eq!(
            claims["uris"],
            json!([expected_uri]),
            "case {case:?}: expected the call the token authorizes, got {claims}"
        );
        let issued = claims["iat"].as_i64().unwrap_or_default();
        assert_eq!(
            claims["nbf"].as_i64(),
            Some(issued),
            "case {case:?}: expected a token valid from the instant it was issued, got {claims}"
        );
        assert_eq!(
            claims["exp"].as_i64().unwrap_or_default() - issued,
            TOKEN_WINDOW_SECONDS,
            "case {case:?}: expected the plane's own window, got {claims}"
        );
        assert!(
            verifies(
                &aws_lc_rs::signature::ED25519,
                &api_key_public,
                &signing_input,
                &signature
            ),
            "case {case:?}: expected a token the provider's own API key verifies, got {claims}"
        );
        assert!(
            !verifies(
                &aws_lc_rs::signature::ED25519,
                &ed25519_key(&[9_u8; 32]).1,
                &signing_input,
                &signature
            ),
            "case {case:?}: a token must not verify under another key than the provider's"
        );

        let wallet = response["walletAuthToken"].as_str();
        assert_eq!(
            wallet.is_some(),
            wallet_asked,
            "case {case:?}: expected a wallet token {wallet_asked:?}, got {answered}"
        );
        if let Some(wallet) = wallet {
            let (wallet_header, wallet_claims, wallet_input, wallet_signature) = jws(wallet);
            assert_eq!(
                wallet_header["alg"],
                json!("ES256"),
                "case {case:?}: expected the scheme the wallet key signs under, got \
                 {wallet_header}"
            );
            assert_eq!(
                wallet_claims["uris"],
                json!([expected_uri]),
                "case {case:?}: expected the call the wallet token authorizes, got {wallet_claims}"
            );
            let digest = body.map(|body| {
                use sha2::Digest as _;
                hex::encode(sha2::Sha256::digest(body.as_bytes()))
            });
            assert_eq!(
                wallet_claims["reqHash"].as_str().map(str::to_string),
                digest,
                "case {case:?}: expected the digest of the body the call carries, got \
                 {wallet_claims}"
            );
            assert!(
                verifies(
                    &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED,
                    &wallet_public,
                    &wallet_input,
                    &wallet_signature
                ),
                "case {case:?}: expected a wallet token the provider's own wallet key verifies, \
                 got {wallet_claims}"
            );
        }
    }
}

/// A Privy provider answers the Basic credential over the app it is and the secret it keeps, and
/// signs the authorization of the very call the request describes when one is asked for.
///
/// The rows differ along whether a signature is asked for, whether the request names a host, and
/// whether its body is a JSON document.
#[tokio::test]
async fn a_privy_provider_answers_its_basic_credential_and_signs_an_authorization() {
    let router = emulator();
    let authorization_public = create_privy_provider(
        &router,
        "the fixture",
        "privy-provider",
        "privy-app-1",
        "app-secret-0001",
    )
    .await;
    let token = workload_token(&router).await;

    // (case, the request member, the URL the signature is computed over, the body it carries)
    let cases: Vec<PrivyCase> = vec![
        (
            "no signature asked for",
            json!({"requestPath": "/v1/wallets", "requestBody": r#"{"chain":"ethereum"}"#}),
            None,
        ),
        (
            "a signature over the vendor's own host",
            json!({
                "requestPath": "/v1/wallets/w-1/rpc",
                "requestBody": r#"{"method":"eth_sendTransaction"}"#,
                "includeAuthorizationSignature": true,
            }),
            Some((
                "https://api.privy.io/v1/wallets/w-1/rpc",
                json!({"method": "eth_sendTransaction"}),
            )),
        ),
        (
            "a signature over a host the request named, with a body that is no document",
            json!({
                "requestHost": "api.privy.example",
                "requestPath": "/v1/transactions",
                "requestBody": "not-a-document",
                "includeAuthorizationSignature": true,
            }),
            Some((
                "https://api.privy.example/v1/transactions",
                json!("not-a-document"),
            )),
        ),
    ];

    for (case, request, signed) in cases {
        let before = SystemTime::now();
        let (status, answered) = payment_token(
            &router,
            &token,
            "privy-provider",
            json!({"stripePrivyTokenRequest": request}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {answered}"
        );
        let response = &answered["paymentTokenResponse"]["stripePrivyTokenResponse"];
        assert_eq!(
            response["appId"],
            json!("privy-app-1"),
            "case {case:?}: expected the app the provider is, got {answered}"
        );
        assert_eq!(
            response["basicAuthToken"].as_str().unwrap_or_default(),
            aws_smithy_types::base64::encode("privy-app-1:app-secret-0001".as_bytes()),
            "case {case:?}: expected the Basic credential over the app and its secret, got \
             {answered}"
        );

        let signature = response["authorizationSignature"].as_str();
        assert_eq!(
            signature.is_some(),
            signed.is_some(),
            "case {case:?}: expected a signature {:?}, got {answered}",
            signed.is_some()
        );
        match (signature, signed) {
            (Some(signature), Some((url, body))) => {
                let bytes = aws_smithy_types::base64::decode(signature)
                    .unwrap_or_else(|_| panic!("case {case:?}: the signature must be base64"));
                // The request the signature authorizes, as a canonical JSON structure renders
                // it: the members sorted by name, which is what `serde_json` writes.
                let message = json!({
                    "version": 1,
                    "method": "POST",
                    "url": url,
                    "body": body,
                    "headers": {"privy-app-id": "privy-app-1"},
                })
                .to_string();
                assert!(
                    verifies(
                        &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1,
                        &authorization_public,
                        &message,
                        &bytes
                    ),
                    "case {case:?}: expected the signature over {message} under the provider's \
                     own authorization key, got {signature:?}"
                );
                let expiry = response["requestExpiry"].as_i64().unwrap_or_default();
                let issued = i64::try_from(
                    before
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .expect("the epoch is in the past")
                        .as_millis(),
                )
                .expect("the instant fits");
                assert!(
                    expiry >= issued + TOKEN_WINDOW_SECONDS * 1_000
                        && expiry <= issued + (TOKEN_WINDOW_SECONDS + 60) * 1_000,
                    "case {case:?}: expected the end of the signature's window in \
                     milliseconds, got {expiry}"
                );
            }
            (None, None) => assert!(
                response.get("requestExpiry").is_none(),
                "case {case:?}: an answer carrying no signature reports no expiry for one, got \
                 {answered}"
            ),
            (answered_signature, expected) => panic!(
                "case {case:?}: expected a signature {:?}, got {answered_signature:?}",
                expected.is_some()
            ),
        }
    }
}

/// The VENDOR of the provider the account holds decides which member of `paymentTokenRequest`
/// the call may carry: every other member is refused, naming the one such a provider's token is
/// asked for in.
///
/// The rows span every member of the union against each vendor the vault can hold credentials
/// for — including the two vendors no `PaymentProviderConfigurationInput` carries credentials
/// for at all (source: smithy_query query="shape" shape="PaymentTokenRequestInput").
#[tokio::test]
async fn a_token_request_of_another_vendor_than_the_provider_is_refused() {
    let router = emulator();
    create_coinbase_provider(&router, "the fixture", "cdp-provider", "api-key-1", &[6_u8; 32]).await;
    create_privy_provider(
        &router,
        "the fixture",
        "privy-provider",
        "privy-app-1",
        "app-secret-0001",
    )
    .await;
    let token = workload_token(&router).await;

    let coinbase = json!({"requestMethod": "GET", "requestPath": "/v2/accounts"});
    let privy = json!({"requestPath": "/v1/wallets", "requestBody": "{}"});

    // (case, provider, the member the request carries, the member that provider requires)
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a Privy request of a Coinbase provider",
            "cdp-provider",
            json!({"stripePrivyTokenRequest": privy.clone()}),
            "coinbaseCdpTokenRequest",
        ),
        (
            "a Stripe request of a Coinbase provider",
            "cdp-provider",
            json!({"stripeTokenRequest": {}}),
            "coinbaseCdpTokenRequest",
        ),
        (
            "a PayPal request of a Coinbase provider",
            "cdp-provider",
            json!({"payPalTokenRequest": {}}),
            "coinbaseCdpTokenRequest",
        ),
        (
            "a Coinbase request of a Privy provider",
            "privy-provider",
            json!({"coinbaseCdpTokenRequest": coinbase.clone()}),
            "stripePrivyTokenRequest",
        ),
        (
            "a PayPal request of a Privy provider",
            "privy-provider",
            json!({"payPalTokenRequest": {}}),
            "stripePrivyTokenRequest",
        ),
    ];

    for (case, provider, request, required) in cases {
        let (status, body) = payment_token(&router, &token, provider, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected the modelled refusal of the member, got {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("paymentTokenRequest") && message.contains(required),
            "case {case:?}: expected the member such a provider's token is asked for \
             ({required}), got {message:?}"
        );
    }
}

/// A name the account holds no payment credential provider under is refused with the one
/// sentence this plane words a resource-credential miss with, and a presented token no live
/// issuance stands behind is refused before any provider is looked up at all.
///
/// The rows differ along why nothing resolves: a name nothing was ever created under, a name of
/// another credential kind's provider, the name of a provider that has been deleted, and a
/// presented value that is no issuance of this plane.
#[tokio::test]
async fn a_provider_the_account_does_not_hold_answers_the_one_miss_sentence() {
    let router = emulator();
    create_coinbase_provider(&router, "the fixture", "cdp-provider", "api-key-1", &[7_u8; 32]).await;
    create_coinbase_provider(&router, "the fixture", "doomed-provider", "api-key-2", &[8_u8; 32])
        .await;
    let (status, body) = post(
        &router,
        DELETE_PROVIDER_ROUTE,
        json!({"name": "doomed-provider"}),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "the fixture provider must be deleted, got {status} {body}"
    );
    let token = workload_token(&router).await;
    let request = json!({
        "coinbaseCdpTokenRequest": {"requestMethod": "GET", "requestPath": "/v2/accounts"},
    });

    for (case, provider) in [
        ("a name nothing was created under", "no-such-provider"),
        ("a name differing only in case", "CDP-Provider"),
        ("a provider that was deleted", "doomed-provider"),
    ] {
        let (status, body) = payment_token(&router, &token, provider, request.clone()).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected the modelled miss, got {body}"
        );
        assert_eq!(
            body["message"].as_str().unwrap_or_default(),
            PROVIDER_NOT_FOUND,
            "case {case:?}: expected the one sentence of a resource-credential miss, got {body}"
        );
    }

    // The TOKEN gate is taken first, so a value no issuance stands behind is refused even for
    // the provider the account does hold — and the refusal says nothing of what exists.
    let unissued = agentcore::state::mint_workload_access_token(
        REGION,
        WORKLOAD,
        None,
        SystemTime::now(),
        SystemTime::now() + Duration::from_secs(900),
        4_242,
    );
    for (case, presented) in [
        ("a token of this plane's form that it never issued", unissued),
        ("a value that is no token at all", "not-a-token".to_string()),
    ] {
        let (status, body) = payment_token(&router, &presented, "cdp-provider", request.clone()).await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected 403, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case {case:?}: expected the authorization verdict on the presented token, got {body}"
        );
        assert_eq!(
            body["message"].as_str().unwrap_or_default(),
            WORKLOAD_TOKEN_REFUSED,
            "case {case:?}: expected the one sentence of that gate, got {body}"
        );
    }
}
