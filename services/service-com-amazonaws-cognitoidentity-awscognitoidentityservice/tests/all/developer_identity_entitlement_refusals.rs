// SPDX-License-Identifier: CC0-1.0

//! Who may ask a developer-identity question of a pool, over the two operations that answer
//! one.
//!
//! RULE: a developer-identity call is served only where the request itself carries the
//! authority the operation asks over the identity it names — a login OF that identity for the
//! token exchange, a developer-identity mapping of the named pool for the lookup — and a call
//! that carries none is an AUTHORIZATION failure, never a report and never a conflict between
//! two stored identities: the modelled `NotAuthorizedException`, named in the body's `__type`
//! and in the `x-amzn-errortype` header alike, carrying the one fixed sentence AWS words for
//! that condition and no member of the operation's success shape, so the refusal discloses
//! nothing of what the pool holds about the identity the caller may not reach. The CONFLICT
//! class is reserved for the request whose two sides are each an identity the pool already
//! holds and whose join only `MergeDeveloperIdentities` performs.
//!
//! The rows differ along what the rule generalises over: which operation answers, which
//! member of the request names the thing the caller is not entitled to (`IdentityId` or
//! `DeveloperUserIdentifier`), and what state that identity is in — an identity a public
//! provider's token proves, another developer identity of the same backend, an identity of
//! ANOTHER pool, an identity the pool has registered no developer user against, and one an
//! unlink left reachable through no login at all. The served boundary of each refusal is
//! asserted beside it, so the class is decided by entitlement rather than by either operation
//! refusing wholesale.
//!
//! The harness is `response_request_id`'s, because this rule is about a response HEADER as
//! well as a response body; it drives the same `MultiServiceRouter` the production router
//! builds over one shared engine.

use serde_json::{json, Value};

use crate::developer_identity_tokens::token_request;
use crate::response_request_id::{Caller, Emulator};

/// The two operations the rule spans.
const TOKEN_EXCHANGE: &str = "GetOpenIdTokenForDeveloperIdentity";
const LOOKUP: &str = "LookupDeveloperIdentity";

/// The status every refusal of this service travels with, whatever `@httpError` the shape it
/// answers is annotated with (`crate::service` owns that rule).
const REFUSED_STATUS: u16 = 400;

/// The exception shapes the refusals below name.
const NOT_AUTHORIZED: &str = "NotAuthorizedException";
const CONFLICT: &str = "ResourceConflictException";

/// The header a failure names its exception shape in.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The pool's `DeveloperProviderName` — the "domain" its developer logins are made under.
const DEVELOPER_PROVIDER: &str = "login.example.entitlement";

/// A public provider of the fixture pool: one of the names `GetId$Logins` publishes, whose
/// login is an opaque OAuth access token
/// (`smithy_query(query="doc",shape="GetIdInput",member="Logins")`).
const PUBLIC_PROVIDER: &str = "graph.facebook.com";

/// The fixed sentences AWS words these refusals with, spelled out here so the wire-visible
/// text is pinned by the test rather than read back out of the crate. Neither has a part
/// drawn from the request or from stored state.
const UNMATCHED_LOGINS: &str = "Logins don't match. Please include at least one valid login \
                                for this identity or identity pool.";
const NO_ACCESS: &str = "You do not have access to this identity";
const CANNOT_MERGE_IDENTITIES: &str = "Cannot merge these identities.";

/// Members of the two operations' SUCCESS shapes: a refusal carries none of them, which is
/// what makes it disclose nothing about the identity the caller may not reach.
const SUCCESS_MEMBERS: [&str; 3] = ["IdentityId", "Token", "DeveloperUserIdentifierList"];

/// A pool carrying a `DeveloperProviderName` and the public provider the rows present a login
/// of, with unauthenticated identities allowed so an identity can be minted without one.
async fn entitlement_pool(emulator: &Emulator, name: &str) -> String {
    emulator
        .ok(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": true,
                "DeveloperProviderName": DEVELOPER_PROVIDER,
                "SupportedLoginProviders": {PUBLIC_PROVIDER: "0123456789"},
            }),
        )
        .await["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool answers an IdentityPoolId")
        .to_string()
}

/// The identity `GetId` mints (or resolves) for the logins given — a guest identity for
/// `None`, an identity a provider's login proves otherwise.
async fn federated_identity(emulator: &Emulator, pool_id: &str, logins: Option<Value>) -> String {
    let mut request = json!({"IdentityPoolId": pool_id});
    if let Some(logins) = logins {
        request["Logins"] = logins;
    }
    emulator.ok("GetId", &request).await["IdentityId"]
        .as_str()
        .expect("GetId answers an IdentityId")
        .to_string()
}

/// The identity a pool registers `identifier` under, through the operation that writes the
/// mapping.
async fn registered_identity(emulator: &Emulator, pool_id: &str, identifier: &str) -> String {
    emulator
        .ok(
            TOKEN_EXCHANGE,
            &token_request(pool_id, &[(DEVELOPER_PROVIDER, identifier)], None, None),
        )
        .await["IdentityId"]
        .as_str()
        .expect("a served exchange answers an IdentityId")
        .to_string()
}

/// An identity of `pool_id` an unlink left reachable through no login at all.
async fn unlinked_identity(emulator: &Emulator, pool_id: &str, login: &str) -> String {
    let identity_id =
        federated_identity(emulator, pool_id, Some(json!({PUBLIC_PROVIDER: login}))).await;
    emulator
        .ok(
            "UnlinkIdentity",
            &json!({
                "IdentityId": &identity_id,
                "Logins": {PUBLIC_PROVIDER: login},
                "LoginsToRemove": [PUBLIC_PROVIDER],
            }),
        )
        .await;
    identity_id
}

/// One answered call: its status, its parsed body and the exception shape its
/// `x-amzn-errortype` header names.
async fn answer(
    emulator: &Emulator,
    operation: &str,
    request: &Value,
) -> (u16, Value, Option<String>) {
    let response = emulator.dispatch(Caller::Signed, operation, request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get(ERROR_TYPE_HEADER)
        .map(|value| {
            value
                .to_str()
                .expect("the error-type header is ASCII")
                .to_string()
        });
    let bytes = response.into_body();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body, error_type)
}

/// The exception shape the body names (`__type`, on the awsJson protocols), reduced to the
/// bare shape name.
fn body_shape(case: &str, body: &Value) -> String {
    let raw = body["__type"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: an error response names a __type: {body}"));
    let bare = raw.rsplit('#').next().unwrap_or(raw);
    bare.split(':').next().unwrap_or(bare).to_string()
}

/// The `message` an error response carries.
fn error_message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: an error response carries a message: {body}"))
        .to_string()
}

/// A `LookupDeveloperIdentity` request naming one side of the mapping.
fn lookup_request(pool_id: &str, identity_id: Option<&str>, identifier: Option<&str>) -> Value {
    let mut request = json!({"IdentityPoolId": pool_id});
    if let Some(identity_id) = identity_id {
        request["IdentityId"] = json!(identity_id);
    }
    if let Some(identifier) = identifier {
        request["DeveloperUserIdentifier"] = json!(identifier);
    }
    request
}

/// The identity the pool resolves a developer user identifier to, read back through the
/// lookup that is entitled to it.
async fn resolved_identity(emulator: &Emulator, pool_id: &str, identifier: &str) -> String {
    emulator
        .ok(LOOKUP, &lookup_request(pool_id, None, Some(identifier)))
        .await["IdentityId"]
        .as_str()
        .expect("the lookup answers an IdentityId")
        .to_string()
}

/// How many identities a pool holds.
async fn identity_count(emulator: &Emulator, pool_id: &str) -> usize {
    emulator
        .ok(
            "ListIdentities",
            &json!({"IdentityPoolId": pool_id, "MaxResults": 60}),
        )
        .await["Identities"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// RULE: a developer-identity call the request carries no authority for is refused as an
/// authorization failure in the body and in the header alike, with the fixed sentence of its
/// condition and no member of the success shape — over both operations and over the states the
/// identity it names can be in.
#[tokio::test]
async fn a_call_that_proves_no_authority_over_the_identity_it_names_is_refused_as_one() {
    let emulator = Emulator::new(false);
    let pool_id = entitlement_pool(&emulator, "developer-identity-entitlement").await;
    let other_pool_id = entitlement_pool(&emulator, "developer-identity-entitlement-other").await;

    // The pool's developer-identity mappings: one identifier registered under its own
    // identity, and a second one under another.
    let registered_user = "the-entitled-backend-user";
    let registered = registered_identity(&emulator, &pool_id, registered_user).await;
    let other_registered =
        registered_identity(&emulator, &pool_id, "another-backend-user").await;

    // The states an identity the request names can be in, beside a developer identity: one a
    // public provider's access token proves, one the pool has registered no developer user
    // against, one an unlink left reachable through no login, and one of ANOTHER pool.
    let public_login = "an-entitlement-facebook-token";
    let idp_proven = federated_identity(
        &emulator,
        &pool_id,
        Some(json!({PUBLIC_PROVIDER: public_login})),
    )
    .await;
    let guest = federated_identity(&emulator, &pool_id, None).await;
    let unlinked = unlinked_identity(&emulator, &pool_id, "a-second-facebook-token").await;
    let foreign = registered_identity(&emulator, &other_pool_id, "a-foreign-backend-user").await;

    // (case, operation, request, the sentence owed) — every row is refused with
    // `NotAuthorizedException`, which is the class the rule is about.
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a token exchange naming an identity a public provider's token proves, with a \
             developer user registered under another identity",
            TOKEN_EXCHANGE,
            token_request(
                &pool_id,
                &[(DEVELOPER_PROVIDER, registered_user)],
                Some(idp_proven.as_str()),
                None,
            ),
            UNMATCHED_LOGINS,
        ),
        (
            "a token exchange naming another developer identity of the same backend",
            TOKEN_EXCHANGE,
            token_request(
                &pool_id,
                &[(DEVELOPER_PROVIDER, registered_user)],
                Some(other_registered.as_str()),
                None,
            ),
            UNMATCHED_LOGINS,
        ),
        (
            "a token exchange naming an identity an unlink left linked to nothing",
            TOKEN_EXCHANGE,
            token_request(
                &pool_id,
                &[(DEVELOPER_PROVIDER, registered_user)],
                Some(unlinked.as_str()),
                None,
            ),
            UNMATCHED_LOGINS,
        ),
        (
            "a lookup naming an identity the pool has registered no developer user against",
            LOOKUP,
            lookup_request(&pool_id, Some(guest.as_str()), None),
            NO_ACCESS,
        ),
        (
            "a lookup naming an identity a public provider's token proves",
            LOOKUP,
            lookup_request(&pool_id, Some(idp_proven.as_str()), None),
            NO_ACCESS,
        ),
        (
            "a lookup naming an identity an unlink left linked to nothing",
            LOOKUP,
            lookup_request(&pool_id, Some(unlinked.as_str()), None),
            NO_ACCESS,
        ),
        (
            "a lookup naming an identity of ANOTHER pool",
            LOOKUP,
            lookup_request(&pool_id, Some(foreign.as_str()), None),
            NO_ACCESS,
        ),
        (
            "a lookup naming a developer user identifier the pool has registered nothing \
             against",
            LOOKUP,
            lookup_request(&pool_id, None, Some("never-registered-backend-user")),
            NO_ACCESS,
        ),
    ];

    // Everything the refusals must not disclose, whichever row answered.
    let withheld = [
        registered.as_str(),
        other_registered.as_str(),
        idp_proven.as_str(),
        guest.as_str(),
        unlinked.as_str(),
        foreign.as_str(),
        pool_id.as_str(),
        registered_user,
        public_login,
    ];
    let identities_before = identity_count(&emulator, &pool_id).await;

    for (case, operation, request, sentence) in &rows {
        let (status, body, error_type) = answer(&emulator, operation, request).await;
        assert_eq!(
            (status, body_shape(case, &body).as_str()),
            (REFUSED_STATUS, NOT_AUTHORIZED),
            "case {case:?}: expected ({REFUSED_STATUS}, {NOT_AUTHORIZED}), got ({status}, \
             {body})"
        );
        assert_eq!(
            error_type.as_deref(),
            Some(format!("{NOT_AUTHORIZED}:").as_str()),
            "case {case:?}: expected the header to name {NOT_AUTHORIZED}, got {error_type:?}"
        );
        let message = error_message(case, &body);
        assert_eq!(
            message, *sentence,
            "case {case:?}: expected the fixed sentence {sentence:?}, got {body}"
        );
        // A refusal is not a partial answer: none of the success shape's members is in it, so
        // a caller the pool refused learns nothing of the mapping it asked about.
        for member in SUCCESS_MEMBERS {
            assert!(
                body.get(member).is_none(),
                "case {case:?}: a refusal carries no {member}, got {body}"
            );
        }
        // The sentences are fixed text: no identity, pool or developer user identifier of the
        // request or of the pool is in them.
        for named in withheld {
            assert!(
                !message.contains(named),
                "case {case:?}: the refusal must not name {named:?}, got {body}"
            );
        }
    }

    // Every row above was refused before anything was written: the mapping the pool holds is
    // the one it held, and no identity was minted for a call that proved nothing.
    assert_eq!(
        resolved_identity(&emulator, &pool_id, registered_user).await,
        registered,
        "a refused call left the developer-identity mapping as it was"
    );
    assert_eq!(
        identity_count(&emulator, &pool_id).await,
        identities_before,
        "a refused call mints no identity, expected {identities_before} of them"
    );
}

/// RULE, the served boundary: the same question asked WITH the authority the operation asks
/// for is answered — so each refusal above is decided by what the request proved and not by
/// either operation refusing a whole class of question.
#[tokio::test]
async fn the_same_question_asked_with_authority_is_served() {
    let emulator = Emulator::new(false);
    let pool_id = entitlement_pool(&emulator, "developer-identity-entitlement-served").await;

    // The rows differ along the developer user identifier, whose only modelled constraint is
    // `length 1..1024` with no pattern
    // (`smithy_query(query="operation",operation="LookupDeveloperIdentity")`), so each is a
    // value the member admits — including both published bounds.
    let at_max_length = "x".repeat(1024);
    let identifiers: Vec<(&str, &str)> = vec![
        ("at the minimum modelled length", "u"),
        ("a typical backend user id", "served-user-1"),
        ("non-ASCII", "ユーザー-7"),
        ("at the maximum modelled length", at_max_length.as_str()),
    ];

    for (case, identifier) in &identifiers {
        let identity_id = registered_identity(&emulator, &pool_id, identifier).await;

        // The lookup, asked about the mapping the pool holds for this caller's own identifier.
        let (status, body, error_type) = answer(
            &emulator,
            LOOKUP,
            &lookup_request(&pool_id, Some(identity_id.as_str()), None),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        assert_eq!(
            error_type, None,
            "case {case:?}: a served lookup names no exception shape, got {error_type:?}"
        );
        assert_eq!(
            body["IdentityId"].as_str(),
            Some(identity_id.as_str()),
            "case {case:?}: expected the identity asked about, got {body}"
        );
        assert_eq!(
            body["DeveloperUserIdentifierList"],
            json!([identifier]),
            "case {case:?}: expected the identifier linked to {identity_id}, got {body}"
        );

        // The token exchange, naming the identity the identifier it presents is registered
        // under: the login the call presents IS a login of that identity.
        let (status, body, error_type) = answer(
            &emulator,
            TOKEN_EXCHANGE,
            &token_request(
                &pool_id,
                &[(DEVELOPER_PROVIDER, identifier)],
                Some(identity_id.as_str()),
                None,
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        assert_eq!(
            error_type, None,
            "case {case:?}: a served exchange names no exception shape, got {error_type:?}"
        );
        assert_eq!(
            body["IdentityId"].as_str(),
            Some(identity_id.as_str()),
            "case {case:?}: expected the identity the identifier is registered under, got \
             {body}"
        );
        assert!(
            body["Token"].as_str().is_some_and(|token| !token.is_empty()),
            "case {case:?}: a served exchange mints a token, got {body}"
        );
    }
}

/// RULE, the class the refusals above are NOT: where the request has proven the identity it
/// names AND the developer user it presents is registered under another identity an identity
/// provider's login also proves, both sides of the link are identities the pool holds, and
/// their join is the conflict only `MergeDeveloperIdentities` performs — so the conflict class
/// is told apart from the authorization one by what the call proved, in the header as in the
/// body.
#[tokio::test]
async fn a_request_the_pool_holds_both_sides_of_is_the_conflict_class_instead() {
    let emulator = Emulator::new(false);
    let pool_id = entitlement_pool(&emulator, "developer-identity-entitlement-conflict").await;

    // An account the pool holds BOTH kinds of login for: the joined account one call makes of
    // a public-provider login bound to no identity and a developer user identifier
    // ("supplying multiple logins will create an implicit linked account").
    let joined_user = "the-joined-accounts-backend-user";
    let joined_login = "a-joined-facebook-token";
    let joined_account = emulator
        .ok(
            TOKEN_EXCHANGE,
            &token_request(
                &pool_id,
                &[
                    (PUBLIC_PROVIDER, joined_login),
                    (DEVELOPER_PROVIDER, joined_user),
                ],
                None,
                None,
            ),
        )
        .await["IdentityId"]
        .as_str()
        .expect("a served exchange answers an IdentityId")
        .to_string();

    // The identity the call names and PROVES: a second account a public provider's token
    // proves.
    let own_login = "a-conflict-facebook-token";
    let proven = federated_identity(
        &emulator,
        &pool_id,
        Some(json!({PUBLIC_PROVIDER: own_login})),
    )
    .await;

    let case = "the identity named, proven by its own token, beside a developer user \
                registered under another federated account";
    let (status, body, error_type) = answer(
        &emulator,
        TOKEN_EXCHANGE,
        &token_request(
            &pool_id,
            &[
                (PUBLIC_PROVIDER, own_login),
                (DEVELOPER_PROVIDER, joined_user),
            ],
            Some(proven.as_str()),
            None,
        ),
    )
    .await;
    assert_eq!(
        (status, body_shape(case, &body).as_str()),
        (REFUSED_STATUS, CONFLICT),
        "case {case:?}: expected ({REFUSED_STATUS}, {CONFLICT}), got ({status}, {body})"
    );
    assert_eq!(
        error_type.as_deref(),
        Some(format!("{CONFLICT}:").as_str()),
        "case {case:?}: expected the header to name {CONFLICT}, got {error_type:?}"
    );
    assert_eq!(
        error_message(case, &body),
        CANNOT_MERGE_IDENTITIES,
        "case {case:?}: expected the fixed merge sentence, got {body}"
    );
    // And the two identities are still two: the refused join wrote nothing.
    assert_eq!(
        resolved_identity(&emulator, &pool_id, joined_user).await,
        joined_account,
        "case {case:?}: the refused join left the developer user where it was"
    );
    assert_ne!(
        joined_account, proven,
        "case {case:?}: the two sides of the refused join are two identities"
    );
}
