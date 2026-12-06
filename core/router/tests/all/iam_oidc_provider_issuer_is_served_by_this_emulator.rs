// SPDX-License-Identifier: CC0-1.0

//! The issuer an IAM OIDC provider PUBLISHES is an address this emulator answers OIDC
//! discovery on — driven through the whole assembled router.
//!
//! Two services and one engine, so this is a router suite: the identity provider is a user
//! pool of the Amazon Cognito user pools service (signing name `cognito-idp`), which serves
//! the issuer's well-known documents, and the registration is IAM's
//! (`CreateOpenIDConnectProvider` / `GetOpenIDConnectProvider`).
//!
//! The RULE the rows assert, one level above the recorded case (a provider registered from a
//! user pool's AWS-documented issuer URL, read back announcing a real-AWS host nothing in the
//! emulated environment answers on):
//!
//! > The `Url` a read of an OIDC provider reports is an address a relying party
//! > DEREFERENCES — it fetches `<Url>/.well-known/openid-configuration` and then the key set
//! > that document locates — so for an issuer hosted under one of AWS's own endpoint zones,
//! > which is an issuer a service this emulator emulates publishes, the reported value
//! > carries the `host[:port]` this emulator answers on with the registered path kept as it
//! > is, and those documents are served there. An issuer at any other host is a third-party
//! > identity provider nothing here hosts, and is reported exactly as registered.
//!
//! The rows span what the rule generalises over: whether the registered issuer's host is one
//! AWS publishes an endpoint at, and which form of a user pool's issuer was registered (the
//! documented regional host, which is what a client configured from AWS's documentation
//! submits, and the address this emulator announced for the same pool, which is what a client
//! reading the pool's own record submits).
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

/// Keep this at or above the size `boot_serve.rs` uses.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every call is signed for, so the region of the pool.
const REGION: &str = "us-west-2";

/// The base URL this emulator is SERVED at in this suite — the data port a client of the
/// emulator is configured with (`MultiServiceRouter::set_url_base`).
const SERVED_BASE: &str = "https://127.0.0.1:9297";

/// The `host[:port]` of [`SERVED_BASE`].
const SERVED_AUTHORITY: &str = "127.0.0.1:9297";

/// The API version IAM's query API carries on every call (`Action` plus `Version`).
const IAM_VERSION: &str = "2010-05-08";

/// The path under an issuer its OpenID Connect discovery document is published at (RFC 8414
/// §3), and the path the document in question locates its key set at.
const OPENID_CONFIGURATION: &str = "/.well-known/openid-configuration";

/// One request dispatched through the router, and what came back.
struct Answer {
    status: u16,
    body: Value,
    text: String,
}

/// Dispatch one request with the host, path, headers and body given.
async fn dispatch(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    Answer { status, body, text }
}

/// A credential scope naming `signing_name`, which is what routes a call to that service.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 \
         Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One awsJson1_1 call to the user pools service, which must succeed.
async fn cognito(router: &MultiServiceRouter, host: &str, operation: &str, body: &Value) -> Value {
    let target = format!("AWSCognitoIdentityProviderService.{operation}");
    let authorization = credential_scope("cognito-idp");
    let answer = dispatch(
        router,
        host,
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &target),
            ("authorization", &authorization),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "setup: cognito-idp {operation} on {host} must answer 200, got {} {}",
        answer.status, answer.text
    );
    answer.body
}

/// One awsQuery call to IAM: `Action` plus the form fields given, answered with the status and
/// the XML body.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    fields: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={IAM_VERSION}");
    for (name, value) in fields {
        // Every value this suite sends is a URL or an ARN, which carries none of the
        // characters a form body treats specially (`&`, `=`, `+`, `%`, space).
        body.push_str(&format!("&{name}={value}"));
    }
    let authorization = credential_scope("iam");
    let answer = dispatch(
        router,
        &format!("iam.{REGION}.amazonaws.com"),
        "POST",
        "/",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization),
        ],
        body.into_bytes(),
    )
    .await;
    (answer.status, answer.text)
}

/// The text of the first `<member>` element of `xml`, which is how a value is read out of an
/// awsQuery response body.
fn element(xml: &str, member: &str) -> String {
    let open = format!("<{member}>");
    let close = format!("</{member}>");
    let start = xml
        .find(&open)
        .unwrap_or_else(|| panic!("expected a {member:?} element in {xml}"))
        + open.len();
    let end = xml[start..]
        .find(&close)
        .unwrap_or_else(|| panic!("expected a closing {member:?} element in {xml}"))
        + start;
    xml[start..end].to_string()
}

/// A required non-empty string member of a JSON response body.
fn as_str(what: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("{what} must carry a non-empty {member:?}, got {body}"))
}

/// An ANONYMOUS GET of `url`, addressed at the authority the URL itself names — which is what
/// a relying party does with a locator it read.
async fn fetch(router: &MultiServiceRouter, case: &str, url: &str) -> Answer {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url:?} must be an https URL"));
    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    dispatch(router, authority, "GET", path, &[], Vec::new()).await
}

/// Register one OIDC provider for `issuer` and report the `Url` a read of it answers.
async fn registered_and_read(
    router: &MultiServiceRouter,
    case: &str,
    issuer: &str,
) -> (String, String) {
    let (status, created) = iam(router, "CreateOpenIDConnectProvider", &[("Url", issuer)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateOpenIDConnectProvider for {issuer} must answer 200, got \
         {status}: {created}"
    );
    let arn = element(&created, "OpenIDConnectProviderArn");
    let (status, read) = iam(
        router,
        "GetOpenIDConnectProvider",
        &[("OpenIDConnectProviderArn", &arn)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetOpenIDConnectProvider must answer 200, got {status}: {read}"
    );
    (arn, element(&read, "Url"))
}

#[test]
fn an_iam_oidc_provider_publishes_an_issuer_this_emulator_serves() {
    std::thread::Builder::new()
        .name("iam-oidc-provider-issuer".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
                let mut router = build_router(engine);
                // Signature verification belongs to the emulator, not to this check.
                router.set_request_authentication(false);
                // This emulator IS served on a port, which is the deployment every client of
                // it meets — and the address it has of its own to publish.
                router.set_url_base(
                    EndpointUrl::parse(SERVED_BASE).expect("the suite's served base must parse"),
                );

                // 1. The identity provider: a user pool created through this emulator's
                //    served address, which is where it publishes its own token issuer.
                let created = cognito(
                    &router,
                    SERVED_AUTHORITY,
                    "CreateUserPool",
                    &json!({ "PoolName": "oidc-provider-pool" }),
                )
                .await;
                let pool_id = as_str("CreateUserPool", &created["UserPool"], "Id");

                // 2. The registrations: the pool's issuer in the form AWS documents for it,
                //    the same pool's issuer as this emulator announced it, and a third-party
                //    identity provider nothing here hosts.
                let rows: [(&str, String, String); 3] = [
                    (
                        "the pool's issuer in AWS's own documented form",
                        format!("https://cognito-idp.{REGION}.amazonaws.com/{pool_id}"),
                        format!("{SERVED_AUTHORITY}/{pool_id}"),
                    ),
                    (
                        "the same pool's issuer as this emulator announces it",
                        format!("https://{SERVED_AUTHORITY}/{pool_id}"),
                        format!("{SERVED_AUTHORITY}/{pool_id}"),
                    ),
                    (
                        "a third-party identity provider",
                        "https://server.example.org/oidc".to_string(),
                        "server.example.org/oidc".to_string(),
                    ),
                ];

                for (case, issuer, expected) in &rows {
                    let (arn, url) = registered_and_read(&router, case, issuer).await;
                    assert_eq!(
                        &url, expected,
                        "case {case:?}: expected the read to report {expected:?}, got {url:?}"
                    );
                    // The provider's IDENTITY is the registered text: its ARN names the
                    // issuer the account registered, whatever a read announces it on.
                    let registered = issuer
                        .strip_prefix("https://")
                        .expect("the row's issuer is an https URL");
                    assert!(
                        arn.ends_with(&format!(":oidc-provider/{registered}")),
                        "case {case:?}: expected the ARN to name the registered issuer \
                         {registered:?}, got {arn:?}"
                    );
                }

                // 3. The announced issuer of the pool-backed providers is an address this
                //    emulator SERVES: the discovery document fetched under it names it and
                //    locates a key set that is served too.
                for (case, _issuer, expected) in rows.iter().take(2) {
                    let announced = format!("https://{expected}");
                    let discovered =
                        fetch(&router, case, &format!("{announced}{OPENID_CONFIGURATION}")).await;
                    assert_eq!(
                        discovered.status, 200,
                        "case {case:?}: {announced}{OPENID_CONFIGURATION} must be served by \
                         this emulator, got {} {}",
                        discovered.status, discovered.text
                    );
                    let stated = as_str(case, &discovered.body, "issuer");
                    assert_eq!(
                        stated, announced,
                        "case {case:?}: the discovery document must state issuer \
                         {announced:?}, got {stated:?}"
                    );
                    let jwks_uri = as_str(case, &discovered.body, "jwks_uri");
                    let key_set = fetch(&router, case, &jwks_uri).await;
                    assert_eq!(
                        key_set.status, 200,
                        "case {case:?}: {jwks_uri} must be served by this emulator, got {} {}",
                        key_set.status, key_set.text
                    );
                    assert!(
                        key_set.body["keys"]
                            .as_array()
                            .is_some_and(|keys| !keys.is_empty()),
                        "case {case:?}: the key set at {jwks_uri} must publish the issuer's \
                         keys, got {}",
                        key_set.text
                    );
                }

                // 4. And the third-party issuer is NOT announced on this emulator's address:
                //    nothing here hosts it, so the read reports the host the account
                //    registered.
                let (_case, _issuer, third_party) = &rows[2];
                assert!(
                    !third_party.contains(SERVED_AUTHORITY),
                    "a third-party issuer must keep its own authority, got {third_party:?}"
                );
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread must not panic");
}
