// SPDX-License-Identifier: CC0-1.0

//! The two refusal sentences `CreateTokenWithIAM`'s token-exchange grant answers with,
//! over the whole assembled router (`POST /token?aws_iam=t`).
//!
//! The suite lives here rather than in the owning service crate because that crate still
//! roots its integration tests at a hand-declared `tests/all.rs`, which a fix may not
//! edit; the router's `tests/all/` picks a new suite up with nothing to declare.
//!
//! RULE, one level above the recorded case: each refusal class of this operation carries
//! ONE sentence in `error_description`, the sentence the service words for that class —
//! reproduced exactly, capitalization included — and that sentence is the same whatever
//! the request carried, quotes nothing from the request, and tells its class apart from
//! every sibling class that shares the code, the `error` value and the HTTP status. For
//! the token-exchange grant the two classes are:
//!
//! > a request presenting `grantType`
//! > `urn:ietf:params:oauth:grant-type:token-exchange` with no usable `subjectToken` is
//! > refused `InvalidRequestException` / `invalid_request` / HTTP 400 with "Subject Token
//! > is required", decided before the `clientId` is resolved against any registry; one
//! > presenting a `subjectToken` that names no access token this exchange may spend is
//! > refused `InvalidGrantException` / `invalid_grant` / HTTP 400 with "Invalid token
//! > provided".
//!
//! Both sentences are written out here as literals rather than read from the service, so
//! the suite pins the wording itself over the wire: a text the service drifts to fails
//! here, which a row stating the service's own constant could not see.
//!
//! The rows span what the rule generalises over: which application ARN (or non-ARN value)
//! the `clientId` is, whether the member is absent, empty or merely unresolvable, the
//! length and alphabet of the value presented, and the other members of the request
//! (`subjectTokenType`, `requestedTokenType`, `scope`) — every row must answer the one
//! sentence of its class.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the
//! same reason `boot_serve.rs` does.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above the size `boot_serve.rs` uses.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every call is signed for.
const REGION: &str = "us-west-2";

/// The route `CreateTokenWithIAM` is bound to: `CreateToken`'s path with the `aws_iam=t`
/// query literal the model's `@http` URI carries.
const IAM_TOKEN_PATH: &str = "/token?aws_iam=t";

/// `GrantType` of the token-exchange grant (`CreateTokenWithIAMRequest$grantType`:
/// "Token Exchange - urn:ietf:params:oauth:grant-type:token-exchange").
const TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";

/// The `TokenTypeURI` values this operation names
/// (`CreateTokenWithIAMRequest$subjectTokenType`, `$requestedTokenType`).
const ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const REFRESH_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:refresh_token";

/// The sentence of the "the token-exchange grant carries no `subjectToken`" class, as the
/// service words it.
const SUBJECT_TOKEN_REQUIRED: &str = "Subject Token is required";

/// The sentence of the "the `subjectToken` presented names no access token this exchange
/// may spend" class, as the service words it.
const INVALID_TOKEN: &str = "Invalid token provided";

/// Never-registered IAM Identity Center application ARNs: this operation's `clientId` "is
/// an application ARN that has OAuth grants configured", and no row registers one, so a
/// row that is refused on its missing member was refused before any client lookup.
const UNKNOWN_APPLICATION_ARN: &str =
    "arn:aws:sso::111122223333:application/ssoins-0000000000000000/apl-0000000000000000";
const OTHER_UNKNOWN_APPLICATION_ARN: &str =
    "arn:aws:sso::444455556666:application/ssoins-1111111111111111/apl-2222222222222222";

/// One request dispatched through the router, and what came back.
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Answer {
    /// The modelled error shape this answer names, from the `x-amzn-errortype` header or
    /// the body's `__type`.
    fn shape(&self) -> String {
        let named = self.error_type.clone().unwrap_or_else(|| {
            self.body
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        });
        named
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// Everything an assertion needs to say about an answer that was not expected.
    fn summary(&self) -> String {
        format!(
            "{} {} (x-amzn-errortype: {:?})",
            self.status, self.body, self.error_type
        )
    }

    /// A string member of the body, or the empty string.
    fn text(&self, member: &str) -> String {
        self.body
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// Dispatch one `CreateTokenWithIAM` request with the body given.
async fn create_token_with_iam(router: &MultiServiceRouter, body: &Value) -> Answer {
    let host = format!("oidc.{REGION}.amazonaws.com");
    let authorization = format!(
        "AWS4-HMAC-SHA256 \
         Credential=AKIDEXAMPLE/20260101/{REGION}/sso-oauth/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}{IAM_TOKEN_PATH}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header("authorization", &authorization)
        .body(bytes::Bytes::from(body.to_string().into_bytes()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .map(|value| String::from_utf8_lossy(value.as_bytes()).to_string());
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answer {
        status,
        error_type,
        body,
    }
}

/// Every string the request carried, so the refusal's text can be checked against all of
/// them.
fn request_strings(body: &Value) -> Vec<String> {
    match body {
        Value::String(value) => vec![value.clone()],
        Value::Array(values) => values.iter().flat_map(request_strings).collect(),
        Value::Object(members) => members.values().flat_map(request_strings).collect(),
        _ => Vec::new(),
    }
}

/// One refused request and the whole refusal it must answer with.
struct Row {
    case: &'static str,
    body: Value,
    shape: &'static str,
    error: &'static str,
    description: &'static str,
}

/// Assert a refusal in full: HTTP 400, the modelled shape, the `error` code, the one
/// sentence of its class, and that the sentence quotes nothing the request carried.
async fn assert_refusal(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    let answer = create_token_with_iam(router, &row.body).await;
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: expected HTTP 400, got {}",
        answer.summary()
    );
    assert_eq!(
        answer.shape(),
        row.shape,
        "case {case:?}: expected the {} shape, got {}",
        row.shape,
        answer.summary()
    );
    let error = answer.text("error");
    assert_eq!(
        error, row.error,
        "case {case:?}: expected error {:?}, got {error:?}",
        row.error
    );
    let description = answer.text("error_description");
    assert_eq!(
        description, row.description,
        "case {case:?}: expected error_description {:?}, got {description:?}",
        row.description
    );
    // Values shorter than three characters say nothing about whether the text was built
    // from the request.
    for value in request_strings(&row.body)
        .into_iter()
        .filter(|value| value.chars().count() >= 3)
    {
        assert!(
            !description.contains(&value),
            "case {case:?}: the sentence must quote nothing the request carried, but \
             {description:?} carries {value:?}"
        );
    }
}

/// RULE (above), the missing-member half: every token-exchange request without a usable
/// `subjectToken` is the malformed request of that class, whatever else it carries and
/// whatever client it names.
#[test]
fn the_token_exchange_grant_without_a_subject_token_answers_one_sentence() {
    on_a_sized_thread("sso-oidc-token-exchange-missing-subject-token", |router| {
        Box::pin(async move {
            let rows = vec![
                Row {
                    case: "nothing but the clientId and the grantType",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
                Row {
                    case: "another application ARN, so no sentence is read off one ARN",
                    body: json!({
                        "clientId": OTHER_UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
                Row {
                    case: "a clientId that is no ARN at all",
                    body: json!({
                        "clientId": "client-id-that-names-no-application",
                        "grantType": TOKEN_EXCHANGE,
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
                Row {
                    case: "an empty subjectToken",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "subjectToken": "",
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
                Row {
                    case: "a subjectTokenType with no subjectToken beside it",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "subjectTokenType": ACCESS_TOKEN_TYPE,
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
                Row {
                    case: "a requested refresh token and a scope, still with no subjectToken",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "requestedTokenType": REFRESH_TOKEN_TYPE,
                        "scope": ["sso:account:access", "openid"],
                    }),
                    shape: "InvalidRequestException",
                    error: "invalid_request",
                    description: SUBJECT_TOKEN_REQUIRED,
                },
            ];

            for row in &rows {
                assert_refusal(&router, row).await;
            }
        })
    });
}

/// RULE (above), the unresolvable-grant half: a `subjectToken` this service never issued
/// reaches grant resolution and is the invalid grant of that class — a different sentence
/// from the missing-member one, so the two are told apart though they share the status and
/// the `error` family.
#[test]
fn a_subject_token_this_service_never_issued_answers_the_other_sentence() {
    on_a_sized_thread("sso-oidc-token-exchange-unknown-subject-token", |router| {
        Box::pin(async move {
            let rows = vec![
                Row {
                    case: "a fabricated subjectToken",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "subjectToken": "fabricated-subject-token-nothing-issued",
                    }),
                    shape: "InvalidGrantException",
                    error: "invalid_grant",
                    description: INVALID_TOKEN,
                },
                Row {
                    case: "a long subjectToken declared an access token",
                    body: json!({
                        "clientId": OTHER_UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "subjectToken": "f".repeat(128),
                        "subjectTokenType": ACCESS_TOKEN_TYPE,
                    }),
                    shape: "InvalidGrantException",
                    error: "invalid_grant",
                    description: INVALID_TOKEN,
                },
                Row {
                    case: "a base64-shaped subjectToken and a requested refresh token",
                    body: json!({
                        "clientId": UNKNOWN_APPLICATION_ARN,
                        "grantType": TOKEN_EXCHANGE,
                        "subjectToken": "c3ViamVjdC10b2tlbi1ub3RoaW5nLWlzc3VlZA",
                        "subjectTokenType": ACCESS_TOKEN_TYPE,
                        "requestedTokenType": REFRESH_TOKEN_TYPE,
                    }),
                    shape: "InvalidGrantException",
                    error: "invalid_grant",
                    description: INVALID_TOKEN,
                },
                Row {
                    case: "a one-character subjectToken",
                    body: json!({
                        "clientId": "client-id-that-names-no-application",
                        "grantType": TOKEN_EXCHANGE,
                        "subjectToken": "t",
                    }),
                    shape: "InvalidGrantException",
                    error: "invalid_grant",
                    description: INVALID_TOKEN,
                },
            ];

            for row in &rows {
                assert_refusal(&router, row).await;
            }

            // The text is the only discriminator: the same request without its
            // `subjectToken` and with an unresolvable one are both HTTP 400 on this
            // operation, so a caller reading the status or the `error` family alone
            // cannot tell "you forgot the member" from "the grant resolves to nothing".
            // Both sentences here are the ones the service answered, not the literals.
            let absent = create_token_with_iam(
                &router,
                &json!({
                    "clientId": UNKNOWN_APPLICATION_ARN,
                    "grantType": TOKEN_EXCHANGE,
                }),
            )
            .await;
            let unresolvable = create_token_with_iam(
                &router,
                &json!({
                    "clientId": UNKNOWN_APPLICATION_ARN,
                    "grantType": TOKEN_EXCHANGE,
                    "subjectToken": "another-subject-token-nothing-issued",
                }),
            )
            .await;
            assert_eq!(
                absent.status, unresolvable.status,
                "case \"the discriminator\": both classes answer one status, got {} and {}",
                absent.summary(),
                unresolvable.summary()
            );
            let absent_text = absent.text("error_description");
            let unresolvable_text = unresolvable.text("error_description");
            assert_ne!(
                absent_text, unresolvable_text,
                "case \"the discriminator\": the two classes must answer different \
                 sentences, both answered {absent_text:?}"
            );
        })
    });
}

/// A router with every service mounted on one engine, as the emulator serves it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = build_router(engine);
    // Signature verification belongs to the emulator, not to this check.
    router.set_request_authentication(false);
    router
}

/// Run `body` on a thread with enough stack to assemble the router.
fn on_a_sized_thread<F>(name: &str, body: F)
where
    F: FnOnce(MultiServiceRouter) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>
        + Send
        + 'static,
{
    let name = name.to_string();
    std::thread::Builder::new()
        .name(name)
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(async {
                let router = emulator();
                body(router).await;
            });
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite's thread must not panic");
}
