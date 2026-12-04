// SPDX-License-Identifier: CC0-1.0

//! What the logins presented TOGETHER name: ONE account.
//!
//! RULE: "supplying multiple logins will create an implicit linked account"
//! (`smithy_query(query="doc",shape="GetId")`), so every entry of a `Logins` map is a login of
//! one account. Entries the pool has already indexed against DIFFERENT identities are that one
//! account reached twice, so presenting them together JOINS those identities — HTTP 200
//! answering one of the ids the pool already holds, no third identity minted, each of the
//! logins alone resolving to the identity the account is reached through afterwards, which
//! then lists every provider it is linked to. An identity holds at most ONE user of a
//! provider, so a combination that would leave one identity holding two users of one provider
//! is refused with the modelled `ResourceConflictException` (HTTP 409 in the model, served at
//! this service's refusal status) and writes nothing: "Cannot merge these identities." where
//! the pool holds BOTH sides of the link, "Cannot link these logins." where it holds one and
//! the login presented beside it is a second user of a provider that side already holds. Both
//! sentences are fixed text, naming neither the providers presented nor the identities they
//! resolve to.
//!
//! RULE: the `Logins` of `GetId` are PUBLIC providers' — "the available provider names for
//! Logins are as follows: Facebook: graph.facebook.com; Amazon Cognito user pool:
//! cognito-idp..amazonaws.com/; Google: accounts.google.com; Amazon: www.amazon.com; Twitter:
//! api.twitter.com; Digits: www.digits.com"
//! (`smithy_query(query="doc",shape="GetIdInput",member="Logins")`) — while a pool's own
//! `DeveloperProviderName` is "the 'domain' by which Cognito will refer to your users"
//! (`smithy_query(query="doc",shape="CreateIdentityPoolInput",member="DeveloperProviderName")`),
//! whose users the account's back end presents through the DEVELOPER surface. An entry keyed by
//! that name is therefore refused `InvalidParameterException` with "Please provide a valid
//! public provider" and mints nothing, while the same developer user presented to
//! `GetOpenIdTokenForDeveloperIdentity` is accepted and gets its own identity.
//!
//! The rows differ along what the rules generalise over: the KIND of provider the logins are
//! of (a public provider's opaque credential, an Amazon Cognito user pool's identity token),
//! the NUMBER of identities and providers the account is reached through, WHICH operation is
//! handed the map (`GetId`, `GetOpenIdToken`, `GetCredentialsForIdentity`), and which side of
//! the link the pool already holds.
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the same
//! `MultiServiceRouter` the production router builds.

use serde_json::{json, Map, Value};

use crate::developer_identity_tokens::{listed_logins, pool_with_developer_provider, token_request};
use crate::identity_pool_flow::{error_code, Emulator};
use crate::mapped_role_resolution::identity_token;

/// The status every refusal of this service travels with.
const REFUSED_STATUS: u16 = 400;

/// The fixed sentences AWS words these refusals with, spelled out here so the wire-visible
/// text is pinned by the test rather than read back out of the crate.
const CANNOT_MERGE_IDENTITIES: &str = "Cannot merge these identities.";
const CANNOT_LINK_LOGINS: &str = "Cannot link these logins.";
const NO_PUBLIC_PROVIDER: &str = "Please provide a valid public provider";

/// The public providers the fixture pool declares: four of the names `GetId$Logins` publishes,
/// whose logins are opaque credentials this service cannot read.
const FACEBOOK: &str = "graph.facebook.com";
const GOOGLE: &str = "accounts.google.com";
const APPLE: &str = "appleid.apple.com";
const AMAZON: &str = "www.amazon.com";

/// An Amazon Cognito user pool the fixture pool declares — named
/// `cognito-idp.<region>.amazonaws.com/<UserPoolId>` — whose login is that user pool's identity
/// token, so one row spans the OTHER kind of login a `Logins` entry can carry.
const USER_POOL: &str = "cognito-idp.us-east-1.amazonaws.com/us-east-1_link001";

/// The app client the fixture declares the user pool with (`Emulator::pool_with_providers`
/// declares a user pool given without one under this id), which is the audience a token of it
/// has to name for the pool's trust to accept it.
const USER_POOL_CLIENT: &str = "declaredclient";

/// The pool's own `DeveloperProviderName` in the public-provider suite: the "domain" its back
/// end presents its own users under.
const DEVELOPER_PROVIDER: &str = "login.example.backend";

/// One `Logins` entry: a provider name and the value presented for it.
type Entry = (&'static str, String);

/// A `Logins` map carrying `entries`.
fn logins_map(entries: &[Entry]) -> Value {
    let map: Map<String, Value> = entries
        .iter()
        .map(|(provider, login)| ((*provider).to_string(), json!(login)))
        .collect();
    Value::Object(map)
}

/// The identity token the fixture's user pool issues for `subject`: the claim set a user-pool
/// login carries, naming that pool as its issuer and the app client it was issued to.
fn user_pool_token(subject: &str) -> String {
    identity_token(&json!({
        "iss": format!("https://{USER_POOL}"),
        "sub": subject,
        "aud": USER_POOL_CLIENT,
        "token_use": "id",
        "exp": 4_102_444_800u64,
    }))
}

/// The fixture pool: it declares every provider these rows present a login of, admits
/// unauthenticated identities, and has its two roles configured and seeded so the vend can be
/// served at all.
async fn pool(emulator: &Emulator, name: &str) -> String {
    emulator
        .pool_with_roles_declaring(
            name,
            true,
            &[FACEBOOK, GOOGLE, APPLE, AMAZON, USER_POOL],
        )
        .await
}

/// `GetId` with `entries`, which must be served: the `IdentityId` it answers.
async fn identity_of(emulator: &Emulator, pool_id: &str, entries: &[Entry]) -> String {
    let answered = emulator
        .ok(
            "GetId",
            &json!({"IdentityPoolId": pool_id, "Logins": logins_map(entries)}),
        )
        .await;
    answered["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("a served GetId answers an IdentityId, got {answered}"))
        .to_string()
}

/// The `message` a refusal carries.
fn error_message(case: &str, body: &Value) -> String {
    body["message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a refusal carries a message: {body}"))
        .to_string()
}

/// How many identities the pool holds, so a row can assert that a join minted none and a
/// refusal created none.
async fn identity_count(emulator: &Emulator, pool_id: &str) -> usize {
    let listed = emulator
        .ok(
            "ListIdentities",
            &json!({"IdentityPoolId": pool_id, "MaxResults": 60}),
        )
        .await;
    listed["Identities"]
        .as_array()
        .unwrap_or_else(|| panic!("ListIdentities answers Identities: {listed}"))
        .len()
}

/// Assert that `body` is the refusal `message` travels with: the modelled conflict class, at
/// this service's refusal status, carrying that sentence and naming nothing of the request or
/// of the pool's identities.
fn assert_conflict(case: &str, answered: &(u16, Value), message: &str, named: &[&str]) {
    let (status, body) = answered;
    assert_eq!(
        (*status, error_code(body).as_str()),
        (REFUSED_STATUS, "ResourceConflictException"),
        "case {case:?}: expected ({REFUSED_STATUS}, ResourceConflictException), got ({status}, \
         {body})"
    );
    let got = error_message(case, body);
    assert_eq!(
        got, message,
        "case {case:?}: expected the message {message:?}, got {got:?}"
    );
    for name in named {
        assert!(
            !got.contains(name),
            "case {case:?}: the refusal must name no identity or provider, got {got:?} naming \
             {name:?}"
        );
    }
}

/// RULE: logins already linked to DIFFERENT identities whose providers do not collide are one
/// account reached twice, so presenting them together joins those identities and answers one
/// of the ids the pool already holds.
#[tokio::test]
async fn logins_of_identities_with_no_provider_in_common_are_joined() {
    let emulator = Emulator::new();
    let pool_id = pool(&emulator, "linking-join").await;

    // (case, the logins each identity of the account is reached through today)
    let rows: Vec<(&str, Vec<Vec<Entry>>)> = vec![
        (
            "two identities of two public providers",
            vec![
                vec![(FACEBOOK, "first-user".to_string())],
                vec![(GOOGLE, "first-user".to_string())],
            ],
        ),
        (
            "an identity of an Amazon Cognito user pool and one of a public provider",
            vec![
                vec![(USER_POOL, user_pool_token("second-user"))],
                vec![(APPLE, "second-user".to_string())],
            ],
        ),
        (
            "an identity already holding two providers and one holding a third",
            vec![
                vec![
                    (FACEBOOK, "third-user".to_string()),
                    (GOOGLE, "third-user".to_string()),
                ],
                vec![(AMAZON, "third-user".to_string())],
            ],
        ),
        (
            "three identities at once",
            vec![
                vec![(FACEBOOK, "fourth-user".to_string())],
                vec![(GOOGLE, "fourth-user".to_string())],
                vec![(AMAZON, "fourth-user".to_string())],
            ],
        ),
    ];

    for (case, sides) in rows {
        let mut held: Vec<String> = Vec::new();
        let mut presented: Vec<Entry> = Vec::new();
        for side in &sides {
            let identity_id = identity_of(&emulator, &pool_id, side).await;
            assert!(
                !held.contains(&identity_id),
                "case {case:?}: each side of the join is its own identity, got {identity_id} \
                 twice"
            );
            held.push(identity_id);
            presented.extend(side.iter().cloned());
        }

        // The join itself: answered with one of the identities the pool already holds, and
        // minting none.
        let before = identity_count(&emulator, &pool_id).await;
        let joined = identity_of(&emulator, &pool_id, &presented).await;
        assert!(
            held.contains(&joined),
            "case {case:?}: the join must answer one of {held:?}, got {joined}"
        );
        assert_eq!(
            identity_count(&emulator, &pool_id).await,
            before,
            "case {case:?}: a join mints no identity, got one more than the {before} held"
        );

        // Every login of the account now resolves to the identity it is reached through, and
        // that identity lists every provider the join left it linked to.
        for entry in &presented {
            let alone = identity_of(&emulator, &pool_id, std::slice::from_ref(entry)).await;
            assert_eq!(
                alone, joined,
                "case {case:?}: {} alone expected the joined identity {joined}, got {alone}",
                entry.0
            );
        }
        let mut expected: Vec<String> = presented
            .iter()
            .map(|(provider, _)| (*provider).to_string())
            .collect();
        expected.sort();
        expected.dedup();
        let mut listed = listed_logins(&emulator, &pool_id, &joined).await;
        listed.sort();
        listed.dedup();
        assert_eq!(
            listed, expected,
            "case {case:?}: the joined identity must be linked to {expected:?}, got {listed:?}"
        );
    }
}

/// RULE: two identities that would leave one record holding two users of ONE provider cannot
/// be joined, on every operation handed the logins — and the refusal writes nothing, while the
/// same call carrying a login no identity owns yet is served.
#[tokio::test]
async fn two_users_of_one_provider_cannot_be_joined() {
    let emulator = Emulator::new();
    let pool_id = pool(&emulator, "linking-merge-conflict").await;

    // The caller's identity, and another identity holding a second user of the provider the
    // caller's identity is reached through — so joining them would put two users of that
    // provider on one record.
    let own: Entry = (FACEBOOK, "the-callers-user".to_string());
    let others: Vec<Entry> = vec![
        (FACEBOOK, "another-user".to_string()),
        (GOOGLE, "another-user".to_string()),
    ];
    let caller = identity_of(&emulator, &pool_id, std::slice::from_ref(&own)).await;
    let other = identity_of(&emulator, &pool_id, &others).await;
    assert_ne!(caller, other, "the fixture needs two distinct identities");

    // The same shape with the other KIND of login: the shared provider is an Amazon Cognito
    // user pool, whose logins are identity tokens.
    let own_token: Entry = (USER_POOL, user_pool_token("the-callers-user-at-the-pool"));
    let other_tokens: Vec<Entry> = vec![
        (USER_POOL, user_pool_token("another-user-at-the-pool")),
        (AMAZON, "another-user-at-the-pool".to_string()),
    ];
    let token_caller = identity_of(&emulator, &pool_id, std::slice::from_ref(&own_token)).await;
    let token_other = identity_of(&emulator, &pool_id, &other_tokens).await;
    assert_ne!(
        token_caller, token_other,
        "the fixture needs two distinct identities"
    );

    // (case, the identity the call names, the logins it presents)
    let scenarios: Vec<(&str, &str, Vec<Entry>)> = vec![
        (
            "a public provider held by both identities",
            caller.as_str(),
            vec![own.clone(), others[1].clone()],
        ),
        (
            "an Amazon Cognito user pool held by both identities",
            token_caller.as_str(),
            vec![own_token.clone(), other_tokens[1].clone()],
        ),
    ];

    let before = identity_count(&emulator, &pool_id).await;
    for (scenario, identity_id, presented) in &scenarios {
        // Every operation handed such a map answers the same way: the one that resolves the
        // account from the logins alone, the basic flow's mint, and the credential exchange.
        let calls: Vec<(&str, Value)> = vec![
            (
                "GetId",
                json!({"IdentityPoolId": &pool_id, "Logins": logins_map(presented)}),
            ),
            (
                "GetOpenIdToken",
                json!({"IdentityId": identity_id, "Logins": logins_map(presented)}),
            ),
            (
                "GetCredentialsForIdentity",
                json!({"IdentityId": identity_id, "Logins": logins_map(presented)}),
            ),
        ];
        for (operation, request) in calls {
            let case = format!("{scenario} on {operation}");
            let answered = emulator.call(operation, &request).await;
            assert_conflict(
                &case,
                &answered,
                CANNOT_MERGE_IDENTITIES,
                &[&caller, &other, &token_caller, &token_other, FACEBOOK, USER_POOL],
            );
        }
    }

    // The refusals changed nothing: no identity was minted, and each login still resolves to
    // the identity it did before.
    assert_eq!(
        identity_count(&emulator, &pool_id).await,
        before,
        "a refused join mints no identity"
    );
    for (entry, owner) in [
        (&own, &caller),
        (&others[0], &other),
        (&others[1], &other),
        (&own_token, &token_caller),
        (&other_tokens[0], &token_other),
        (&other_tokens[1], &token_other),
    ] {
        let still = identity_of(&emulator, &pool_id, std::slice::from_ref(entry)).await;
        assert_eq!(
            still, *owner,
            "after the refusals {} must still resolve {owner}, got {still}",
            entry.0
        );
    }

    // The legal neighbour: the SAME exchange, with a login no identity owns yet, is served —
    // which is what makes the refusals above about the conflict rather than about the
    // operation. The login is that identity's from here on.
    let fresh: Entry = (APPLE, "a-user-nobody-owns-yet".to_string());
    let vended = emulator
        .ok(
            "GetCredentialsForIdentity",
            &json!({
                "IdentityId": &caller,
                "Logins": logins_map(&[own.clone(), fresh.clone()]),
            }),
        )
        .await;
    assert_eq!(
        vended["IdentityId"],
        json!(caller),
        "the served exchange vends for the identity it was asked for, got {vended}"
    );
    for member in ["AccessKeyId", "SecretKey", "SessionToken", "Expiration"] {
        assert!(
            !vended["Credentials"][member].is_null(),
            "the served exchange answers {member}, got {vended}"
        );
    }
    let linked = identity_of(&emulator, &pool_id, std::slice::from_ref(&fresh)).await;
    assert_eq!(
        linked, caller,
        "the linked login must resolve {caller} on its own, got {linked}"
    );
}

/// RULE: a login the pool has indexed against nobody whose provider the account already holds
/// another user of is not linked — the refusal naming the link rather than a merge — and
/// nothing of the account changes: presented alone, that login mints an identity of its own,
/// and once the held login is unlinked the same call links the newcomer.
#[tokio::test]
async fn a_second_user_of_a_held_provider_is_not_linked() {
    let emulator = Emulator::new();
    let pool_id = pool(&emulator, "linking-link-conflict").await;

    // An identity holding one user of each of two providers, and a newcomer of the first
    // provider the pool has indexed against nobody.
    let held: Vec<Entry> = vec![
        (FACEBOOK, "the-held-user".to_string()),
        (GOOGLE, "the-held-user".to_string()),
    ];
    let identity_id = identity_of(&emulator, &pool_id, &held).await;
    let newcomer: Entry = (FACEBOOK, "a-second-user-of-the-held-provider".to_string());
    let presented = vec![held[1].clone(), newcomer.clone()];

    let before = identity_count(&emulator, &pool_id).await;
    let calls: Vec<(&str, Value)> = vec![
        (
            "GetId",
            json!({"IdentityPoolId": &pool_id, "Logins": logins_map(&presented)}),
        ),
        (
            "GetOpenIdToken",
            json!({"IdentityId": &identity_id, "Logins": logins_map(&presented)}),
        ),
        (
            "GetCredentialsForIdentity",
            json!({"IdentityId": &identity_id, "Logins": logins_map(&presented)}),
        ),
    ];
    for (operation, request) in calls {
        let case = format!("a second user of a held provider on {operation}");
        let answered = emulator.call(operation, &request).await;
        assert_conflict(
            &case,
            &answered,
            CANNOT_LINK_LOGINS,
            &[&identity_id, FACEBOOK, GOOGLE],
        );
    }
    assert_eq!(
        identity_count(&emulator, &pool_id).await,
        before,
        "a refused link mints no identity"
    );
    let mut still = listed_logins(&emulator, &pool_id, &identity_id).await;
    still.sort();
    let mut expected = vec![FACEBOOK.to_string(), GOOGLE.to_string()];
    expected.sort();
    assert_eq!(
        still, expected,
        "the refused links left the identity linked to {expected:?}, got {still:?}"
    );

    // Nothing was linked: the refused login, presented ALONE, mints an identity of its own
    // holding only its provider.
    let own = identity_of(&emulator, &pool_id, std::slice::from_ref(&newcomer)).await;
    assert_ne!(
        own, identity_id,
        "the refused login must not have been linked to {identity_id}"
    );
    assert_eq!(
        listed_logins(&emulator, &pool_id, &own).await,
        vec![FACEBOOK.to_string()],
        "the newcomer's own identity holds only its provider"
    );

    // And once the held login is removed, the provider is free: the same combination is served
    // and the newcomer is linked to the identity that named it.
    let freed: Entry = (FACEBOOK, "a-user-linked-after-the-unlink".to_string());
    emulator
        .ok(
            "UnlinkIdentity",
            &json!({
                "IdentityId": &identity_id,
                "Logins": logins_map(&held),
                "LoginsToRemove": [FACEBOOK],
            }),
        )
        .await;
    let linked = identity_of(
        &emulator,
        &pool_id,
        &[held[1].clone(), freed.clone()],
    )
    .await;
    assert_eq!(
        linked, identity_id,
        "once the held login is unlinked the newcomer is linked to {identity_id}, got {linked}"
    );
    let alone = identity_of(&emulator, &pool_id, std::slice::from_ref(&freed)).await;
    assert_eq!(
        alone, identity_id,
        "the linked newcomer resolves {identity_id} on its own, got {alone}"
    );
}

/// RULE: the `Logins` keys of `GetId` are PUBLIC providers', so the pool's own
/// `DeveloperProviderName` is refused as the bad parameter it is and mints nothing — while the
/// same developer user reaches its identity through the developer surface.
#[tokio::test]
async fn the_pools_developer_provider_is_not_a_public_provider_of_get_id() {
    let emulator = Emulator::new();
    let pool_id =
        pool_with_developer_provider(&emulator, "get-id-public-providers", Some(DEVELOPER_PROVIDER))
            .await;

    // The rows differ along the developer user identifier presented and what is presented
    // beside it: the developer provider alone, and beside a public provider's login the pool
    // does declare.
    let rows: Vec<(&str, Vec<Entry>)> = vec![
        (
            "the developer provider alone",
            vec![(DEVELOPER_PROVIDER, "member-x".to_string())],
        ),
        (
            "another identifier of the same developer provider",
            vec![(DEVELOPER_PROVIDER, "member.y_1-2".to_string())],
        ),
        (
            "the developer provider beside a public provider's login",
            vec![
                (DEVELOPER_PROVIDER, "member-z".to_string()),
                (FACEBOOK, "a-facebook-access-token".to_string()),
            ],
        ),
    ];

    let before = identity_count(&emulator, &pool_id).await;
    for (case, presented) in &rows {
        let (status, body) = emulator
            .call(
                "GetId",
                &json!({"IdentityPoolId": &pool_id, "Logins": logins_map(presented)}),
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (REFUSED_STATUS, "InvalidParameterException"),
            "case {case:?}: expected ({REFUSED_STATUS}, InvalidParameterException), got \
             ({status}, {body})"
        );
        let got = error_message(case, &body);
        assert_eq!(
            got, NO_PUBLIC_PROVIDER,
            "case {case:?}: expected the message {NO_PUBLIC_PROVIDER:?}, got {got:?}"
        );
        assert!(
            !got.contains(DEVELOPER_PROVIDER) && !got.contains(pool_id.as_str()),
            "case {case:?}: the refusal names neither the provider nor the pool, got {got:?}"
        );
    }
    assert_eq!(
        identity_count(&emulator, &pool_id).await,
        before,
        "a refused GetId creates no identity in the pool"
    );

    // The contrast, on both sides: a PUBLIC provider's login the pool declares is served by
    // `GetId`, and the developer user the rows presented reaches an identity of its own through
    // the operation that takes a developer provider.
    let public = identity_of(
        &emulator,
        &pool_id,
        &[(FACEBOOK, "a-facebook-access-token".to_string())],
    )
    .await;
    let minted = emulator
        .ok(
            "GetOpenIdTokenForDeveloperIdentity",
            &token_request(&pool_id, &[(DEVELOPER_PROVIDER, "member-x")], None, None),
        )
        .await;
    let developer_identity = minted["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("the developer mint answers an IdentityId, got {minted}"));
    assert_ne!(
        developer_identity, public,
        "the developer user's identity is its own, got the public provider's {public}"
    );
}
