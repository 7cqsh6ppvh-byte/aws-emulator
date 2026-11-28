// SPDX-License-Identifier: CC0-1.0

//! The SignIn OAuth 2.0 token, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes. The rules under test are the ones this service states for its tokens:
//!
//! * `CreateOAuth2TokenWithIAM` mints an access token and persists the claims it was
//!   minted with, so `IntrospectOAuth2TokenWithIAM` reports exactly those claims;
//! * introspection of a token that is unknown, expired, revoked or owned by another
//!   account answers the RFC 7662 §2.2 body and nothing else — `{"active": false}`;
//! * `RevokeOAuth2TokenWithIAM` invalidates the refresh token it names together with
//!   the whole chain minted from it, and answers 200 with an empty body however many
//!   times it is called with however invalid a token;
//! * `CreateOAuth2Token`'s refresh flow vends the scoped-down AWS credentials the refresh
//!   token it is presented carries, and vends nothing for a token it cannot act on.
//!
//! A refresh token enters the store through the Sign-In AUTHORIZATION endpoint, which this
//! service's model does not bind, so the refresh-token rows below seed the store through
//! the same `state::ComAmazonawsSigninSigninState::issue_token` the handlers mint with,
//! over the one shared engine the router serves from.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_signin_signin::state::{
    ComAmazonawsSigninSigninState, NewToken, TOKEN_TYPE_ACCESS, TOKEN_TYPE_REFRESH,
};
use service_com_amazonaws_signin_signin::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service — what routes a request to signin, and
/// the region every ARN minted while serving it carries.
const SIGNED_FOR_SIGNIN: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/signin/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The region in [`SIGNED_FOR_SIGNIN`]'s credential scope.
const REGION: &str = "us-east-1";

/// The account id the emulator answers for.
const EMULATOR_ACCOUNT: &str = "000000000000";

/// The `iss` claim the model fixes: "Always "signin.amazonaws.com" for AWS Sign-In"
/// (`IntrospectOAuth2TokenWithIAMResponse$iss`). Spelled out here rather than imported,
/// so a wrong value in `src/state.rs` fails this test.
const ISSUER: &str = "signin.amazonaws.com";

/// The IAM principal ARN and the AWS unique id this emulator attributes a request to:
/// the ambient identity `sts:GetCallerIdentity` reports for a request whose access key
/// names no session, which `$sub`/`$userId` say the claims must match.
const SUBJECT: &str = "arn:aws:iam::000000000000:user/emulator";

/// `CreateOAuth2TokenWithIAM`'s only grant type: `ClientCredentialsGrantType` is
/// modelled `^client_credentials$`.
const CLIENT_CREDENTIALS: &str = "client_credentials";

/// The OAuth 2.0 client of the IAM client-credentials grant, reported as the `client_id`
/// claim of every token it mints. Spelled out here rather than imported from the crate, so
/// a wrong value in `src` fails this test: the ARN names the grant itself and carries
/// neither account nor region.
const IAM_CLIENT_CREDENTIALS_CLIENT_ID: &str = "arn:aws:signin:::client-credentials/sigv4";

/// The anonymous `/v1/token` endpoint's two public clients: `ClientId` is
/// `^arn:aws:signin:::devtools/(cross-device|same-device)$`.
const DEVTOOLS_CLIENT_ID: &str = "arn:aws:signin:::devtools/cross-device";

/// The `tokenType` that endpoint answers with: `TokenType` is `^aws_sigv4$`.
const SIGV4_TOKEN_TYPE: &str = "aws_sigv4";

/// The refresh grant of `GrantType`'s `^(authorization_code|refresh_token)$`.
const REFRESH_TOKEN_GRANT: &str = "refresh_token";

/// The user agent every request of this suite states, the way an AWS SDK or CLI client
/// does, so a case can assert that the one a session reports is the one its opening
/// request carried.
const CLIENT_USER_AGENT: &str = "aws-cli/2.31.0 md/signin";

/// Every claim `IntrospectOAuth2TokenWithIAMResponse` declares beside `active`, by its
/// wire name — the members RFC 7662 §2.2 says are "omitted" from an inactive answer.
/// Written out from the model's `jsonName`s rather than imported.
const CLAIM_MEMBERS: &[&str] = &[
    "client_id",
    "user_id",
    "token_type",
    "exp",
    "iat",
    "nbf",
    "sub",
    "aud",
    "iss",
    "jti",
    "account_id",
    "signin_session",
    "resource",
];

/// One emulator: a router carrying only this service, over one shared engine the test
/// also holds, so a case can seed a token the way a handler mints one.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

impl Emulator {
    /// Mints and persists a token through the service's own store, and hands back the
    /// opaque value a caller would present. `issued_at` is when the token was issued,
    /// so a case can place a token's lifetime in the past.
    fn seed(&self, new: NewToken, issued_at: SystemTime) -> String {
        self.engine
            .state::<ComAmazonawsSigninSigninState>()
            .lock()
            .issue_token(new, issued_at)
            .token
    }

    /// The chain and session of the stored token `value` names, so a case can mint a
    /// second token into the same chain.
    fn chain_of(&self, value: &str) -> (String, String) {
        let store = self.engine.state::<ComAmazonawsSigninSigninState>();
        let store = store.lock();
        let token = store
            .token(value)
            .expect("the seeded token is in the store");
        (token.chain.clone(), token.session_arn.clone())
    }

    /// Re-attributes the stored token `value` names to `account_id`, which is the one
    /// claim no request of this service can set: it is the account of the token's
    /// subject principal.
    fn reassign_account(&self, value: &str, account_id: &str) {
        let store = self.engine.state::<ComAmazonawsSigninSigninState>();
        let mut store = store.lock();
        store
            .oauth_tokens
            .get_mut(value)
            .expect("the seeded token is in the store")
            .account_id = account_id.to_string();
    }

    /// How many session records the store HOLDS, whatever a reader reports of them — so a
    /// case can tell "not reported any more" from "reclaimed".
    fn stored_sessions(&self) -> usize {
        self.engine
            .state::<ComAmazonawsSigninSigninState>()
            .lock()
            .sessions
            .len()
    }
}

/// A token to seed of `token_type`, scoped to `resource`, living `expires_in` seconds. It
/// opens its own sign-in session, as every token minted from no chain does.
fn new_token(token_type: &'static str, resource: &str, expires_in: i64) -> NewToken {
    NewToken {
        token_type,
        resource: resource.to_string(),
        client_id: None,
        region: REGION.to_string(),
        expires_in,
        chain: None,
        session_arn: None,
        user_agent: None,
    }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let code = self.body["__type"].as_str().unwrap_or_default();
        code.rsplit('#').next().unwrap_or_default()
    }

    /// A string member of the body, or the empty string when it carries none.
    fn string(&self, member: &str) -> &str {
        self.body[member].as_str().unwrap_or_default()
    }

    /// A numeric member of the body, or `None` when it carries none.
    fn number(&self, member: &str) -> Option<i64> {
        self.body[member].as_i64()
    }

    /// Whether the body carries `member` at all.
    fn has(&self, member: &str) -> bool {
        self.body.get(member).is_some_and(|value| !value.is_null())
    }
}

async fn call(router: &MultiServiceRouter, uri: &str, body: Value) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "signin.us-east-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_SIGNIN)
        .header("content-type", "application/json")
        .header("user-agent", CLIENT_USER_AGENT)
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");

    dispatched(router, uri, request).await
}

/// Dispatch a built request and read the answer off it.
async fn dispatched(
    router: &MultiServiceRouter,
    uri: &str,
    request: ::http::Request<Bytes>,
) -> Answer {
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "POST {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

async fn create_token(em: &Emulator, resource: &str) -> Answer {
    call(
        &em.router,
        "/v1/token?x-amz-client-auth-method=iam",
        json!({"grant_type": CLIENT_CREDENTIALS, "resource": resource}),
    )
    .await
}

async fn introspect(em: &Emulator, request: Value) -> Answer {
    call(
        &em.router,
        "/v1/introspect?x-amz-client-auth-method=iam",
        request,
    )
    .await
}

async fn revoke(em: &Emulator, token: &str) -> Answer {
    call(
        &em.router,
        "/v1/revoke?x-amz-client-auth-method=iam",
        json!({"token": token}),
    )
    .await
}

/// `IntrospectionToken`'s `^ASO[AR][A-Za-z0-9+/=_\-]+$` with length 1..4096, checked
/// here rather than through the crate so a wrong token value cannot make this test pass.
fn matches_introspection_token(value: &str) -> bool {
    let body = value
        .strip_prefix("ASOA")
        .or_else(|| value.strip_prefix("ASOR"));
    body.is_some_and(|body| {
        !body.is_empty()
            && value.len() <= 4096
            && body.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-')
            })
    })
}

/// The canonical hyphenated form of a UUID: 8-4-4-4-12 lowercase hex digits.
fn matches_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, group)| group.len() == *len)
        && groups
            .iter()
            .all(|group| group.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase()))
}

/// Now, in whole seconds since the Unix epoch — the NumericDate the `exp`, `iat` and
/// `nbf` claims are modelled in.
fn now_epoch() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_secs(),
    )
    .expect("the epoch second fits in an i64")
}

/// A minted access token introspects to the claims it was minted with.
///
/// The rows differ in the resource the token is scoped to — its value, its length at
/// each published bound of `resource`'s `@length(min: 1, max: 2048)`, and its form —
/// which is what the claim projection generalises over.
#[tokio::test]
async fn a_minted_access_token_introspects_to_the_claims_it_carries() {
    // Rows: the model's own example for `resource` ("aws-mcp.amazonaws.com"), both
    // published length bounds, and other forms an OAuth resource identifier takes.
    let cases: Vec<(&str, String)> = vec![
        ("the model's example resource", "aws-mcp.amazonaws.com".to_string()),
        ("a resource at the 1-character length floor", "a".to_string()),
        ("a resource at the 2048-character ceiling", "r".repeat(2048)),
        ("a URL-form resource", "https://example.amazonaws.com/mcp".to_string()),
        ("a dotted host resource", "bedrock-runtime.us-west-2.amazonaws.com".to_string()),
        ("a resource with a port and path", "https://example.aws:8443/a/b".to_string()),
    ];

    let em = emulator();
    let mut seen_tokens = Vec::new();
    let mut seen_jtis = Vec::new();
    for (case, resource) in &cases {
        let before = now_epoch();
        let created = create_token(&em, resource).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: a mint must be accepted, got {} with {:?}",
            created.status, created.body
        );
        let token = created.string("access_token").to_string();
        assert!(
            matches_introspection_token(&token),
            "case {case:?}: access_token must satisfy IntrospectionToken's pattern, got a \
             {}-character value starting {:?}",
            token.len(),
            token.chars().take(8).collect::<String>()
        );
        assert_eq!(
            created.string("token_type"),
            "Bearer",
            "case {case:?}: tokenType is modelled ^Bearer$, got {:?}",
            created.body["token_type"]
        );
        let expires_in = created
            .number("expires_in")
            .unwrap_or_else(|| panic!("case {case:?}: expiresIn is required, got {:?}", created.body));
        assert!(
            (1..=3600).contains(&expires_in),
            "case {case:?}: expiresIn is modelled @range(1..3600), got {expires_in}"
        );

        let answer = introspect(&em, json!({"token": token})).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: introspection must be served, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["active"],
            json!(true),
            "case {case:?}: a token just minted is active, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.string("token_type"),
            "access_token",
            "case {case:?}: the client-credentials grant issues an access_token, got {:?}",
            answer.body["token_type"]
        );
        assert_eq!(
            answer.string("aud"),
            resource.as_str(),
            "case {case:?}: aud is the resource the token is scoped to, got {:?}",
            answer.body["aud"]
        );
        assert!(
            !answer.has("resource"),
            "case {case:?}: the resource claim is only present for refresh tokens, got {:?}",
            answer.body["resource"]
        );
        assert_eq!(
            answer.string("client_id"),
            IAM_CLIENT_CREDENTIALS_CLIENT_ID,
            "case {case:?}: the client the IAM client-credentials grant mints for is its \
             own, got {:?}",
            answer.body["client_id"]
        );
        assert_eq!(
            answer.string("iss"),
            ISSUER,
            "case {case:?}: expected iss {ISSUER}, got {:?}",
            answer.body["iss"]
        );
        assert_eq!(
            answer.string("account_id"),
            EMULATOR_ACCOUNT,
            "case {case:?}: expected accountId {EMULATOR_ACCOUNT}, got {:?}",
            answer.body["account_id"]
        );
        assert_eq!(
            answer.string("sub"),
            SUBJECT,
            "case {case:?}: expected sub {SUBJECT}, got {:?}",
            answer.body["sub"]
        );
        let user_id = answer.string("user_id");
        assert!(
            user_id.len() == 21
                && user_id.starts_with("AIDA")
                && user_id
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()),
            "case {case:?}: userId must be an AWS unique id of an IAM user, got {user_id:?}"
        );
        let session = answer.string("signin_session");
        let expected_session_prefix = format!("arn:aws:signin:{REGION}:{EMULATOR_ACCOUNT}:session/");
        assert!(
            session
                .strip_prefix(&expected_session_prefix)
                .is_some_and(matches_uuid),
            "case {case:?}: signinSession must be {expected_session_prefix}{{uuid}}, got \
             {session:?}"
        );

        let iat = answer
            .number("iat")
            .unwrap_or_else(|| panic!("case {case:?}: iat must be reported, got {:?}", answer.body));
        let exp = answer
            .number("exp")
            .unwrap_or_else(|| panic!("case {case:?}: exp must be reported, got {:?}", answer.body));
        let nbf = answer
            .number("nbf")
            .unwrap_or_else(|| panic!("case {case:?}: nbf must be reported, got {:?}", answer.body));
        assert!(
            (before..=now_epoch()).contains(&iat),
            "case {case:?}: iat must be the issuance second, got {iat} outside \
             {before}..={}",
            now_epoch()
        );
        assert_eq!(
            exp,
            iat + expires_in,
            "case {case:?}: exp must be iat plus the promised lifetime ({iat} + \
             {expires_in}), got {exp}"
        );
        assert_eq!(
            nbf, iat,
            "case {case:?}: a token is usable from issuance, so nbf must equal iat {iat}, \
             got {nbf}"
        );

        let jti = answer.string("jti").to_string();
        assert!(
            matches_uuid(&jti),
            "case {case:?}: jti must identify the token, got {jti:?}"
        );
        assert!(
            !seen_jtis.contains(&jti),
            "case {case:?}: jti {jti:?} was already reported for another token"
        );
        assert!(
            !seen_tokens.contains(&token),
            "case {case:?}: the mint handed out a token value twice"
        );

        // A read changes nothing: the same call answers the same claims.
        let again = introspect(&em, json!({"token": token})).await;
        assert_eq!(
            again.body, answer.body,
            "case {case:?}: introspecting twice must answer the same claims, got {:?} then \
             {:?}",
            answer.body, again.body
        );

        seen_tokens.push(token);
        seen_jtis.push(jti);
    }
    assert_eq!(
        seen_tokens.len(),
        cases.len(),
        "every case must have minted its own token"
    );
}

/// `tokenTypeHint` only optimizes the lookup: a hint that names the other kind, the
/// right kind, or no hint at all answers the same claims for the same token.
#[tokio::test]
async fn the_token_type_hint_does_not_change_the_claims() {
    let em = emulator();
    let access = create_token(&em, "aws-mcp.amazonaws.com")
        .await
        .string("access_token")
        .to_string();
    let refresh = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-console.amazonaws.com", 3600),
        SystemTime::now(),
    );

    // Rows: each stored token crossed with every hint the model admits
    // (`TokenTypeHint` is `^(access_token|refresh_token)$`) and with no hint at all.
    for (kind, token) in [("an access token", &access), ("a refresh token", &refresh)] {
        let unhinted = introspect(&em, json!({"token": token})).await;
        assert_eq!(
            unhinted.body["active"],
            json!(true),
            "case {kind:?}: the stored token must be active, got {:?}",
            unhinted.body
        );
        for hint in [TOKEN_TYPE_ACCESS, TOKEN_TYPE_REFRESH] {
            let hinted = introspect(&em, json!({"token": token, "token_type_hint": hint})).await;
            assert_eq!(
                hinted.body, unhinted.body,
                "case {kind:?} with hint {hint:?}: the hint must not change the claims, got \
                 {:?} against {:?}",
                hinted.body, unhinted.body
            );
        }
    }

    // And the two kinds report their own projection of the stored resource: `aud` for an
    // access token ("Omitted for refresh tokens"), `resource` for a refresh token
    // ("Only present for refresh token introspection").
    let refresh_claims = introspect(&em, json!({"token": &refresh})).await;
    assert_eq!(
        refresh_claims.string("token_type"),
        "refresh_token",
        "a refresh token reports its own tokenType, got {:?}",
        refresh_claims.body["token_type"]
    );
    assert_eq!(
        refresh_claims.string("resource"),
        "aws-console.amazonaws.com",
        "a refresh token reports the resource it is scoped to, got {:?}",
        refresh_claims.body["resource"]
    );
    assert!(
        !refresh_claims.has("aud"),
        "aud is omitted for refresh tokens, got {:?}",
        refresh_claims.body["aud"]
    );
}

/// RFC 7662 §2.2, as this operation quotes it: a token that is unknown, expired, revoked
/// or owned by another account answers a body that is EXACTLY `{"active": false}`.
///
/// The rows span every reason the model names, plus the published length bounds of a
/// token value nothing was ever issued for.
#[tokio::test]
async fn an_inactive_token_answers_exactly_active_false() {
    let em = emulator();
    let now = SystemTime::now();

    // Expired: issued far enough in the past that its own lifetime has run out.
    let expired = em.seed(
        new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 3600),
        now - Duration::from_secs(7200),
    );
    // Revoked: a refresh token this test revokes through the API below.
    let revoked = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-console.amazonaws.com", 86_400),
        now,
    );
    // Minted from that refresh token, so revoking the refresh token revokes it too.
    let (chain, session_arn) = em.chain_of(&revoked);
    let chained = em.seed(
        NewToken {
            chain: Some(chain),
            session_arn: Some(session_arn),
            ..new_token(TOKEN_TYPE_ACCESS, "aws-console.amazonaws.com", 3600)
        },
        now,
    );
    assert_eq!(
        revoke(&em, &revoked).await.status,
        200,
        "revoking the seeded refresh token must be served"
    );
    // Another account's token: the one claim no request can set.
    let other_account = em.seed(
        new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 3600),
        now,
    );
    em.reassign_account(&other_account, "123456789012");

    let cases: Vec<(&str, String)> = vec![
        (
            "an access-token value nothing was issued for",
            format!("ASOA{}", "a".repeat(64)),
        ),
        (
            "a refresh-token value nothing was issued for",
            format!("ASOR{}", "0".repeat(64)),
        ),
        (
            "an unissued value at the 5-character length floor",
            "ASOAx".to_string(),
        ),
        (
            "an unissued value at the 4096-character ceiling",
            format!("ASOR{}", "z".repeat(4092)),
        ),
        (
            "an unissued value of punctuation the pattern admits",
            "ASOA+/=_-".to_string(),
        ),
        ("a token whose lifetime has run out", expired),
        ("a revoked refresh token", revoked),
        ("an access token in a revoked chain", chained),
        ("a token belonging to another account", other_account),
    ];

    for (case, token) in &cases {
        let answer = introspect(&em, json!({"token": token})).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: introspection must be served, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body,
            json!({"active": false}),
            "case {case:?}: an inactive token answers exactly {{\"active\": false}}, got {:?}",
            answer.body
        );
        for member in CLAIM_MEMBERS {
            assert!(
                !answer.has(member),
                "case {case:?}: the {member} claim must be omitted, got {:?}",
                answer.body[*member]
            );
        }
    }
}

/// Revoking a refresh token invalidates the whole chain minted from it, leaves every
/// other chain alone, and answers 200 with an empty body however often it is repeated
/// and however invalid the token it names.
#[tokio::test]
async fn revoking_a_refresh_token_is_idempotent_and_revokes_its_chain() {
    let em = emulator();
    let now = SystemTime::now();

    let refresh = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-console.amazonaws.com", 86_400),
        now,
    );
    let (chain, session_arn) = em.chain_of(&refresh);
    // Two access tokens minted from that refresh token: the chain the revocation walks.
    let chained: Vec<String> = (0..2)
        .map(|_| {
            em.seed(
                NewToken {
                    chain: Some(chain.clone()),
                    session_arn: Some(session_arn.clone()),
                    ..new_token(TOKEN_TYPE_ACCESS, "aws-console.amazonaws.com", 3600)
                },
                now,
            )
        })
        .collect();
    // And one minted through the IAM flow, which heads its own chain.
    let unrelated = create_token(&em, "aws-mcp.amazonaws.com")
        .await
        .string("access_token")
        .to_string();

    // Before the revocation every one of them is active.
    for (case, token) in [("the refresh token", &refresh), ("an unrelated token", &unrelated)]
        .into_iter()
        .chain(chained.iter().map(|token| ("a chained access token", token)))
    {
        let answer = introspect(&em, json!({"token": token})).await;
        assert_eq!(
            answer.body["active"],
            json!(true),
            "case {case:?}: must be active before any revocation, got {:?}",
            answer.body
        );
    }

    // Rows: the same revocation repeated. Each answers the same success, which is what
    // `@idempotent` and "revoking an already-revoked [...] token still returns 200 OK
    // with an empty body" require.
    for attempt in 1..=3 {
        let answer = revoke(&em, &refresh).await;
        assert_eq!(
            answer.status, 200,
            "attempt {attempt}: a revocation must answer 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer
                .body
                .as_object()
                .is_none_or(serde_json::Map::is_empty),
            "attempt {attempt}: a revocation answers an empty body, got {:?}",
            answer.body
        );

        for (case, token) in [("the revoked refresh token", &refresh)]
            .into_iter()
            .chain(chained.iter().map(|token| ("a token in its chain", token)))
        {
            let claims = introspect(&em, json!({"token": token})).await;
            assert_eq!(
                claims.body,
                json!({"active": false}),
                "attempt {attempt}, case {case:?}: a revoked token is inactive, got {:?}",
                claims.body
            );
        }

        let untouched = introspect(&em, json!({"token": &unrelated})).await;
        assert_eq!(
            untouched.body["active"],
            json!(true),
            "attempt {attempt}: a token of another chain must stay active, got {:?}",
            untouched.body
        );
    }

    // A refresh-token value nothing was ever issued for is the same success: rows differ
    // in the shape of the value the pattern admits.
    for (case, token) in [
        ("an unissued hex value", format!("ASOR{}", "1".repeat(64))),
        ("an unissued value at the length floor", "ASORx".to_string()),
        (
            "an unissued value at the length ceiling",
            format!("ASOR{}", "y".repeat(4092)),
        ),
    ] {
        let answer = revoke(&em, &token).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: revoking an unknown token must answer 200, got {} with {:?}",
            answer.status, answer.body
        );
    }
}

/// A token value outside the shape an operation accepts is answered by THAT operation,
/// and the two operations answer it differently:
///
/// * `IntrospectOAuth2TokenWithIAM` refuses it — 400 `ValidationException` — since it
///   can report nothing about a value no token could have;
/// * `RevokeOAuth2TokenWithIAM` ACCEPTS it as a 200 no-op. Revocation is
///   idempotent-safe: the model documents that "revoking an already-revoked, expired, or
///   otherwise invalid token still returns 200 OK with an empty body", so a value
///   outside `RevocationToken`'s `^ASOR…` — the empty string, or a perfectly valid
///   access token, which "access_tokens are not accepted for revocation" excludes —
///   revokes nothing and is still a success. An access token presented for revocation
///   therefore stays active, which the last rows check.
#[tokio::test]
async fn a_token_outside_the_modelled_pattern_is_judged_by_the_operation() {
    let em = emulator();
    let minted = create_token(&em, "aws-mcp.amazonaws.com")
        .await
        .string("access_token")
        .to_string();

    // (case, token, refused by introspect)
    let cases: Vec<(&str, String, bool)> = vec![
        ("not a sign-in token at all", "nope".to_string(), true),
        ("empty", String::new(), true),
        (
            "an access key id, not a token",
            "ASIAEXAMPLE1234567890".to_string(),
            true,
        ),
        ("the access prefix alone", "ASOA".to_string(), true),
        ("the refresh prefix alone", "ASOR".to_string(), true),
        (
            "a third token family the pattern does not admit",
            format!("ASOB{}", "a".repeat(64)),
            true,
        ),
        (
            "a character outside the alphabet",
            format!("ASOR{}!", "a".repeat(63)),
            true,
        ),
        (
            "one character past the 4096 ceiling",
            format!("ASOR{}", "a".repeat(4093)),
            true,
        ),
        // An access token is a valid `IntrospectionToken`, so introspection serves it;
        // revocation takes only a refresh token, so it is a no-op there.
        ("a minted access token", minted.clone(), false),
    ];

    for (case, token, introspect_refused) in &cases {
        let answer = introspect(&em, json!({"token": token})).await;
        let expected = if *introspect_refused { 400 } else { 200 };
        assert_eq!(
            answer.status, expected,
            "case {case:?}: introspection must answer HTTP {expected}, got {} with {:?}",
            answer.status, answer.body
        );
        if *introspect_refused {
            assert_eq!(
                answer.error_code(),
                "ValidationException",
                "case {case:?}: expected ValidationException from introspection, got {:?}",
                answer.body
            );
        }

        let answer = revoke(&em, token).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: revocation is idempotent-safe and must answer 200, got {} \
             with {:?}",
            answer.status, answer.body
        );

        // Nothing was revoked: the access token minted above is still active after
        // every one of these values — its own included — was presented for revocation.
        let still = introspect(&em, json!({"token": &minted})).await;
        assert_eq!(
            (still.status, still.body["active"].as_bool()),
            (200, Some(true)),
            "case {case:?}: revoking that value must leave the minted access token \
             active, got {} with {:?}",
            still.status,
            still.body
        );
    }
}

/// The token store is bounded: once it holds [`OAUTH_TOKEN_QUOTA`] live tokens a mint is
/// refused with the modelled `TooManyRequestsError`, and a token whose lifetime has run
/// out is reclaimed first, so expired records never consume the bound.
#[tokio::test]
async fn the_token_store_is_bounded_and_reclaims_expired_tokens() {
    use service_com_amazonaws_signin_signin::state::OAUTH_TOKEN_QUOTA;

    let em = emulator();
    let expired_at = SystemTime::now() - Duration::from_secs(7200);
    // Fill the store with tokens that have ALREADY expired. They are reclaimed by the
    // next mint, so the bound is not reached.
    for _ in 0..OAUTH_TOKEN_QUOTA {
        em.seed(
            new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 3600),
            expired_at,
        );
    }
    let served = create_token(&em, "aws-mcp.amazonaws.com").await;
    assert_eq!(
        served.status, 200,
        "expired tokens must be reclaimed rather than consume the bound, got {} with {:?}",
        served.status, served.body
    );

    // Now fill it with LIVE tokens, which do consume it.
    for index in 1..OAUTH_TOKEN_QUOTA {
        let answer = create_token(&em, "aws-mcp.amazonaws.com").await;
        assert_eq!(
            answer.status, 200,
            "mint {index} inside the bound must be served, got {} with {:?}",
            answer.status, answer.body
        );
    }
    let refused = create_token(&em, "aws-mcp.amazonaws.com").await;
    assert_eq!(
        refused.status, 429,
        "a mint past the bound must be refused, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "TooManyRequestsError",
        "expected TooManyRequestsError, got {:?}",
        refused.body
    );
}

/// `POST uri` with no SigV4 credential scope and no service-naming host — how a client of
/// the ANONYMOUS `/v1/token` endpoint addresses it, since that operation lists no auth
/// scheme and is authenticated by the OAuth 2.0 client credentials in its body.
///
/// The request itself is the shared harness's (`signin_harness::post_unsigned`), so this
/// suite and `oauth2_token_acceptance.rs` cannot drift about what "no routing signal"
/// means; only the answer is narrowed to what this suite's assertions read.
async fn call_unsigned(router: &MultiServiceRouter, uri: &str, body: Value) -> Answer {
    let answered = crate::signin_harness::post_unsigned(router, uri, body).await;
    Answer {
        status: answered.status,
        body: answered.body,
    }
}

/// A refresh of the refresh token `token`, as the anonymous endpoint takes one: the body
/// binds each parameter under the `jsonName` the model gives its member
/// (`CreateOAuth2TokenRequestBody`), which is the key the operation receives it under.
async fn refresh(em: &Emulator, token: &str) -> Answer {
    call_unsigned(
        &em.router,
        "/v1/token",
        json!({
            "clientId": DEVTOOLS_CLIENT_ID,
            "grantType": REFRESH_TOKEN_GRANT,
            "refreshToken": token,
        }),
    )
    .await
}

/// A refresh is served from the store: the token the request presents has to name a
/// refresh token this service holds that is still active, and the call vends the
/// scoped-down AWS credentials that token carries — the SAME ones while they are still
/// live, which is what makes the flow "idempotent within token validity window", and the
/// refresh token back unchanged, since a refresh does not consume it.
#[tokio::test]
async fn a_refresh_vends_the_credentials_its_refresh_token_carries() {
    let em = emulator();
    let seeded = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-mcp.amazonaws.com", 3600),
        SystemTime::now(),
    );

    let first = refresh(&em, &seeded).await;
    assert_eq!(
        first.status, 200,
        "a refresh of a live refresh token must be served, got {} with {:?}",
        first.status, first.body
    );
    assert_eq!(
        first.string("tokenType"),
        SIGV4_TOKEN_TYPE,
        "the endpoint vends AWS SigV4 credentials, got {:?}",
        first.body
    );
    assert_eq!(
        first.string("refreshToken"),
        seeded.as_str(),
        "the refresh token is reported back unchanged, got {:?}",
        first.body
    );
    let expires_in = first.number("expiresIn").unwrap_or_default();
    assert!(
        (1..=900).contains(&expires_in),
        "expiresIn is inside ExpiresIn's published 1..900, got {expires_in}"
    );
    let credential = &first.body["accessToken"];
    for member in ["accessKeyId", "secretAccessKey", "sessionToken"] {
        assert!(
            credential[member].as_str().is_some_and(|v| !v.is_empty()),
            "case {member:?}: the vended credential carries every member AccessToken \
             declares, got {credential:?}"
        );
    }

    // The same refresh token, presented again inside the window the first call's
    // credentials live for: the same credential, not a second one.
    let again = refresh(&em, &seeded).await;
    assert_eq!(
        (again.status, &again.body["accessToken"]),
        (200, credential),
        "a repeated refresh inside the validity window must answer consistently, got {} \
         with {:?}",
        again.status,
        again.body
    );

    // And what it vended is held ON the refresh token, so revoking the token's chain
    // takes the refresh with it.
    let revoked = revoke(&em, &seeded).await;
    assert_eq!(
        revoked.status, 200,
        "revocation must answer 200, got {} with {:?}",
        revoked.status, revoked.body
    );
    let after = refresh(&em, &seeded).await;
    assert_eq!(
        (after.status, after.string("error")),
        (401, "TOKEN_EXPIRED"),
        "a revoked refresh token vends nothing, got {} with {:?}",
        after.status,
        after.body
    );
}

/// A refresh that names no refresh token this service holds that is usable vends nothing:
/// the rows differ along WHY it is unusable — a value the store never held, an
/// access-token-shaped value, a refresh token whose own lifetime has run out, and one
/// belonging to another account. Each is the modelled `AccessDeniedException` carrying
/// `TOKEN_EXPIRED`, at the HTTP 401 that shape's documentation maps that code to.
#[tokio::test]
async fn a_refresh_vends_nothing_for_a_token_it_cannot_act_on() {
    let em = emulator();
    let expired = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-mcp.amazonaws.com", 3600),
        SystemTime::now() - Duration::from_secs(7200),
    );
    let access = em.seed(
        new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 3600),
        SystemTime::now(),
    );
    let other_account = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-mcp.amazonaws.com", 3600),
        SystemTime::now(),
    );
    em.reassign_account(&other_account, "210987654321");

    let cases: Vec<(&str, String)> = vec![
        (
            "a value the store never held",
            format!("ASOR{}", "a".repeat(32)),
        ),
        ("an access token of this store", access),
        ("a refresh token past its lifetime", expired),
        ("a refresh token of another account", other_account),
        ("a value no Sign-In token could have", "not-a-token".to_string()),
    ];

    for (case, token) in cases {
        let answer = refresh(&em, &token).await;
        assert_eq!(
            (answer.status, answer.string("error")),
            (401, "TOKEN_EXPIRED"),
            "case {case:?}: expected the modelled refusal, got {} with {:?}",
            answer.status,
            answer.body
        );
    }
}

// ---------------------------------------------------------------------------------------
// The bearer-token and token-exchange grants, and the SIGN-IN SESSION every grant opens.
//
// `CreateBearerToken` and `CreateOAuth2TokenWithTokenExchange` are the other two grants of
// this service, and a grant OPENS a sign-in session: the record `GetSession` reports,
// `ListSessions` enumerates and `BatchRevokeSessions` revokes. Every case below drives those
// five operations over HTTP, and reads a session ARN back off the `signin_session` claim of
// the token the grant minted rather than guessing one.
// ---------------------------------------------------------------------------------------

/// `CreateBearerToken`'s route: `POST /v1/token?x-amz-token-request-type=bearer`.
const BEARER_TOKEN_ROUTE: &str = "/v1/token?x-amz-token-request-type=bearer";

/// `CreateOAuth2TokenWithTokenExchange`'s route.
const TOKEN_EXCHANGE_ROUTE: &str = "/v1/token?x-amz-oauth-token-method=token-exchange";

/// `GetSession`'s route.
const GET_SESSION_ROUTE: &str = "/get-session";

/// `ListSessions`' route.
const LIST_SESSIONS_ROUTE: &str = "/list-sessions";

/// `BatchRevokeSessions`' route.
const BATCH_REVOKE_SESSIONS_ROUTE: &str = "/batch-revoke-sessions";

/// The RFC 8693 grant of `TokenExchangeGrantType`'s
/// `^urn:ietf:params:oauth:grant-type:(token-exchange|jwt-bearer)$`.
const TOKEN_EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";

/// The RFC 7523 grant of the same pattern.
const JWT_BEARER_GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

/// The one `subjectTokenType` that exchange reads: "Currently only supports
/// "urn:ietf:params:oauth:token-type:jwt"".
const JWT_SUBJECT_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:jwt";

/// The `issuedTokenType` the token-exchange grant reports:
/// `IssuedOAuthAccessTokenType` is `^urn:ietf:params:oauth:token-type:access_token$`.
const ISSUED_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

/// `BearerTokenType`, modelled `^Bearer$`. Spelled out here rather than imported, so a
/// wrong value in `src` fails this test.
const BEARER_TOKEN_TYPE: &str = "Bearer";

/// The documented maximum lifetime of a bearer token, and the one a request that states no
/// `durationSeconds` gets: "from 300 (5 minutes) up to the maximum allowed for the service,
/// currently 43200 (12 hours). If omitted, the token is valid for 12 hours".
const BEARER_TOKEN_MAX_DURATION: i64 = 43_200;

/// `TokenExpiresIn`'s ceiling, which the exchanged token's lifetime is "the minimum of the
/// provided token's validity and" — `@range(min: 1, max: 3600)`.
const EXCHANGED_TOKEN_CEILING: i64 = 3600;

/// `SessionStatus`' two members.
const ACTIVE: &str = "ACTIVE";
const REVOKED: &str = "REVOKED";

/// The `error` code and the sentence this service states for a resource that does not
/// exist, which is also what a per-session failure of a batch revoke carries.
const RESOURCE_NOT_FOUND_CODE: &str = "RESOURCE_NOT_FOUND";
const RESOURCE_NOT_FOUND_MESSAGE: &str = "Requested resource not found";

/// One row of [`a_bearer_token_lasts_the_duration_the_grant_admits`]: the case, the
/// `resource` the token is for, the `durationSeconds` the request states, and either the
/// lifetime the answer must promise or the error shape the refusal must carry.
type DurationRow = (&'static str, String, Option<i64>, Result<i64, &'static str>);

/// One row of [`a_token_exchange_mints_a_token_for_the_grant_it_presents`]: the case, the
/// request, the `issuedTokenType`, `resource` and `scope` the answer must report, and the
/// lifetime it must promise.
type GrantRow = (
    &'static str,
    Value,
    Option<&'static str>,
    Option<&'static str>,
    Option<String>,
    i64,
);

async fn create_bearer_token(em: &Emulator, request: Value) -> Answer {
    call(&em.router, BEARER_TOKEN_ROUTE, request).await
}

async fn exchange(em: &Emulator, request: Value) -> Answer {
    call(&em.router, TOKEN_EXCHANGE_ROUTE, request).await
}

async fn get_session(em: &Emulator, request: Value) -> Answer {
    call(&em.router, GET_SESSION_ROUTE, request).await
}

async fn list_sessions(em: &Emulator, request: Value) -> Answer {
    call(&em.router, LIST_SESSIONS_ROUTE, request).await
}

async fn batch_revoke_sessions(em: &Emulator, request: Value) -> Answer {
    call(&em.router, BATCH_REVOKE_SESSIONS_ROUTE, request).await
}

/// The sign-in session the stored token `token` is bound to, read off the `signin_session`
/// claim introspection reports — the one member that names it, so no case guesses an ARN.
async fn session_of(em: &Emulator, token: &str) -> String {
    let claims = introspect(em, json!({"token": token})).await;
    assert_eq!(
        (claims.status, claims.body["active"].as_bool()),
        (200, Some(true)),
        "introspection must report the minted token as active, got {} with {:?}",
        claims.status,
        claims.body
    );
    let session = claims.string("signin_session").to_string();
    assert!(
        !session.is_empty(),
        "a minted token must name the sign-in session it is bound to, got {:?}",
        claims.body
    );
    session
}

/// A bearer token scoped to `resource`, and the session the grant opened for it.
async fn bearer_token_with_session(em: &Emulator, resource: &str) -> (String, String) {
    let created = create_bearer_token(
        em,
        json!({"grant_type": CLIENT_CREDENTIALS, "resource": resource}),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the bearer-token grant must be served, got {} with {:?}",
        created.status, created.body
    );
    let token = created.string("access_token").to_string();
    let session = session_of(em, &token).await;
    (token, session)
}

/// A compact JWS carrying `claims` under the algorithm `alg`, with `signature` as its third
/// segment: the three-segment form RFC 7515 §3.1 defines.
///
/// NOTHING verifies it — the issuer of an assertion publishes its key at its own endpoint,
/// outside this emulator — so what the form has to carry is a signature SEGMENT, not a
/// signature that checks out. That is also why a case can state the segment itself: an empty
/// one is the unsecured form, which is a token no issuer signed.
fn token_under(alg: &str, claims: Value, signature: &str) -> String {
    let segment = |bytes: &[u8]| ::service_common::jwt::encode_base64url(bytes);
    format!(
        "{}.{}.{}",
        segment(format!(r#"{{"alg":"{alg}","typ":"JWT"}}"#).as_bytes()),
        segment(claims.to_string().as_bytes()),
        signature
    )
}

/// A readable, signed token carrying `claims`, as an issuer outside this emulator mints one.
fn signed_token(claims: Value) -> String {
    token_under("RS256", claims, "aW5zdGFuY2Utc2lnbmF0dXJl")
}

/// A token carrying `claims` that THIS EMULATOR issued: the value, recorded in the shared
/// registry of issued web identity tokens the way the service that MINTS one records it
/// (`cognito-identity:GetOpenIdToken`, an Amazon EKS projected service-account token).
///
/// That registry is what the token exchange vouches for a presented token by — no issuer
/// outside this process publishes a verification key here — and it is written by another
/// service's operation, so a case of THIS suite seeds the issuance through the same registry
/// over the one shared engine the router serves from. The end-to-end leg, where Amazon
/// Cognito Identity really mints the token and SignIn exchanges it, is
/// `core/router/tests/all/signin_token_exchange_of_an_emulator_issued_token.rs`.
fn emulator_issued(em: &Emulator, claims: Value) -> String {
    let token = signed_token(claims.clone());
    let expires_at = UNIX_EPOCH
        + Duration::from_secs(
            claims["exp"]
                .as_u64()
                .expect("every seeded issuance states the exp it was issued with"),
        );
    em.engine
        .state::<::service_common::web_identity_tokens::IssuedWebIdentityTokens>()
        .lock()
        .record(
            token.clone(),
            ::service_common::web_identity_tokens::IssuedWebIdentity {
                issuer: claims["iss"].as_str().unwrap_or_default().to_string(),
                audience: claims["client_id"].as_str().unwrap_or_default().to_string(),
                subject: claims["sub"].as_str().unwrap_or_default().to_string(),
                authentication_methods: Vec::new(),
                expires_at,
                principal_tags: Vec::new(),
            },
            SystemTime::now(),
        );
    token
}

/// A bearer token lasts the lifetime the grant admits, and nothing else.
///
/// The rows differ along `durationSeconds`: no duration at all, each published bound, an
/// interior value, and one step past each bound — plus a different `resource` per row, so no
/// row can be passing because of one resource. Source for the bounds:
/// `CreateBearerTokenRequest$durationSeconds` ("from 300 (5 minutes) up to the maximum
/// allowed for the service, currently 43200 (12 hours). If omitted, the token is valid for
/// 12 hours") over `TokenDuration`'s own `@range(min: 300)`.
#[tokio::test]
async fn a_bearer_token_lasts_the_duration_the_grant_admits() {
    let cases: Vec<DurationRow> = vec![
        (
            "no duration at all: the documented 12 hours",
            "ecr.amazonaws.com".to_string(),
            None,
            Ok(BEARER_TOKEN_MAX_DURATION),
        ),
        (
            "the 300-second floor",
            "a".to_string(),
            Some(300),
            Ok(300),
        ),
        (
            "an interior hour",
            "bedrock-runtime.us-west-2.amazonaws.com".to_string(),
            Some(3600),
            Ok(3600),
        ),
        (
            "the 43200-second ceiling",
            "r".repeat(2048),
            Some(BEARER_TOKEN_MAX_DURATION),
            Ok(BEARER_TOKEN_MAX_DURATION),
        ),
        (
            "one second past the ceiling",
            "ecr.amazonaws.com".to_string(),
            Some(BEARER_TOKEN_MAX_DURATION + 1),
            Err("ValidationException"),
        ),
        (
            "a whole day, well past the ceiling",
            "ecr.amazonaws.com".to_string(),
            Some(86_400),
            Err("ValidationException"),
        ),
        (
            "one second below the floor",
            "ecr.amazonaws.com".to_string(),
            Some(299),
            Err("ValidationException"),
        ),
        (
            "no lifetime at all",
            "ecr.amazonaws.com".to_string(),
            Some(0),
            Err("ValidationException"),
        ),
    ];

    let em = emulator();
    let mut minted = Vec::new();
    for (case, resource, duration, expected) in &cases {
        let mut request = json!({"grant_type": CLIENT_CREDENTIALS, "resource": resource});
        if let Some(duration) = duration {
            request["duration"] = json!(duration);
        }
        let answer = create_bearer_token(&em, request).await;
        let lifetime = match expected {
            Err(code) => {
                assert_eq!(
                    (answer.status, answer.error_code()),
                    (400, *code),
                    "case {case:?}: expected the modelled refusal, got {} with {:?}",
                    answer.status,
                    answer.body
                );
                continue;
            }
            Ok(lifetime) => *lifetime,
        };

        assert_eq!(
            answer.status, 200,
            "case {case:?}: the grant must be served, got {} with {:?}",
            answer.status, answer.body
        );
        let token = answer.string("access_token").to_string();
        assert!(
            matches_introspection_token(&token),
            "case {case:?}: the token must be one this service's introspection accepts, \
             got {token:?}"
        );
        assert_eq!(
            answer.string("token_type"),
            BEARER_TOKEN_TYPE,
            "case {case:?}: the token type is always Bearer, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.number("expires_in"),
            Some(lifetime),
            "case {case:?}: expected a {lifetime}-second lifetime, got {:?}",
            answer.body
        );
        assert!(
            !minted.contains(&token),
            "case {case:?}: every call mints its own token, but {token:?} was handed out twice"
        );
        minted.push(token.clone());

        // The lifetime the call promised is the one the stored record carries, which is
        // what introspection computes `exp` from.
        let claims = introspect(&em, json!({"token": &token})).await;
        assert_eq!(
            claims.body["active"].as_bool(),
            Some(true),
            "case {case:?}: the minted token must introspect as active, got {:?}",
            claims.body
        );
        assert_eq!(
            claims
                .number("exp")
                .zip(claims.number("iat"))
                .map(|(exp, iat)| exp - iat),
            Some(lifetime),
            "case {case:?}: the stored record must carry the promised lifetime, got {:?}",
            claims.body
        );
        assert_eq!(
            (claims.string("aud"), claims.string("client_id")),
            (resource.as_str(), IAM_CLIENT_CREDENTIALS_CLIENT_ID),
            "case {case:?}: the token is scoped to the requested resource and names the \
             client-credentials client, got {:?}",
            claims.body
        );
    }
}

/// A grant OPENS a sign-in session, and `GetSession` reports that session's own record.
#[tokio::test]
async fn a_grant_opens_a_session_that_get_session_reports() {
    let em = emulator();
    let before = now_epoch();
    let (token, session_arn) = bearer_token_with_session(&em, "ecr.amazonaws.com").await;
    let after = now_epoch();

    let prefix = format!("arn:aws:signin:{REGION}:{EMULATOR_ACCOUNT}:session/");
    let session_id = session_arn.strip_prefix(&prefix).unwrap_or_default();
    assert!(
        matches_uuid(session_id),
        "the session ARN must be {prefix}{{uuid}}, got {session_arn:?}"
    );

    let read = get_session(&em, json!({"sessionArn": &session_arn})).await;
    assert_eq!(
        read.status, 200,
        "the session the grant opened must be readable, got {} with {:?}",
        read.status, read.body
    );
    let reported = [
        ("sessionArn", session_arn.as_str()),
        ("principalArn", SUBJECT),
        ("status", ACTIVE),
        ("resource", "ecr.amazonaws.com"),
        ("clientId", IAM_CLIENT_CREDENTIALS_CLIENT_ID),
        ("issuedInRegion", REGION),
        ("userAgent", CLIENT_USER_AGENT),
    ];
    for (member, expected) in reported {
        assert_eq!(
            read.string(member),
            expected,
            "case {member:?}: expected {expected:?}, got {:?}",
            read.body
        );
    }
    for absent in ["role", "lastUsedAt", "originSessionArn"] {
        assert!(
            !read.has(absent),
            "case {absent:?}: a session opened by an IAM principal's own grant reports no \
             {absent}, got {:?}",
            read.body
        );
    }
    let issued_at = read.number("issuedAt").unwrap_or_default();
    assert!(
        (before..=after).contains(&issued_at),
        "the session was opened during this call, so issuedAt must be in \
         {before}..={after}, got {:?}",
        read.body
    );
    assert_eq!(
        read.number("expiresAt"),
        Some(issued_at + BEARER_TOKEN_MAX_DURATION),
        "the session lasts as long as the token minted in it, got {:?}",
        read.body
    );
    // And the token really is bound to that session, so the claim and the record agree.
    assert_eq!(
        session_of(&em, &token).await,
        session_arn,
        "the token's signin_session claim must name the session that was opened"
    );

    // A session this service never opened is not found — reported with this service's own
    // not-found code and sentence.
    let unknown = get_session(
        &em,
        json!({"sessionArn": format!("{prefix}00000000-0000-4000-8000-000000000000")}),
    )
    .await;
    assert_eq!(
        (
            unknown.status,
            unknown.error_code(),
            unknown.string("error"),
            unknown.string("message")
        ),
        (
            404,
            "ResourceNotFoundException",
            RESOURCE_NOT_FOUND_CODE,
            RESOURCE_NOT_FOUND_MESSAGE
        ),
        "an unopened session must be reported as not found, got {} with {:?}",
        unknown.status,
        unknown.body
    );
}

/// Whose sessions a request may read, list and revoke is `principalArn`'s rule, and the
/// three operations apply the same one.
///
/// The rows are the forms `PrincipalArnFilter` admits — an absent filter, the owning
/// identity, the account-wide wildcard, and identities of the same and of another account —
/// and what each one must see of the caller's one session.
#[tokio::test]
async fn whose_sessions_a_request_sees_is_the_principal_filter_rule() {
    let em = emulator();
    let (_, session_arn) = bearer_token_with_session(&em, "ecr.amazonaws.com").await;

    let cases: Vec<(&str, Option<String>, bool)> = vec![
        ("no filter at all: the caller's own sessions", None, true),
        ("the owning identity by ARN", Some(SUBJECT.to_string()), true),
        (
            "every identity of the owning account",
            Some(format!("arn:aws:iam::{EMULATOR_ACCOUNT}:*")),
            true,
        ),
        (
            "another user of the same account",
            Some(format!("arn:aws:iam::{EMULATOR_ACCOUNT}:user/someone-else")),
            false,
        ),
        (
            "a role of the same account",
            Some(format!("arn:aws:iam::{EMULATOR_ACCOUNT}:role/Admin")),
            false,
        ),
        (
            "the root of the same account",
            Some(format!("arn:aws:iam::{EMULATOR_ACCOUNT}:root")),
            false,
        ),
        (
            "every identity of another account",
            Some("arn:aws:iam::123456789012:*".to_string()),
            false,
        ),
        (
            "the same user name in another account",
            Some("arn:aws:iam::123456789012:user/emulator".to_string()),
            false,
        ),
        (
            "a federated user",
            Some(format!(
                "arn:aws:sts::{EMULATOR_ACCOUNT}:federated-user/someone"
            )),
            false,
        ),
    ];

    for (case, principal, visible) in &cases {
        let mut read_request = json!({"sessionArn": &session_arn});
        let mut list_request = json!({});
        let mut revoke_request = json!({"sessionArns": [&session_arn]});
        if let Some(principal) = principal {
            read_request["principalArn"] = json!(principal);
            list_request["principalArn"] = json!(principal);
            revoke_request["principalArn"] = json!(principal);
        }

        let read = get_session(&em, read_request).await;
        let listed = list_sessions(&em, list_request).await;
        let listed_arns: Vec<&str> = listed.body["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| item["sessionArn"].as_str().unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();

        if *visible {
            assert_eq!(
                read.status, 200,
                "case {case:?}: the session must be readable, got {} with {:?}",
                read.status, read.body
            );
            assert_eq!(
                listed_arns,
                vec![session_arn.as_str()],
                "case {case:?}: the session must be listed, got {:?}",
                listed.body
            );
            continue;
        }

        assert_eq!(
            (read.status, read.error_code()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a session of another identity or account is reported as not \
             found, got {} with {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            (listed.status, listed_arns.as_slice()),
            (200, [].as_slice()),
            "case {case:?}: listing another identity's sessions is an empty page, not a \
             failure, got {} with {:?}",
            listed.status,
            listed.body
        );
        // Nor may it be revoked: the batch reports that session as not found, and the
        // session itself is left alone (checked once after the loop).
        let revoked = batch_revoke_sessions(&em, revoke_request).await;
        assert_eq!(
            (
                revoked.status,
                &revoked.body["revokedSessions"],
                &revoked.body["errors"]
            ),
            (
                200,
                &json!([]),
                &json!([{
                    "sessionArn": session_arn,
                    "code": RESOURCE_NOT_FOUND_CODE,
                    "message": RESOURCE_NOT_FOUND_MESSAGE,
                }])
            ),
            "case {case:?}: a session this caller does not have is a per-session failure, \
             got {} with {:?}",
            revoked.status,
            revoked.body
        );
    }

    assert_eq!(
        get_session(&em, json!({"sessionArn": &session_arn}))
            .await
            .string("status"),
        ACTIVE,
        "no refused revoke may have touched the session"
    );
}

/// Revoking a session revokes the tokens minted in it, reports every ARN the request named
/// exactly once, and succeeds again for a session that is already revoked.
#[tokio::test]
async fn revoking_a_session_revokes_its_tokens_and_is_idempotent() {
    let em = emulator();
    let (token, session_arn) = bearer_token_with_session(&em, "ecr.amazonaws.com").await;
    let (other_token, other_session) = bearer_token_with_session(&em, "glue.amazonaws.com").await;
    let unknown = format!(
        "arn:aws:signin:{REGION}:{EMULATOR_ACCOUNT}:session/11111111-1111-4111-8111-111111111111"
    );

    let answer = batch_revoke_sessions(
        &em,
        json!({"sessionArns": [&session_arn, &unknown], "reason": "a laptop went missing"}),
    )
    .await;
    assert_eq!(
        (
            answer.status,
            &answer.body["revokedSessions"],
            &answer.body["errors"]
        ),
        (
            200,
            &json!([{"sessionArn": session_arn}]),
            &json!([{
                "sessionArn": unknown,
                "code": RESOURCE_NOT_FOUND_CODE,
                "message": RESOURCE_NOT_FOUND_MESSAGE,
            }])
        ),
        "the two lists together must name every ARN the request carried, got {} with {:?}",
        answer.status,
        answer.body
    );

    assert_eq!(
        get_session(&em, json!({"sessionArn": &session_arn}))
            .await
            .string("status"),
        REVOKED,
        "a revoked session is still reported, as REVOKED"
    );
    assert_eq!(
        introspect(&em, json!({"token": &token})).await.body,
        json!({"active": false}),
        "a token of a revoked session is no longer active"
    );
    assert_eq!(
        get_session(&em, json!({"sessionArn": &other_session}))
            .await
            .string("status"),
        ACTIVE,
        "another session must be untouched by the revoke"
    );
    assert_eq!(
        introspect(&em, json!({"token": &other_token}))
            .await
            .body["active"]
            .as_bool(),
        Some(true),
        "and so must its token be"
    );

    let again = batch_revoke_sessions(&em, json!({"sessionArns": [&session_arn]})).await;
    assert_eq!(
        (
            again.status,
            &again.body["revokedSessions"],
            &again.body["errors"]
        ),
        (200, &json!([{"sessionArn": session_arn}]), &json!([])),
        "revoking an already revoked session succeeds, got {} with {:?}",
        again.status,
        again.body
    );
}

/// One call revokes up to the five sessions `sessionArns` admits, and a request outside
/// that bound is refused before anything is revoked.
#[tokio::test]
async fn a_batch_revoke_spans_every_size_the_list_admits() {
    let em = emulator();
    let mut opened = Vec::new();
    for resource in [
        "ecr.amazonaws.com",
        "glue.amazonaws.com",
        "a",
        "bedrock-runtime.us-west-2.amazonaws.com",
        "codeartifact.amazonaws.com",
    ] {
        opened.push(bearer_token_with_session(&em, resource).await.1);
    }

    // `sessionArns` is `@length(min: 1, max: 5)`: the whole admitted size, then one step
    // outside each bound.
    let all_five = batch_revoke_sessions(&em, json!({"sessionArns": &opened})).await;
    let revoked: Vec<&str> = all_five.body["revokedSessions"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["sessionArn"].as_str().unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (all_five.status, revoked, &all_five.body["errors"]),
        (
            200,
            opened.iter().map(String::as_str).collect::<Vec<&str>>(),
            &json!([])
        ),
        "five sessions must be revoked in the order the request named them, got {} with \
         {:?}",
        all_five.status,
        all_five.body
    );
    for session_arn in &opened {
        assert_eq!(
            get_session(&em, json!({"sessionArn": session_arn}))
                .await
                .string("status"),
            REVOKED,
            "session {session_arn:?} must report the revocation"
        );
    }

    let over = batch_revoke_sessions(
        &em,
        json!({"sessionArns": opened.iter().chain(opened.first()).collect::<Vec<&String>>()}),
    )
    .await;
    let none = batch_revoke_sessions(&em, json!({"sessionArns": []})).await;
    for (case, answer) in [("six sessions", over), ("no session at all", none)] {
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, "ValidationException"),
            "case {case:?}: a list outside the modelled bound is refused, got {} with {:?}",
            answer.status,
            answer.body
        );
    }
}

/// `ListSessions` serves every session of the caller exactly once, whatever page size it is
/// asked for, and refuses a continuation token it never issued.
#[tokio::test]
async fn list_sessions_pages_over_every_session_once() {
    let em = emulator();
    let mut opened = Vec::new();
    for resource in [
        "ecr.amazonaws.com",
        "glue.amazonaws.com",
        "a",
        "bedrock-runtime.us-west-2.amazonaws.com",
        "codeartifact.amazonaws.com",
    ] {
        opened.push(bearer_token_with_session(&em, resource).await.1);
    }
    opened.sort();

    // Every page size from one session at a time to all of them, plus the page size the
    // request states none for.
    for page_size in [Some(1), Some(2), Some(3), Some(5), None] {
        let mut served: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = json!({});
            if let Some(page_size) = page_size {
                request["maxResults"] = json!(page_size);
            }
            if let Some(token) = &next_token {
                request["nextToken"] = json!(token);
            }
            let page = list_sessions(&em, request).await;
            assert_eq!(
                page.status, 200,
                "case {page_size:?}: a page must be served, got {} with {:?}",
                page.status, page.body
            );
            let items = page.body["items"].as_array().cloned().unwrap_or_default();
            assert!(
                page_size.is_none_or(|size| items.len() <= size),
                "case {page_size:?}: a page must hold at most {page_size:?} sessions, got \
                 {} of them",
                items.len()
            );
            served.extend(
                items
                    .iter()
                    .map(|item| item["sessionArn"].as_str().unwrap_or_default().to_string()),
            );
            next_token = page.body["nextToken"].as_str().map(str::to_string);
            pages += 1;
            if next_token.is_none() || pages > opened.len() + 1 {
                break;
            }
        }
        assert!(
            next_token.is_none(),
            "case {page_size:?}: paging must terminate, but page {pages} still handed out a \
             continuation token"
        );
        let mut unique = served.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            served.len(),
            "case {page_size:?}: no session may be served twice, got {served:?}"
        );
        assert_eq!(
            unique, opened,
            "case {page_size:?}: every session of the caller must be served"
        );
    }

    for token in ["deadbeef", "0", "not-a-session-id", "AAAA="] {
        let refused = list_sessions(&em, json!({"nextToken": token})).await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, "ValidationException"),
            "case {token:?}: a continuation token this operation never issued is refused, \
             got {} with {:?}",
            refused.status,
            refused.body
        );
    }
}

/// `ListSessions` combines every filter it declares with a logical AND.
///
/// The rows differ along each filter in turn and in combination, over two sessions that
/// differ in status, in the client that opened them and in the resource they are bound to.
#[tokio::test]
async fn list_sessions_combines_every_filter_with_a_logical_and() {
    let em = emulator();
    let opened_around = now_epoch();
    let (_, bearer_session) = bearer_token_with_session(&em, "ecr.amazonaws.com").await;

    // A session of ANOTHER client: the JWT-bearer grant names the OAuth client it speaks
    // for, so the session it opens carries that client id.
    let client_id = "example-client";
    let exchanged = exchange(
        &em,
        json!({
            "grant_type": JWT_BEARER_GRANT,
            "assertion": emulator_issued(&em, json!({
                "iss": "issuer.example",
                "sub": "user-1",
                "client_id": client_id,
                "resource": "glue.amazonaws.com",
                "exp": now_epoch() + 900,
            })),
            "client_id": client_id,
        }),
    )
    .await;
    assert_eq!(
        exchanged.status, 200,
        "the JWT-bearer grant must be served, got {} with {:?}",
        exchanged.status, exchanged.body
    );
    let exchanged_session = session_of(&em, exchanged.string("access_token")).await;
    batch_revoke_sessions(&em, json!({"sessionArns": [&bearer_session]})).await;

    let both = vec![bearer_session.clone(), exchanged_session.clone()];
    let cases: Vec<(&str, Value, Vec<String>)> = vec![
        ("no filter: every session of the caller", json!({}), both.clone()),
        (
            "status ACTIVE",
            json!({"status": ACTIVE}),
            vec![exchanged_session.clone()],
        ),
        (
            "status REVOKED",
            json!({"status": REVOKED}),
            vec![bearer_session.clone()],
        ),
        (
            "the client-credentials client",
            json!({"clientId": IAM_CLIENT_CREDENTIALS_CLIENT_ID}),
            vec![bearer_session.clone()],
        ),
        (
            "the JWT-bearer client",
            json!({"clientId": client_id}),
            vec![exchanged_session.clone()],
        ),
        (
            "a client that opened no session",
            json!({"clientId": "another-client"}),
            vec![],
        ),
        (
            "issued at or after a minute ago",
            json!({"issuedAfter": opened_around - 60}),
            both.clone(),
        ),
        (
            "issued at or after a minute from now",
            json!({"issuedAfter": opened_around + 60}),
            vec![],
        ),
        (
            "issued before a minute from now",
            json!({"issuedBefore": opened_around + 60}),
            both.clone(),
        ),
        (
            "issued before a minute ago",
            json!({"issuedBefore": opened_around - 60}),
            vec![],
        ),
        (
            "a window around both sessions",
            json!({"issuedAfter": opened_around - 60, "issuedBefore": opened_around + 60}),
            both.clone(),
        ),
        (
            "an active session of the client-credentials client: both filters hold of \
             neither",
            json!({"status": ACTIVE, "clientId": IAM_CLIENT_CREDENTIALS_CLIENT_ID}),
            vec![],
        ),
        (
            "a revoked session of the client-credentials client",
            json!({"status": REVOKED, "clientId": IAM_CLIENT_CREDENTIALS_CLIENT_ID}),
            vec![bearer_session.clone()],
        ),
        (
            "every filter at once",
            json!({
                "principalArn": SUBJECT,
                "status": ACTIVE,
                "clientId": client_id,
                "issuedAfter": opened_around - 60,
                "issuedBefore": opened_around + 60,
            }),
            vec![exchanged_session.clone()],
        ),
    ];

    for (case, request, expected) in &cases {
        let page = list_sessions(&em, request.clone()).await;
        assert_eq!(
            page.status, 200,
            "case {case:?}: the page must be served, got {} with {:?}",
            page.status, page.body
        );
        let mut served: Vec<String> = page.body["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| item["sessionArn"].as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        served.sort();
        let mut wanted = expected.clone();
        wanted.sort();
        assert_eq!(
            served, wanted,
            "case {case:?}: expected {wanted:?}, got {:?}",
            page.body
        );
    }
}

/// The token exchange mints a token for the grant it presents, and reports what that
/// grant's own documentation says each grant reports.
#[tokio::test]
async fn a_token_exchange_mints_a_token_for_the_grant_it_presents() {
    let em = emulator();
    let policy = format!("arn:aws:iam::{EMULATOR_ACCOUNT}:policy/MyPolicy");
    let aws_policy = "arn:aws:iam::aws:policy/ReadOnlyAccess";
    let two_policies = format!("{policy} {aws_policy}");
    let reordered = format!("{aws_policy} {policy}");

    // (case, request, issued_token_type, resource reported, scope reported, lifetime)
    let cases: Vec<GrantRow> = vec![
        (
            "a subject token good for fifteen minutes",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": emulator_issued(&em, json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 900})),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            Some(ISSUED_ACCESS_TOKEN_TYPE),
            None,
            None,
            900,
        ),
        (
            "a subject token good for longer than an hour: the hour is the ceiling",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": emulator_issued(&em, json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 7200})),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            Some(ISSUED_ACCESS_TOKEN_TYPE),
            None,
            None,
            EXCHANGED_TOKEN_CEILING,
        ),
        (
            "a subject token with session policies, which this grant does not report back",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": emulator_issued(&em, json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 600})),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
                "scope": two_policies.clone(),
            }),
            Some(ISSUED_ACCESS_TOKEN_TYPE),
            None,
            None,
            600,
        ),
        (
            "an assertion that claims the resource and the scope",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "resource": "glue.amazonaws.com",
                    "scope": two_policies.clone(),
                    "exp": now_epoch() + 900,
                })),
            }),
            None,
            Some("glue.amazonaws.com"),
            Some(two_policies.clone()),
            900,
        ),
        (
            "an assertion whose claims the request restates, the scope in another order",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "client_id": "example-client",
                    "resource": "glue.amazonaws.com",
                    "scope": two_policies.clone(),
                    "exp": now_epoch() + 450,
                })),
                "client_id": "example-client",
                "resource": "glue.amazonaws.com",
                "scope": reordered.clone(),
            }),
            None,
            Some("glue.amazonaws.com"),
            Some(reordered.clone()),
            450,
        ),
        (
            "an assertion with no resource claim, which the request has to carry",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 300})),
                "resource": "bedrock-runtime.us-west-2.amazonaws.com",
            }),
            None,
            Some("bedrock-runtime.us-west-2.amazonaws.com"),
            None,
            300,
        ),
    ];

    for (case, request, issued_token_type, resource, scope, lifetime) in &cases {
        let answer = exchange(&em, request.clone()).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the exchange must be served, got {} with {:?}",
            answer.status, answer.body
        );
        let token = answer.string("access_token").to_string();
        assert!(
            matches_introspection_token(&token),
            "case {case:?}: the minted token must be one this service's introspection \
             accepts, got {token:?}"
        );
        assert_eq!(
            answer.string("token_type"),
            BEARER_TOKEN_TYPE,
            "case {case:?}: the token type is always Bearer, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["issued_token_type"].as_str(),
            *issued_token_type,
            "case {case:?}: expected issued_token_type {issued_token_type:?}, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["resource"].as_str(),
            *resource,
            "case {case:?}: expected the resource {resource:?} to be reported, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["scope"].as_str(),
            scope.as_deref(),
            "case {case:?}: expected the scope {scope:?} to be reported, got {:?}",
            answer.body
        );
        // "the minimum of the provided token's validity and 1 hour", computed from the
        // issuance's own window: the clock runs between the row stating that window and the
        // call being served, so the lifetime is that minimum less however long that took.
        // The slack is generous and far smaller than the gap between any two rows'
        // expectations, so no row can pass on another's value.
        let reported = answer.number("expires_in").unwrap_or_default();
        assert!(
            (lifetime - 60..=*lifetime).contains(&reported),
            "case {case:?}: expected a lifetime just under {lifetime} seconds, got {reported}"
        );

        // The minted token is a token of this service: it introspects to the claims it was
        // minted with, scoped to the resource the grant resolved to.
        let claims = introspect(&em, json!({"token": &token})).await;
        assert_eq!(
            (claims.body["active"].as_bool(), claims.string("aud")),
            (
                Some(true),
                resource.unwrap_or_else(|| request["resource"].as_str().unwrap_or_default())
            ),
            "case {case:?}: the minted token must introspect to the resource it is scoped \
             to, got {:?}",
            claims.body
        );
    }

    // `CreateOAuth2TokenWithTokenExchange` lists NO auth scheme, so its client addresses it
    // with no routing signal at all. That request must be served by this service too — what
    // stands in for a caller credential is the token it presents, which is one this emulator
    // issued.
    let unsigned = call_unsigned(
        &em.router,
        TOKEN_EXCHANGE_ROUTE,
        json!({
            "grant_type": TOKEN_EXCHANGE_GRANT,
            "subject_token": emulator_issued(&em, json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 900})),
            "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
            "resource": "glue.amazonaws.com",
        }),
    )
    .await;
    assert_eq!(
        (unsigned.status, unsigned.string("token_type")),
        (200, BEARER_TOKEN_TYPE),
        "the anonymous exchange must be served to a client that names no service, got {} \
         with {:?}",
        unsigned.status,
        unsigned.body
    );
}

/// A grant the exchange cannot act on mints nothing, and each class of refusal is the one
/// the model declares for it.
///
/// The rows differ along WHY: a parameter the grant requires and the request does not carry,
/// a subject-token type this exchange does not read, a presented token that is not a signed
/// JWT inside its own window, a token no issuance of this emulator covers, a request that
/// contradicts the assertion it presents, and a scope that is not a list of IAM managed
/// policy ARNs.
#[tokio::test]
async fn an_exchange_refuses_a_grant_it_cannot_act_on() {
    let em = emulator();
    let live = json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() + 900});
    // The same claims, as a token this emulator ISSUED: a row about a parameter rule or a
    // claim mismatch presents one of these, so what it is refused for is that rule and not
    // the vouching the row above it covers.
    let issued = emulator_issued(&em, live.clone());
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a token no issuance of this emulator covers",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(json!({
                    "iss": "issuer.example",
                    "sub": "a subject no issuance of this emulator names",
                    "exp": now_epoch() + 900,
                })),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "no subject token",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "no subject token type",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(live.clone()),
                "resource": "glue.amazonaws.com",
            }),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "a subject token type this exchange does not read",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(live.clone()),
                "subject_token_type": "urn:ietf:params:oauth:token-type:saml2",
                "resource": "glue.amazonaws.com",
            }),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "no resource, which this grant always requires",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(live.clone()),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
            }),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "no assertion",
            json!({"grant_type": JWT_BEARER_GRANT, "resource": "glue.amazonaws.com"}),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "an assertion with no resource claim and a request that names none either",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": &issued,
            }),
            "ValidationException",
            "INVALID_REQUEST",
        ),
        (
            "a subject token past its own expiry",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(json!({"iss": "issuer.example", "sub": "u", "exp": now_epoch() - 60})),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a subject token that names no expiry at all",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(json!({"iss": "issuer.example", "sub": "u"})),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a subject token that is not yet valid",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": signed_token(json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "nbf": now_epoch() + 600,
                    "exp": now_epoch() + 900,
                })),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a subject token that is no JSON Web Token",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": "an-opaque-token-value",
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "an unsecured subject token, which no issuer signed",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": token_under("none", live.clone(), "aXRz"),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a subject token with an empty signature segment",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": token_under("RS256", live.clone(), ""),
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a request naming a client the assertion does not claim",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "client_id": "example-client",
                    "exp": now_epoch() + 900,
                })),
                "client_id": "another-client",
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a request naming a client the assertion claims nothing about",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": &issued,
                "client_id": "example-client",
                "resource": "glue.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a request naming a resource the assertion claims another value for",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "resource": "glue.amazonaws.com",
                    "exp": now_epoch() + 900,
                })),
                "resource": "ecr.amazonaws.com",
            }),
            "InvalidGrantException",
            "invalid_grant",
        ),
        (
            "a scope that names no IAM managed policy",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": &issued,
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
                "scope": "read write",
            }),
            "InvalidScopeException",
            "invalid_scope",
        ),
        (
            "a scope with one entry that is not a managed policy ARN",
            json!({
                "grant_type": TOKEN_EXCHANGE_GRANT,
                "subject_token": &issued,
                "subject_token_type": JWT_SUBJECT_TOKEN_TYPE,
                "resource": "glue.amazonaws.com",
                "scope": format!("arn:aws:iam::{EMULATOR_ACCOUNT}:policy/MyPolicy arn:aws:iam::{EMULATOR_ACCOUNT}:role/Admin"),
            }),
            "InvalidScopeException",
            "invalid_scope",
        ),
        (
            "a scope the assertion does not claim",
            json!({
                "grant_type": JWT_BEARER_GRANT,
                "assertion": emulator_issued(&em, json!({
                    "iss": "issuer.example",
                    "sub": "u",
                    "resource": "glue.amazonaws.com",
                    "scope": format!("arn:aws:iam::{EMULATOR_ACCOUNT}:policy/MyPolicy"),
                    "exp": now_epoch() + 900,
                })),
                "scope": "arn:aws:iam::aws:policy/AdministratorAccess",
            }),
            "InvalidScopeException",
            "invalid_scope",
        ),
    ];

    for (case, request, shape, error_code) in &cases {
        let answer = exchange(&em, request.clone()).await;
        assert_eq!(
            (answer.status, answer.error_code(), answer.string("error")),
            (400, *shape, *error_code),
            "case {case:?}: expected the modelled refusal, got {} with {:?}",
            answer.status,
            answer.body
        );
    }

    // Nothing was granted, so no session was opened and no token minted: a refusal that
    // left state behind would show up here.
    let listed = list_sessions(&em, json!({})).await;
    assert_eq!(
        (listed.status, &listed.body["items"]),
        (200, &json!([])),
        "a refused exchange must mint nothing, got {} with {:?}",
        listed.status,
        listed.body
    );
}

/// `at` as whole seconds since the Unix epoch, the unit a session reports its instants in.
fn epoch_of(at: SystemTime) -> i64 {
    i64::try_from(
        at.duration_since(UNIX_EPOCH)
            .expect("the instant is after the Unix epoch")
            .as_secs(),
    )
    .expect("the epoch second fits in an i64")
}

/// The sessions of the caller, by ARN, as `ListSessions` serves them.
async fn listed_session_arns(em: &Emulator) -> Vec<String> {
    let listed = list_sessions(em, json!({})).await;
    assert_eq!(
        listed.status, 200,
        "the list must be served, got {} with {:?}",
        listed.status, listed.body
    );
    let mut arns: Vec<String> = listed.body["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["sessionArn"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    arns.sort();
    arns
}

/// A token minted into an existing chain JOINS that chain's session rather than opening
/// another one: the session is reported as last refreshed at that instant, and lasts as
/// long as the token minted into it.
///
/// A chained mint enters the store through the Sign-In authorization endpoint, which this
/// model does not bind, so the two tokens are seeded through the same
/// `state::ComAmazonawsSigninSigninState::issue_token` the handlers mint with; the session
/// is read back over HTTP, like any other case here.
#[tokio::test]
async fn a_token_minted_into_a_chain_refreshes_that_chains_session() {
    let em = emulator();
    let opened_at = SystemTime::now() - Duration::from_secs(600);
    let refresh_token = em.seed(
        new_token(TOKEN_TYPE_REFRESH, "aws-mcp.amazonaws.com", 3600),
        opened_at,
    );
    let (chain, session_arn) = em.chain_of(&refresh_token);

    let opened = get_session(&em, json!({"sessionArn": &session_arn})).await;
    assert_eq!(
        (
            opened.status,
            opened.number("issuedAt"),
            opened.number("expiresAt"),
            opened.has("lastUsedAt")
        ),
        (200, Some(epoch_of(opened_at)), Some(epoch_of(opened_at) + 3600), false),
        "the session the first token opened must report its own instants, got {} with {:?}",
        opened.status,
        opened.body
    );

    // A second token of the same chain, minted later and living longer than the session's
    // first token.
    let minted_at = opened_at + Duration::from_secs(300);
    let _chained = em.seed(
        NewToken {
            chain: Some(chain),
            session_arn: Some(session_arn.clone()),
            ..new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 7200)
        },
        minted_at,
    );

    let refreshed = get_session(&em, json!({"sessionArn": &session_arn})).await;
    assert_eq!(
        (
            refreshed.number("issuedAt"),
            refreshed.number("lastUsedAt"),
            refreshed.number("expiresAt")
        ),
        (
            Some(epoch_of(opened_at)),
            Some(epoch_of(minted_at)),
            Some(epoch_of(minted_at) + 7200)
        ),
        "the session must be the same one, last refreshed by the chained mint and lasting \
         as long as it, got {:?}",
        refreshed.body
    );
    assert_eq!(
        listed_session_arns(&em).await,
        vec![session_arn],
        "a chained mint must not open a second session"
    );
}

/// A session past its own expiry is over: no reader reports it — and the record itself is
/// reclaimed by the next grant, never by a read.
#[tokio::test]
async fn an_expired_session_is_over_and_reclaimed_by_the_next_grant() {
    let em = emulator();
    // A token whose own lifetime ran out an hour ago, so the session it opened is over.
    let stale = em.seed(
        new_token(TOKEN_TYPE_ACCESS, "aws-mcp.amazonaws.com", 3600),
        SystemTime::now() - Duration::from_secs(7200),
    );
    let (_, stale_session) = em.chain_of(&stale);

    let read = get_session(&em, json!({"sessionArn": &stale_session})).await;
    assert_eq!(
        (read.status, read.error_code()),
        (404, "ResourceNotFoundException"),
        "an ended sign-in must not be reported, got {} with {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        listed_session_arns(&em).await,
        Vec::<String>::new(),
        "nor listed"
    );
    let refused = batch_revoke_sessions(&em, json!({"sessionArns": [&stale_session]})).await;
    assert_eq!(
        (refused.status, &refused.body["revokedSessions"]),
        (200, &json!([])),
        "nor revoked, got {} with {:?}",
        refused.status,
        refused.body
    );
    // Reading it reclaimed nothing: the record is still held, so a read is what it says it
    // is and the clock is what ends a session.
    assert_eq!(
        em.stored_sessions(),
        1,
        "a read must not reclaim the record it refused to report"
    );

    // The next grant is what reclaims it, so the store holds no record of a sign-in that
    // is over.
    let (_, fresh_session) = bearer_token_with_session(&em, "ecr.amazonaws.com").await;
    assert_eq!(
        listed_session_arns(&em).await,
        vec![fresh_session],
        "the grant's own session is the only one left"
    );
    assert_eq!(
        em.stored_sessions(),
        1,
        "and the expired record was reclaimed rather than kept beside it"
    );
}
