// SPDX-License-Identifier: CC0-1.0

//! The pre-token-generation trigger CONTRACT: which of its two shapes a pool's configured
//! trigger version answers under, what a reply may state, and what it may not.
//!
//! The rules the rows assert, one level above the recorded cases (a `V1_0` pool whose tokens
//! took the containers only the second contract defines, a number claim issued as a number, a
//! `cognito:` claim a reply invented, a `null` group container read as an empty one, and a
//! malformed container served instead of refused):
//!
//! > 1. A pre-token-generation reply is read under the contract the POOL configured
//! >    (`PreTokenGenerationVersionConfigType.LambdaVersion`, "the user pool trigger version
//! >    of the request that Amazon Cognito sends to your Lambda function. Higher-numbered
//! >    versions add fields that support new features", this service's model): the base
//! >    version's reply customises the identity token through `claimsOverrideDetails`, whose
//! >    claim values are TEXT, and every higher version's customises each token separately
//! >    and the access token's scopes through `claimsAndScopeOverrideDetails`. A container the
//! >    configured contract does not define customises nothing.
//! > 2. A reply may neither add nor override a claim Amazon Cognito states itself — the claims
//! >    that identify a token and every claim of the `cognito:` namespace — and the one
//! >    exception is the access token's audience, which a second-contract reply may set to the
//! >    app client the token is issued to and to no other value.
//! > 3. A `groupOverrideDetails` the reply states as nothing at all leaves the user's stored
//! >    memberships standing; only an explicitly empty container suppresses the group claims.
//! > 4. A reply whose containers are not in the form their contract defines is no reply to
//! >    read: the sign-in is refused `InvalidLambdaResponseException` and mints no token.
//! > 5. `ClientMetadata` reaches the trigger only from the operations whose own documentation
//! >    lists it: `(Admin)InitiateAuth` "invokes the functions for the following triggers, but
//! >    doesn't pass `ClientMetadata`: … Pre token generation …" (that member's own doc), while
//! >    `(Admin)RespondToAuthChallenge` and the refresh-token exchange pass it.
//!
//! The rows span what each rule generalises over: the configured version (`V1_0`, `V2_0`,
//! `V3_0` and the legacy member, from
//! `smithy_query(query="shape",shape="PreTokenGenerationLambdaVersionType")`), which container
//! the reply filled in, the JSON form of a claim value, which reserved claim a reply names,
//! and which container is malformed. Every assertion names its case and reports the value it
//! got.
//!
//! The fixture is `crate::pre_token_generation_overrides`'s own — the Lambda-backed trigger
//! function, the pool, the grouped user and the channel a reply travels on — imported rather
//! than written a second time.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pre_token_generation_overrides::{
    asking_for, asking_through_the_user, assert_claims, claims, cognito, grouped_user, ok,
    pool_with_client, router, running_function, trigger_function, Expect, GOOD_PASSWORD,
    STORED_GROUP,
};

/// The `LambdaConfig` a pool configures the trigger with at `version`, or through the LEGACY
/// member when `version` is `None` — "this parameter and the `PreTokenGeneration` property of
/// `LambdaConfig` have the same value" (`PreTokenGenerationVersionConfigType.LambdaArn`), and
/// that member predates every version above the base one.
fn configured(version: Option<&str>, function: &str) -> Value {
    match version {
        Some(version) => json!({
            "PreTokenGenerationConfig": { "LambdaVersion": version, "LambdaArn": function },
        }),
        None => json!({ "PreTokenGeneration": function }),
    }
}

/// Sign `username` in administratively and answer the status and payload.
async fn sign_in(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> (u16, Value) {
    cognito(
        router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        }),
    )
    .await
}

/// The identity and access token of a sign-in that must have minted them.
fn minted(case: &str, payload: &Value) -> (Value, Value) {
    let result = &payload["AuthenticationResult"];
    let id = result["IdToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an IdToken, got {payload}"));
    let access = result["AccessToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an AccessToken, got {payload}"));
    (
        claims(case, "identity", id),
        claims(case, "access", access),
    )
}

/// One row of the contract-version table.
struct VersionRow {
    case: &'static str,
    /// The trigger version the pool configures, or `None` for the legacy member.
    version: Option<&'static str>,
    /// The `response` half the function answers with.
    answered: Value,
    /// What the minted identity token must carry.
    id_token: Vec<(&'static str, Expect)>,
    /// What the minted access token must carry.
    access_token: Vec<(&'static str, Expect)>,
}

#[tokio::test]
async fn the_contract_a_pool_configured_is_the_one_its_triggers_reply_is_read_under() {
    let router = router();
    let function = trigger_function(&router, "contract-version").await;

    let rows = vec![
        VersionRow {
            case: "the recorded case: a base-version pool whose reply fills in the second \
                   contract's containers",
            version: Some("V1_0"),
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": {
                        "claimsToAddOrOverride": { "hue": "red" },
                        "scopesToAdd": ["store/read"],
                    },
                    "idTokenGeneration": {
                        "claimsToAddOrOverride": { "levels": [1, "two", true] },
                    },
                },
            }),
            id_token: vec![("levels", Expect::Absent)],
            access_token: vec![("hue", Expect::Absent), ("levels", Expect::Absent)],
        },
        VersionRow {
            case: "the same reply once the pool is configured for the second contract",
            version: Some("V2_0"),
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": {
                        "claimsToAddOrOverride": { "hue": "red" },
                        "scopesToAdd": ["store/read"],
                    },
                    "idTokenGeneration": {
                        "claimsToAddOrOverride": { "levels": [1, "two", true] },
                    },
                },
            }),
            id_token: vec![("levels", Expect::Is(json!([1, "two", true])))],
            access_token: vec![("hue", Expect::Is(json!("red")))],
        },
        VersionRow {
            case: "the same reply at a version above the second contract's own",
            version: Some("V3_0"),
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": {
                        "claimsToAddOrOverride": { "levels": [1, "two", true] },
                    },
                },
            }),
            id_token: vec![("levels", Expect::Is(json!([1, "two", true])))],
            access_token: vec![("levels", Expect::Absent)],
        },
        VersionRow {
            case: "a base-version reply whose claim values are a number and a boolean, which \
                   that contract carries as the text of them",
            version: Some("V1_0"),
            answered: json!({
                "claimsOverrideDetails": {
                    "claimsToAddOrOverride": {
                        "shade": 7,
                        "active": true,
                        "tenant": "acme",
                    },
                },
            }),
            id_token: vec![
                ("shade", Expect::Is(json!("7"))),
                ("active", Expect::Is(json!("true"))),
                ("tenant", Expect::Is(json!("acme"))),
            ],
            access_token: vec![("shade", Expect::Absent)],
        },
        VersionRow {
            case: "the same values under the second contract, which carries the JSON the \
                   function stated",
            version: Some("V2_0"),
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": {
                        "claimsToAddOrOverride": { "shade": 7, "active": true },
                    },
                },
            }),
            id_token: vec![
                ("shade", Expect::Is(json!(7))),
                ("active", Expect::Is(json!(true))),
            ],
            access_token: vec![("shade", Expect::Absent)],
        },
        VersionRow {
            case: "the legacy member, which predates the second contract",
            version: None,
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": { "claimsToAddOrOverride": { "hue": "red" } },
                },
            }),
            id_token: vec![("hue", Expect::Absent)],
            access_token: vec![("hue", Expect::Absent)],
        },
        VersionRow {
            case: "a first-contract reply on a pool configured for the second",
            version: Some("V2_0"),
            answered: json!({
                "claimsOverrideDetails": { "claimsToAddOrOverride": { "hue": "red" } },
            }),
            id_token: vec![("hue", Expect::Absent)],
            access_token: vec![("hue", Expect::Absent)],
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("contract-version-{index}"),
            configured(row.version, &function),
        )
        .await;
        let username = format!("contract-signer-{index}");
        grouped_user(&router, &user_pool_id, &username).await;
        asking_through_the_user(&router, &user_pool_id, &username, &row.answered).await;

        let (status, payload) = sign_in(&router, &user_pool_id, &client_id, &username).await;
        assert_eq!(
            status, 200,
            "case {:?}: the sign-in must mint tokens, got {status} with {payload}",
            row.case
        );
        let (id_claims, access_claims) = minted(row.case, &payload);
        assert_claims(row.case, "identity", &id_claims, &row.id_token);
        assert_claims(row.case, "access", &access_claims, &row.access_token);
    }
}

/// One row of the reserved-claim table: what the reply asks of each token, and what the two
/// minted tokens carry.
struct ReservedRow {
    case: &'static str,
    version: &'static str,
    answered: Value,
    id_token: Vec<(&'static str, Expect)>,
    access_token: Vec<(&'static str, Expect)>,
}

#[tokio::test]
async fn a_claim_amazon_cognito_states_itself_is_not_a_triggers_to_write() {
    let router = router();
    let function = trigger_function(&router, "contract-reserved").await;

    let rows = vec![
        ReservedRow {
            case: "the recorded case: a reply inventing a claim of the cognito namespace",
            version: "V2_0",
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": {
                        "claimsToAddOrOverride": {
                            "cognito:tier": "forged-by-trigger",
                            "tier": "stated-by-trigger",
                        },
                    },
                },
            }),
            id_token: vec![
                ("cognito:tier", Expect::Absent),
                // A claim OUTSIDE that namespace, in the same reply, is still applied.
                ("tier", Expect::Is(json!("stated-by-trigger"))),
            ],
            access_token: vec![("cognito:tier", Expect::Absent)],
        },
        ReservedRow {
            case: "a base-version reply overriding the subject, the token use and a cognito \
                   claim",
            version: "V1_0",
            answered: json!({
                "claimsOverrideDetails": {
                    "claimsToAddOrOverride": {
                        "sub": "not-this-users-id",
                        "token_use": "access",
                        "cognito:username": "someone-else",
                        "nickname": "kept",
                    },
                },
            }),
            id_token: vec![
                ("sub", Expect::Other(json!("not-this-users-id"))),
                ("token_use", Expect::Is(json!("id"))),
                ("cognito:username", Expect::Other(json!("someone-else"))),
                ("nickname", Expect::Is(json!("kept"))),
            ],
            access_token: vec![("token_use", Expect::Is(json!("access")))],
        },
        ReservedRow {
            case: "a reply setting the access token's audience to the app client it is \
                   issued to",
            version: "V2_0",
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": { "claimsToAddOrOverride": { "aud": "THE-CLIENT" } },
                },
            }),
            id_token: vec![("aud", Expect::Present)],
            access_token: vec![("aud", Expect::Present)],
        },
        ReservedRow {
            case: "a reply setting the access token's audience to another value, which no \
                   access token of this client may state",
            version: "V2_0",
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": {
                        "claimsToAddOrOverride": { "aud": "someone-elses-api" },
                    },
                },
            }),
            id_token: vec![("aud", Expect::Other(json!("someone-elses-api")))],
            access_token: vec![("aud", Expect::Absent)],
        },
        ReservedRow {
            case: "a reply stating the app client's own id as the one-entry list a JWT \
                   audience may be",
            version: "V2_0",
            answered: json!({
                "claimsAndScopeOverrideDetails": {
                    "accessTokenGeneration": {
                        "claimsToAddOrOverride": { "aud": ["THE-CLIENT"] },
                    },
                },
            }),
            id_token: vec![("aud", Expect::Present)],
            access_token: vec![("aud", Expect::Present)],
        },
        ReservedRow {
            case: "a base-version reply asking for the same audience, which that contract \
                   cannot state",
            version: "V1_0",
            answered: json!({
                "claimsOverrideDetails": { "claimsToAddOrOverride": { "aud": "THE-CLIENT" } },
            }),
            id_token: vec![("aud", Expect::Present)],
            access_token: vec![("aud", Expect::Absent)],
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("contract-reserved-{index}"),
            configured(Some(row.version), &function),
        )
        .await;
        let username = format!("reserved-signer-{index}");
        grouped_user(&router, &user_pool_id, &username).await;
        // The app client's own id is what the audience rows ask for, so the reply is written
        // with the id this pool minted in place of the row's placeholder.
        let answered: Value = serde_json::from_str(
            &row.answered.to_string().replace("THE-CLIENT", &client_id),
        )
        .expect("the row's reply stays JSON once the app client id is in it");
        asking_through_the_user(&router, &user_pool_id, &username, &answered).await;

        let (status, payload) = sign_in(&router, &user_pool_id, &client_id, &username).await;
        assert_eq!(
            status, 200,
            "case {:?}: the sign-in must mint tokens, got {status} with {payload}",
            row.case
        );
        let (id_claims, access_claims) = minted(row.case, &payload);
        assert_claims(row.case, "identity", &id_claims, &row.id_token);
        assert_claims(row.case, "access", &access_claims, &row.access_token);
        // The audience the access token carries, where it carries one, is the app client's
        // own id and nothing the reply invented.
        if let Some(audience) = access_claims.get("aud") {
            assert_eq!(
                audience.as_str(),
                Some(client_id.as_str()),
                "case {:?}: the access token's aud must be the app client id, got {audience}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_group_container_stated_as_nothing_keeps_the_stored_memberships() {
    let router = router();
    let function = trigger_function(&router, "contract-groups").await;

    // (case, the group container the reply states, the cognito:groups both tokens carry)
    let rows = [
        (
            "the recorded case: a container stated as nothing at all",
            json!({ "groupOverrideDetails": null }),
            Expect::Is(json!([STORED_GROUP])),
        ),
        (
            "a container the reply leaves out entirely",
            json!({}),
            Expect::Is(json!([STORED_GROUP])),
        ),
        (
            "an explicitly empty container, which suppresses the group claims",
            json!({ "groupOverrideDetails": {} }),
            Expect::Absent,
        ),
        (
            "a container naming groups of its own",
            json!({ "groupOverrideDetails": { "groupsToOverride": ["leads"] } }),
            Expect::Is(json!(["leads"])),
        ),
    ];

    for (index, (case, container, expected)) in rows.into_iter().enumerate() {
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("contract-groups-{index}"),
            configured(Some("V2_0"), &function),
        )
        .await;
        let username = format!("group-signer-{index}");
        grouped_user(&router, &user_pool_id, &username).await;
        asking_through_the_user(
            &router,
            &user_pool_id,
            &username,
            &json!({ "claimsAndScopeOverrideDetails": container }),
        )
        .await;

        let (status, payload) = sign_in(&router, &user_pool_id, &client_id, &username).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the sign-in must mint tokens, got {status} with {payload}"
        );
        let (id_claims, access_claims) = minted(case, &payload);
        for (kind, claims) in [("identity", &id_claims), ("access", &access_claims)] {
            assert_claims(case, kind, claims, &[("cognito:groups", expected.clone())]);
        }
    }
}

#[tokio::test]
async fn a_reply_whose_containers_are_not_in_their_contracts_form_refuses_the_sign_in() {
    let router = router();
    let function = trigger_function(&router, "contract-malformed").await;

    // (case, the configured version, the response half the function answers with, whether the
    // sign-in is refused)
    let rows = [
        (
            "the recorded case: the group names answered as one name",
            "V2_0",
            json!({
                "claimsAndScopeOverrideDetails": {
                    "groupOverrideDetails": { "groupsToOverride": "leads" },
                },
            }),
            true,
        ),
        (
            "the preferred role answered as a list of roles",
            "V2_0",
            json!({
                "claimsAndScopeOverrideDetails": {
                    "groupOverrideDetails": {
                        "preferredRole": ["arn:aws:iam::000000000000:role/leads"],
                    },
                },
            }),
            true,
        ),
        (
            "a base-version claim value answered as an object",
            "V1_0",
            json!({
                "claimsOverrideDetails": {
                    "claimsToAddOrOverride": { "shade": { "hue": "red" } },
                },
            }),
            true,
        ),
        (
            "the claims to suppress answered as one claim name",
            "V2_0",
            json!({
                "claimsAndScopeOverrideDetails": {
                    "idTokenGeneration": { "claimsToSuppress": "email" },
                },
            }),
            true,
        ),
        (
            "the same containers in the form their contract defines",
            "V2_0",
            json!({
                "claimsAndScopeOverrideDetails": {
                    "groupOverrideDetails": {
                        "groupsToOverride": ["leads"],
                        "preferredRole": "arn:aws:iam::000000000000:role/leads",
                    },
                    "idTokenGeneration": { "claimsToSuppress": ["email"] },
                },
            }),
            false,
        ),
    ];

    for (index, (case, version, answered, refused)) in rows.into_iter().enumerate() {
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("contract-malformed-{index}"),
            configured(Some(version), &function),
        )
        .await;
        let username = format!("malformed-signer-{index}");
        grouped_user(&router, &user_pool_id, &username).await;
        asking_through_the_user(&router, &user_pool_id, &username, &answered).await;

        let (status, payload) = sign_in(&router, &user_pool_id, &client_id, &username).await;
        if !refused {
            assert_eq!(
                status, 200,
                "case {case:?}: the sign-in must mint tokens, got {status} with {payload}"
            );
            continue;
        }
        assert_eq!(
            (status, payload["__type"].as_str()),
            (400, Some("InvalidLambdaResponseException")),
            "case {case:?}: the sign-in must be refused the invalid Lambda response, got \
             {status} with {payload}"
        );
        assert!(
            payload["AuthenticationResult"].is_null(),
            "case {case:?}: a refused sign-in mints no token, got {payload}"
        );
    }
}

/// The handler that reports what the trigger SAW of the call's `ClientMetadata`, as one claim
/// of the identity token it customises.
const REPORTING_HANDLER: &str = r#"
import json


def lambda_handler(event, context):
    seen = json.dumps(event["request"].get("clientMetadata"))
    event["response"] = {
        "claimsAndScopeOverrideDetails": {
            "idTokenGeneration": {"claimsToAddOrOverride": {"seen_metadata": seen}},
        },
    }
    return event
"#;

#[tokio::test]
async fn client_metadata_reaches_the_trigger_only_from_the_operations_that_pass_it() {
    let router = router();
    let function = running_function(&router, "contract-metadata", REPORTING_HANDLER).await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "contract-metadata",
        configured(Some("V2_0"), &function),
    )
    .await;
    grouped_user(&router, &user_pool_id, "metadata-signer").await;
    // A user an administrator created with a temporary password owes a password change, so
    // its sign-in answers a challenge whose RESPONSE is the operation that does pass the
    // metadata on.
    ok(
        &router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": "metadata-challenged",
            "TemporaryPassword": GOOD_PASSWORD,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;

    /// The metadata every call below carries, so the only difference between them is which
    /// operation it was carried on.
    fn carried() -> Value {
        json!({ "stage": "initiate" })
    }

    let (status, by_password) = cognito(
        &router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": "metadata-signer", "PASSWORD": GOOD_PASSWORD },
            "ClientMetadata": carried(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the administrative sign-in must mint tokens, got {status} with {by_password}"
    );
    let case = "an administrative sign-in, which passes the trigger no ClientMetadata";
    let (id_claims, _) = minted(case, &by_password);
    assert_claims(
        case,
        "identity",
        &id_claims,
        &[("seen_metadata", Expect::Is(json!("null")))],
    );

    // The self-service sign-in carries the same sentence in its own documentation, so its
    // trigger sees nothing either.
    let case = "a self-service sign-in, which passes the trigger no ClientMetadata";
    let (status, self_service) = cognito(
        &router,
        "InitiateAuth",
        &json!({
            "ClientId": client_id,
            "AuthFlow": "USER_PASSWORD_AUTH",
            "AuthParameters": { "USERNAME": "metadata-signer", "PASSWORD": GOOD_PASSWORD },
            "ClientMetadata": carried(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the sign-in must mint tokens, got {status} with {self_service}"
    );
    let (id_claims, _) = minted(case, &self_service);
    assert_claims(
        case,
        "identity",
        &id_claims,
        &[("seen_metadata", Expect::Is(json!("null")))],
    );

    // The challenge RESPONSE does pass it, so the same trigger sees the map that call carried.
    let challenged = ok(
        &router,
        "AdminInitiateAuth",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
            "AuthParameters": {
                "USERNAME": "metadata-challenged",
                "PASSWORD": GOOD_PASSWORD,
            },
        }),
    )
    .await;
    let session = challenged["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("the challenge must carry a session, got {challenged}"))
        .to_string();
    let case = "a challenge response, which does pass the trigger its ClientMetadata";
    let answered = ok(
        &router,
        "AdminRespondToAuthChallenge",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "ChallengeName": "NEW_PASSWORD_REQUIRED",
            "Session": session,
            "ChallengeResponses": {
                "USERNAME": "metadata-challenged",
                "NEW_PASSWORD": "Ch0senPassw0rd!",
            },
            "ClientMetadata": { "stage": "respond" },
        }),
    )
    .await;
    let (id_claims, _) = minted(case, &answered);
    assert_claims(
        case,
        "identity",
        &id_claims,
        &[(
            "seen_metadata",
            // The handler renders what it saw with Python's own JSON spacing, which is the
            // text the claim carries.
            Expect::Is(json!("{\"stage\": \"respond\"}")),
        )],
    );

    // The warm-up channel of the shared fixture is untouched by any of this: the metadata a
    // DIRECT invocation carries is the function's own input.
    let asked = asking_for(&json!({ "warm": true }));
    assert_eq!(
        asked["overrides"].as_str(),
        Some("{\"warm\":true}"),
        "the fixture's own channel must still state what it asks for, got {asked}"
    );
}

#[tokio::test]
async fn the_tokens_of_one_sign_in_and_the_event_logged_for_it_name_the_same_event() {
    let router = router();
    // Threat protection is what LOGS an authentication event at all — `UserPoolAddOns`
    // "contains settings for activation of threat protection" and "to activate this setting,
    // your user pool must be on the Plus tier" (this service's model).
    let user_pool_id = ok(
        &router,
        "CreateUserPool",
        &json!({
            "PoolName": "event-id-pool",
            "UserPoolTier": "PLUS",
            "UserPoolAddOns": { "AdvancedSecurityMode": "ENFORCED" },
        }),
    )
    .await["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();
    let client_id = ok(
        &router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "event-id-client",
            "ExplicitAuthFlows": ["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_USER_PASSWORD_AUTH"],
        }),
    )
    .await["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string();
    let username = "event-id-signer";
    grouped_user(&router, &user_pool_id, username).await;

    // Two sign-ins, each through a different operation, so the rule is asserted over more
    // than one shape of call: each one's two tokens name ONE event, and the two sign-ins name
    // different events.
    let mut minted_events: Vec<String> = Vec::new();
    for (case, operation, body) in [
        (
            "an administrative sign-in",
            "AdminInitiateAuth",
            json!({
                "UserPoolId": user_pool_id,
                "ClientId": client_id,
                "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
                "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
            }),
        ),
        (
            "a self-service sign-in",
            "InitiateAuth",
            json!({
                "ClientId": client_id,
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
            }),
        ),
    ] {
        let payload = ok(&router, operation, &body).await;
        let (id_claims, access_claims) = minted(case, &payload);
        let id_event = id_claims["event_id"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the identity token must carry an event_id, got {id_claims}")
        });
        let access_event = access_claims["event_id"].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: the access token must carry an event_id, got {access_claims}")
        });
        assert_eq!(
            id_event, access_event,
            "case {case:?}: both tokens of one sign-in must name one event, got {id_event:?} \
             and {access_event:?}"
        );
        minted_events.push(id_event.to_string());
    }
    assert_ne!(
        minted_events[0], minted_events[1],
        "two sign-ins must name different events, got {minted_events:?}"
    );

    // The log of that user's attempts names the same events, newest first.
    let logged = ok(
        &router,
        "AdminListUserAuthEvents",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    let events = logged["AuthEvents"]
        .as_array()
        .unwrap_or_else(|| panic!("the log must list the attempts, got {logged}"));
    let listed: Vec<&str> = events
        .iter()
        .filter_map(|event| event["EventId"].as_str())
        .collect();
    let expected: Vec<&str> = minted_events
        .iter()
        .rev()
        .map(String::as_str)
        .collect();
    assert_eq!(
        listed, expected,
        "the log must name the events the tokens carry, newest sign-in first, got {listed:?}"
    );
}
