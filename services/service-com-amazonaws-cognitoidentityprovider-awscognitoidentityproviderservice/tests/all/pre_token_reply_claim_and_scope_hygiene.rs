// SPDX-License-Identifier: CC0-1.0

//! Two hygiene rules a pre-token-generation reply is read under: what a suppressed claim
//! takes with it, and what counts as a scope at all.
//!
//! RULE (suppression): `claimsToSuppress` takes the claim it names out of its token, and a
//! claim this service COMPUTES FROM that claim goes with it. The role claims state what the
//! groups a token reports grant — "Amazon Cognito ID tokens have a `cognito:preferred_role`
//! claim that presents the highest-precedence group that a user belongs to. Both ID and
//! access tokens also contain a `cognito:groups` claim" (`CreateGroup$RoleArn`, this
//! service's model) — so a reply that suppresses the membership claim leaves a token stating
//! neither the groups nor what they grant, whether or not the reply named the role claims
//! too. The cascade runs that way only: suppressing a role claim says nothing about the
//! membership it was computed from.
//!
//! RULE (scopes): a value `scopesToAdd` or `scopesToSuppress` names is a scope only if it has
//! the form `ScopeType` defines — `^[\x21\x23-\x5B\x5D-\x7E]+$`, length 1 to 256
//! (`smithy_query(query="shape",shape="ScopeType")`), which is every printable ASCII
//! character but the space that SEPARATES two scopes in the claim rendering them ("a list of
//! space-delimited, case-sensitive strings", RFC 6749 §3.3), the double quote and the
//! backslash. A value outside that form names no scope, so it reaches the access token's
//! `scope` claim neither whole nor split into the parts it looks like.
//!
//! The rows span what each rule generalises over: for the suppression, which claim the reply
//! names, whether it names the derived ones as well, and BOTH trigger contracts (the first
//! contract's `claimsOverrideDetails` and the second's `claimsAndScopeOverrideDetails`
//! `idTokenGeneration`); for the scopes, which character puts a value outside the form (a
//! space, a tab, a quote, a backslash), the empty value, both published length bounds and one
//! past the long one, a well-formed scope beside a malformed one, and the same form rule
//! applied to a suppression.
//!
//! Every row runs a REAL `python3.12` deployment package through the trigger dispatch, over
//! the fixture the sibling suite `crate::pre_token_generation_overrides` owns, so every claim
//! read back out of a decoded token is that function's own return value. Nothing here asserts
//! a value baked into the service: the pool id, the client id, the function ARN, the group and
//! the user all come back from the state the setup calls created.

use serde_json::{json, Value};

use crate::pre_token_generation_overrides::{
    asking_through_the_user, assert_claims, claims, grouped_user, ok, pool_with_client, router,
    trigger_function, Expect, GOOD_PASSWORD, GRANTED_SCOPE, STORED_GROUP,
};

/// The claim stating the user's group membership.
const GROUPS_CLAIM: &str = "cognito:groups";

/// The identity token's claims computed from that membership.
const ROLES_CLAIM: &str = "cognito:roles";
const PREFERRED_ROLE_CLAIM: &str = "cognito:preferred_role";

/// The claim the access token states its scopes in.
const SCOPE_CLAIM: &str = "scope";

/// The longest a scope is, and the shortest
/// (`smithy_query(query="shape",shape="ScopeType")`: "length min 1, max 256").
const MAX_SCOPE_BYTES: usize = 256;
const MIN_SCOPE_BYTES: usize = 1;

/// Sign `username` in and answer the claims of the access and the identity token the
/// generation minted.
async fn signed_in_claims(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    client_id: &str,
    username: &str,
) -> (Value, Value) {
    let answered = ok(
        router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await;
    let result = &answered["AuthenticationResult"];
    let access = result["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an AccessToken, got {answered}"));
    let id = result["IdToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an IdToken, got {answered}"));
    (claims(case, "access", access), claims(case, "identity", id))
}

/// One suppression row: the reply the function answers with, and which of the three
/// membership claims the identity token is then left with.
struct SuppressionRow {
    case: &'static str,
    /// Whether the reply states its claims under the FIRST contract's member, which this
    /// row's pool configures, rather than the second's.
    first_contract: bool,
    /// The claim names the reply suppresses.
    suppress: Vec<&'static str>,
    /// What the identity token must carry for each of the three claims.
    id_token: Vec<(&'static str, Expect)>,
}

/// RULE: suppressing the membership claim drops the claims computed from it, on either
/// contract; suppressing a derived claim drops that one alone.
#[tokio::test]
async fn suppressing_the_membership_claim_drops_the_claims_computed_from_it() {
    let router = router();
    let function = trigger_function(&router, "pre-token-suppression").await;
    // One pool per contract: WHICH member a reply is read under is the pool's configured
    // trigger version and never the reply's choice.
    let (second_pool, second_client) = pool_with_client(
        &router,
        "suppression-second",
        json!({
            "PreTokenGenerationConfig": { "LambdaVersion": "V2_0", "LambdaArn": function },
        }),
    )
    .await;
    let (first_pool, first_client) = pool_with_client(
        &router,
        "suppression-first",
        json!({
            "PreTokenGenerationConfig": { "LambdaVersion": "V1_0", "LambdaArn": function },
        }),
    )
    .await;
    let username = "suppression-signer";
    grouped_user(&router, &second_pool, username).await;
    grouped_user(&router, &first_pool, username).await;

    let rows: Vec<SuppressionRow> = vec![
        SuppressionRow {
            case: "a reply that suppresses nothing",
            first_contract: false,
            suppress: vec![],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Is(json!([STORED_GROUP]))),
                (ROLES_CLAIM, Expect::Present),
                (PREFERRED_ROLE_CLAIM, Expect::Present),
            ],
        },
        SuppressionRow {
            case: "a second-contract reply suppressing the membership claim alone",
            first_contract: false,
            suppress: vec![GROUPS_CLAIM],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Absent),
                (ROLES_CLAIM, Expect::Absent),
                (PREFERRED_ROLE_CLAIM, Expect::Absent),
            ],
        },
        SuppressionRow {
            case: "a reply naming the membership claim and both derived ones",
            first_contract: false,
            suppress: vec![GROUPS_CLAIM, ROLES_CLAIM, PREFERRED_ROLE_CLAIM],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Absent),
                (ROLES_CLAIM, Expect::Absent),
                (PREFERRED_ROLE_CLAIM, Expect::Absent),
            ],
        },
        SuppressionRow {
            case: "a reply suppressing one derived claim alone",
            first_contract: false,
            suppress: vec![ROLES_CLAIM],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Is(json!([STORED_GROUP]))),
                (ROLES_CLAIM, Expect::Absent),
                (PREFERRED_ROLE_CLAIM, Expect::Present),
            ],
        },
        SuppressionRow {
            case: "a first-contract reply suppressing the membership claim",
            first_contract: true,
            suppress: vec![GROUPS_CLAIM],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Absent),
                (ROLES_CLAIM, Expect::Absent),
                (PREFERRED_ROLE_CLAIM, Expect::Absent),
            ],
        },
        SuppressionRow {
            case: "a first-contract reply suppressing nothing",
            first_contract: true,
            suppress: vec![],
            id_token: vec![
                (GROUPS_CLAIM, Expect::Is(json!([STORED_GROUP]))),
                (ROLES_CLAIM, Expect::Present),
                (PREFERRED_ROLE_CLAIM, Expect::Present),
            ],
        },
    ];

    for row in &rows {
        let suppress = Value::Array(row.suppress.iter().map(|name| json!(name)).collect());
        let (pool, client) = if row.first_contract {
            (&first_pool, &first_client)
        } else {
            (&second_pool, &second_client)
        };
        let reply = if row.first_contract {
            json!({ "claimsOverrideDetails": { "claimsToSuppress": suppress } })
        } else {
            json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": { "claimsToSuppress": suppress },
                },
            })
        };
        asking_through_the_user(&router, pool, username, &reply).await;
        let (access_claims, id_claims) =
            signed_in_claims(&router, row.case, client, username).await;
        assert_claims(row.case, "identity", &id_claims, &row.id_token);
        // The other token's claims are suppressed on their own, so this reply left its
        // membership standing: the cascade is within the token whose claims were suppressed.
        assert_claims(
            row.case,
            "access",
            &access_claims,
            &[(GROUPS_CLAIM, Expect::Is(json!([STORED_GROUP])))],
        );
    }
}

/// One scope row: what the reply's access-token section asks for, and the `scope` claim the
/// minted access token then states.
struct ScopeRow {
    case: &'static str,
    /// The values the reply adds to the sign-in's own grant.
    add: Vec<String>,
    /// The values it asks to be taken out of it.
    suppress: Vec<String>,
    /// The whole `scope` claim the access token must state, space-delimited.
    expected: String,
}

/// RULE: only a value of `ScopeType`'s own form names a scope, so a malformed one reaches the
/// `scope` claim neither whole nor split.
#[tokio::test]
async fn only_a_well_formed_value_reaches_the_scope_claim() {
    let router = router();
    let function = trigger_function(&router, "pre-token-scope-form").await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "scope-form",
        json!({
            "PreTokenGenerationConfig": { "LambdaVersion": "V2_0", "LambdaArn": function },
        }),
    )
    .await;
    let username = "scope-form-signer";
    grouped_user(&router, &user_pool_id, username).await;

    // The two published bounds of a scope's length, and one byte past the long one.
    let shortest = "s".repeat(MIN_SCOPE_BYTES);
    let longest = "l".repeat(MAX_SCOPE_BYTES);
    let too_long = "t".repeat(MAX_SCOPE_BYTES + 1);
    let granted = GRANTED_SCOPE.to_string();

    let rows: Vec<ScopeRow> = vec![
        ScopeRow {
            case: "a well-formed scope",
            add: vec!["inventory.read".to_string()],
            suppress: vec![],
            expected: format!("{granted} inventory.read"),
        },
        ScopeRow {
            case: "a value carrying the separator a scope claim splits on",
            add: vec!["inventory write".to_string()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a value carrying a tab",
            add: vec!["inventory\twrite".to_string()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a value carrying the double quote the form excludes",
            add: vec!["inv\"entory".to_string()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a value carrying the backslash the form excludes",
            add: vec!["inv\\entory".to_string()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a value with no characters at all",
            add: vec![String::new()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a malformed value beside two well-formed ones",
            add: vec![
                "store.read".to_string(),
                "store write".to_string(),
                "store.write".to_string(),
            ],
            suppress: vec![],
            expected: format!("{granted} store.read store.write"),
        },
        ScopeRow {
            case: "a scope of the shortest published length",
            add: vec![shortest.clone()],
            suppress: vec![],
            expected: format!("{granted} {shortest}"),
        },
        ScopeRow {
            case: "a scope of the longest published length",
            add: vec![longest.clone()],
            suppress: vec![],
            expected: format!("{granted} {longest}"),
        },
        ScopeRow {
            case: "a value one byte longer than the longest scope",
            add: vec![too_long.clone()],
            suppress: vec![],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a suppression whose value is not a scope at all",
            add: vec![],
            suppress: vec![format!("{granted} extra")],
            expected: granted.clone(),
        },
        ScopeRow {
            case: "a well-formed suppression of the grant's own scope",
            add: vec!["inventory.read".to_string()],
            suppress: vec![granted.clone()],
            expected: "inventory.read".to_string(),
        },
    ];

    for row in &rows {
        let reply = json!({
            "claimsAndScopeOverrideDetails": {
                "accessTokenGeneration": {
                    "scopesToAdd": row.add,
                    "scopesToSuppress": row.suppress,
                },
            },
        });
        asking_through_the_user(&router, &user_pool_id, username, &reply).await;
        let (access_claims, _) = signed_in_claims(&router, row.case, &client_id, username).await;
        let got = access_claims.get(SCOPE_CLAIM).cloned();
        assert_eq!(
            got.as_ref(),
            Some(&json!(row.expected)),
            "case {:?}: expected the access token's scope claim to be {:?}, got {got:?}",
            row.case,
            row.expected
        );
    }
}
