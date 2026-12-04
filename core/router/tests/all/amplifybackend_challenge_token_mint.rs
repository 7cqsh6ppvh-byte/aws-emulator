// SPDX-License-Identifier: CC0-1.0

//! What AmplifyBackend's `CreateToken` MINTS, through the router, with the Amplify control
//! plane mounted beside it on the one shared engine.
//!
//! An `AppId` is minted by Amplify's `CreateApp` and by nothing else, so this suite drives
//! the whole flow a sign-in client drives: Amplify mints the app, AmplifyBackend mints a
//! challenge token for it, the token is read back by the address the mint handed out, and
//! Amplify's `DeleteApp` takes the app away again.
//!
//! Two rules are under test:
//!
//! 1. every value `CreateToken` mints is OPAQUE and PER-MINT — `SessionId` and
//!    `ChallengeCode` each come back as the hyphenated lowercase-hex `8-4-4-4-12` text of a
//!    uuid (RFC 4122 §3), never equal to one another, never equal to any other mint's, and
//!    carrying no legible part of the request or of the emulator's own state — while `Ttl`
//!    reports the INSTANT the minted code expires in whole seconds since the epoch, which
//!    is strictly after the call that granted it rather than the lifetime's span. The
//!    members are bare `__string`s with no pattern and no length in the model
//!    (`smithy_query(query="operation",operation="CreateToken",
//!    model_path="services/service-com-amazonaws-amplifybackend-amplifybackend/smithy-model/com-amazonaws-amplifybackend-amplifybackend.json")`),
//!    so the forms asserted here are the service's reported behaviour; `Ttl` is documented
//!    as "The expiry time for the one-time generated token code" and `SessionId` as "A
//!    unique ID provided when creating a new challenge token".
//! 2. the minted `SessionId` is the token's ADDRESS and is scoped to the app that issued
//!    it: `GET /backend/{AppId}/challenge/{SessionId}` resolves under the issuing app only
//!    (reporting the same two minted values, and no lifetime), answers 404
//!    `ResourceNotFoundException` under any other app Amplify holds, and once Amplify's
//!    `DeleteApp` has taken the app away both the mint and the read of that app are refused
//!    as the invalid app input they are — HTTP 400 `ValidationException` — while another
//!    app's tokens keep working.
//!
//! The single-service tables for the token slice (the expiry the clock materialises, the
//! store's bounds, `DeleteToken`'s idempotence, every form of unheld session id) are
//! `services/service-com-amazonaws-amplifybackend-amplifybackend/tests/all/challenge_tokens.rs`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifybackend_amplifybackend::state::CHALLENGE_TOKEN_TTL;
use smithy_server_runtime::MultiServiceRouter;

/// The two endpoint hosts; the first label of each is the route key its service claims.
const AMPLIFY_HOST: &str = "amplify.us-east-1.amazonaws.com";
const BACKEND_HOST: &str = "amplifybackend.us-east-1.amazonaws.com";

/// The wire error codes this suite pins — written out here rather than read from the
/// crate, so the suite asserts what a client sees.
const VALIDATION_EXCEPTION: &str = "ValidationException";
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The `Ttl` a challenge-token READ reports: no lifetime at all. Only the call that GRANTS
/// the lifetime reports one.
const READ_PATH_TTL: &str = "";

/// Amplify and AmplifyBackend over ONE shared engine, exactly as `core/router/src/lib.rs`
/// mounts them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These tests exercise the services, not SigV4: requests carry no signature.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_amplifybackend_amplifybackend::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_amplify_amplify::EmulatedService::new(
        engine,
    ));
    router
}

/// One response: the status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The error code the body carries, or the empty string on a success.
    fn code(&self) -> &str {
        self.body.get("code").and_then(Value::as_str).unwrap_or("")
    }

    /// A string member of the body, or the empty string when it carries none.
    fn field(&self, name: &str) -> &str {
        self.body.get(name).and_then(Value::as_str).unwrap_or("")
    }
}

/// Send one request to `host` and read the answer back.
async fn call(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let bytes = match &body {
        Some(document) => {
            Bytes::from(serde_json::to_vec(document).expect("serialize the request body"))
        }
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("content-type", "application/json")
        .body(bytes)
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let body = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    Answer { status, body }
}

/// Create an app through Amplify's own `CreateApp` (`POST /apps`) and hand back the `appId`
/// it minted — the only thing that mints one.
async fn create_amplify_app(router: &MultiServiceRouter, name: &str) -> String {
    let created = call(
        router,
        AMPLIFY_HOST,
        "POST",
        "/apps",
        Some(json!({ "name": name })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "seeding Amplify CreateApp for {name:?} expected 200, got {} {}",
        created.status, created.body
    );
    let app_id = created
        .body
        .get("app")
        .and_then(|app| app.get("appId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !app_id.is_empty(),
        "seeding Amplify CreateApp for {name:?} must report the id it minted, got {}",
        created.body
    );
    app_id
}

/// Amplify's `DeleteApp`: `DELETE /apps/{appId}`.
async fn delete_amplify_app(router: &MultiServiceRouter, app_id: &str) -> Answer {
    call(
        router,
        AMPLIFY_HOST,
        "DELETE",
        &format!("/apps/{app_id}"),
        None,
    )
    .await
}

/// `CreateToken`: `POST /backend/{AppId}/challenge`.
async fn create_token(router: &MultiServiceRouter, app_id: &str) -> Answer {
    call(
        router,
        BACKEND_HOST,
        "POST",
        &format!("/backend/{app_id}/challenge"),
        Some(json!({})),
    )
    .await
}

/// `GetToken`: `GET /backend/{AppId}/challenge/{SessionId}`.
async fn get_token(router: &MultiServiceRouter, app_id: &str, session_id: &str) -> Answer {
    call(
        router,
        BACKEND_HOST,
        "GET",
        &format!("/backend/{app_id}/challenge/{session_id}"),
        None,
    )
    .await
}

/// `at` in whole seconds since the epoch — the rendering `Ttl` reports an instant in.
fn epoch_seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Whether `value` is the hyphenated lowercase-hex text of a uuid: five groups of
/// `8-4-4-4-12` hexadecimal digits, with no uppercase digit and nothing else (RFC 4122 §3,
/// the canonical text form). Written out rather than parsed by a crate so the suite pins
/// the exact TEXT a client receives, including the grouping and the case.
fn is_lowercase_uuid_text(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    let hexadecimal =
        |group: &&str| group.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(hexadecimal)
}

/// Assert everything the MINT reports about one freshly created token: the app it is for,
/// the two opaque per-mint identifiers, and the expiry instant.
///
/// `window` is (just before, just after) the call, so the bound on `Ttl` holds however long
/// the call took: the mint instant lies inside it by construction, and the expiry the
/// service grants is [`CHALLENGE_TOKEN_TTL`] past that instant.
fn assert_mint(case: &str, app_id: &str, answer: &Answer, window: (SystemTime, SystemTime)) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: CreateToken expected 200, got {} {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.field("appId"),
        app_id,
        "case {case:?}: the mint is for the app asked for, got {}",
        answer.body
    );

    let session_id = answer.field("sessionId");
    let challenge_code = answer.field("challengeCode");
    for (member, value) in [("sessionId", session_id), ("challengeCode", challenge_code)] {
        assert!(
            is_lowercase_uuid_text(value),
            "case {case:?}: {member} is an opaque minted id in lowercase uuid text, got {value:?}"
        );
        // An opaque id carries no legible part of the request it answered: an id built out
        // of the address it is for is guessable from that address.
        assert!(
            !value.contains(&app_id.to_ascii_lowercase()),
            "case {case:?}: {member} is opaque, got {value:?} for app {app_id:?}"
        );
    }
    assert_ne!(
        session_id, challenge_code,
        "case {case:?}: the session id and the challenge code are two different values, got {}",
        answer.body
    );

    let reported = answer.field("ttl");
    assert!(
        !reported.is_empty() && reported.bytes().all(|byte| byte.is_ascii_digit()),
        "case {case:?}: ttl is a decimal count of seconds, got {reported:?}"
    );
    let instant: u64 = reported
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: ttl is a decimal count of seconds, got {reported:?}"));
    let earliest = epoch_seconds(window.0 + CHALLENGE_TOKEN_TTL);
    let latest = epoch_seconds(window.1 + CHALLENGE_TOKEN_TTL);
    assert!(
        (earliest..=latest).contains(&instant),
        "case {case:?}: ttl is the instant the code expires, expected {earliest}..={latest}, got {instant}"
    );
    assert!(
        instant > epoch_seconds(window.1),
        "case {case:?}: ttl is an instant after the call that granted it ({}), got {instant}",
        epoch_seconds(window.1)
    );
}

/// One row of the mint table: an app, and how many tokens are minted for it.
struct MintCase {
    name: &'static str,
    /// The name Amplify's `CreateApp` mints the app under — the rows differ in it, and in
    /// nothing the mint is allowed to depend on.
    app_name: &'static str,
    /// How many tokens this app mints, so the rule is asserted for a first mint, for
    /// repeated mints of one app, and across apps.
    tokens: usize,
}

/// Every token `CreateToken` mints reports two opaque per-mint identifiers in lowercase
/// uuid text and an expiry INSTANT, for one app, for repeated mints of one app and across
/// apps — and no value is ever minted twice.
#[tokio::test]
async fn every_mint_reports_opaque_identifiers_and_an_expiry_instant() {
    let router = router();
    let rows = [
        MintCase {
            name: "a single token",
            app_name: "mint-one",
            tokens: 1,
        },
        MintCase {
            name: "repeated mints of one app",
            app_name: "mint-many",
            tokens: 4,
        },
        MintCase {
            name: "an app whose name is a long sentence",
            app_name: "mint for the admin ui sign-in flow, repeatedly",
            tokens: 2,
        },
    ];

    // Every minted value of every row, so uniqueness is across apps and not merely within
    // one: a session id derived from a visible counter would repeat here.
    let mut minted_values: BTreeSet<String> = BTreeSet::new();

    for row in &rows {
        let app_id = create_amplify_app(&router, row.app_name).await;
        for index in 1..=row.tokens {
            let case = format!("{} token {index}", row.name);
            let before = SystemTime::now();
            let answer = create_token(&router, &app_id).await;
            let after = SystemTime::now();
            assert_mint(&case, &app_id, &answer, (before, after));
            for member in ["sessionId", "challengeCode"] {
                let value = answer.field(member).to_string();
                assert!(
                    minted_values.insert(value.clone()),
                    "case {case:?}: {member} {value:?} was already minted by an earlier call"
                );
            }
        }
    }

    let expected = rows.iter().map(|row| row.tokens * 2).sum::<usize>();
    assert_eq!(
        minted_values.len(),
        expected,
        "case \"every row\": each mint contributes two fresh values, expected {expected}, got {}",
        minted_values.len()
    );
}

/// The minted `SessionId` is the token's ADDRESS, and it is scoped to the app that issued
/// it: it resolves under that app, reporting the same minted values with no lifetime; it
/// does not resolve under another app Amplify holds; and once Amplify's `DeleteApp` has
/// taken the issuing app away, both the mint and the read of that app are refused as
/// invalid app input while another app's tokens are untouched.
#[tokio::test]
async fn a_minted_session_addresses_its_token_only_under_the_app_that_issued_it() {
    let router = router();
    let issuer = create_amplify_app(&router, "token-issuer").await;
    let bystander = create_amplify_app(&router, "token-bystander").await;

    let before = SystemTime::now();
    let minted = create_token(&router, &issuer).await;
    let after = SystemTime::now();
    assert_mint("the issuing app", &issuer, &minted, (before, after));
    let session_id = minted.field("sessionId").to_string();
    let challenge_code = minted.field("challengeCode").to_string();

    // The address the mint handed out resolves, twice, reporting the same two minted
    // values — and no lifetime, which only the granting call reports.
    for read in 1..=2 {
        let answer = get_token(&router, &issuer, &session_id).await;
        assert_eq!(
            answer.status, 200,
            "case \"read {read} under the issuing app\": GetToken expected 200, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            (
                answer.field("appId"),
                answer.field("sessionId"),
                answer.field("challengeCode"),
                answer.field("ttl"),
            ),
            (
                issuer.as_str(),
                session_id.as_str(),
                challenge_code.as_str(),
                READ_PATH_TTL,
            ),
            "case \"read {read} under the issuing app\": the read reports the minted token with no lifetime, got {}",
            answer.body
        );
    }

    // Another app Amplify holds cannot reach it: the app exists, so this is the missing
    // resource it is and not the app-identity refusal.
    let foreign = get_token(&router, &bystander, &session_id).await;
    assert_eq!(
        foreign.status, 404,
        "case \"read under another app\": GetToken expected 404, got {} {}",
        foreign.status, foreign.body
    );
    assert_eq!(
        foreign.code(),
        RESOURCE_NOT_FOUND_EXCEPTION,
        "case \"read under another app\": expected code {RESOURCE_NOT_FOUND_EXCEPTION:?}, got {}",
        foreign.body
    );
    assert!(
        !foreign.field("message").contains(&session_id),
        "case \"read under another app\": the refusal names no identifier from the request, got {}",
        foreign.body
    );

    // Amplify takes the issuing app away. Its id then identifies no app, which is invalid
    // INPUT to every token operation addressing it — before any token lookup.
    let deleted = delete_amplify_app(&router, &issuer).await;
    assert_eq!(
        deleted.status, 200,
        "seeding Amplify DeleteApp expected 200, got {} {}",
        deleted.status, deleted.body
    );
    for (case, answer) in [
        ("read on the deleted app", get_token(&router, &issuer, &session_id).await),
        ("mint on the deleted app", create_token(&router, &issuer).await),
    ] {
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected code {VALIDATION_EXCEPTION:?}, got {}",
            answer.body
        );
    }

    // The app that is still there keeps minting, and its mint is its own value.
    let before = SystemTime::now();
    let other = create_token(&router, &bystander).await;
    let after = SystemTime::now();
    assert_mint("the surviving app", &bystander, &other, (before, after));
    assert_ne!(
        other.field("sessionId"),
        session_id,
        "case \"the surviving app\": a later mint never repeats an earlier session id, got {}",
        other.body
    );
}
