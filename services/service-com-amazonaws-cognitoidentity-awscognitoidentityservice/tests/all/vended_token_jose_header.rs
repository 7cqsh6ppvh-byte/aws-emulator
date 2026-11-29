// SPDX-License-Identifier: CC0-1.0

//! The JOSE HEADER of the OpenID Connect token this service vends, over the same
//! `MultiServiceRouter` the production router builds.
//!
//! RULE: a token Amazon Cognito Identity vends is a signed JWS whose header says WHAT signed
//! it and HOW, which is what every relying party of such a token reads before it checks a
//! signature (RFC 7515 §5.2) — `sts:AssumeRoleWithWebIdentity` and any JOSE library with
//! verification on. Three things are in it:
//!
//! * `alg`, the algorithm the token was signed under: `RS512`, RSASSA-PKCS1-v1_5 using
//!   SHA-512 (RFC 7518 §3.3) — never the unsecured `none` of RFC 7519 §6, which names no
//!   signature at all;
//! * `typ`, the media type the issuer names its assertion by: `JWS` (RFC 7515 §4.1.9);
//! * `kid`, the key a verifier finds in the key set the issuer publishes. The signing
//!   identity behind one issuer is per REGION — a token is minted for an identity of one
//!   identity pool, and a pool lives in the Region its `REGION:GUID` id names — so the `kid`
//!   names that Region, and a token of one Region verifies against the key published under
//!   that name and not against another Region's.
//!
//! And the signature itself verifies over the token's own encoded header and payload, so a
//! header that says all this is not merely saying it.
//!
//! The rows differ along what the rule generalises over: the REGION the pool was created in
//! (which decides the signing key), the operation that minted the token (`GetOpenIdToken` and
//! `GetOpenIdTokenForDeveloperIdentity`) and the flow the mint was in (a guest identity, a
//! federated login, a back-end-authenticated developer user).
//!
//! The harness is `identity_pool_flow`'s: one shared engine behind the one router, with every
//! call made in the Region the row names — the credential scope's Region, which is the Region
//! a pool's id is minted in.

use serde_json::{json, Value};
use service_com_amazonaws_cognitoidentity_awscognitoidentityservice::state::token_signing;

use crate::developer_identity_tokens::{SIGNING_ALGORITHM, SIGNING_HEADER_TYPE};
use crate::identity_pool_flow::Emulator;

/// The developer provider every pool below declares, so the developer-authenticated mint has
/// a domain to name, and the public provider it is fronted by, so a federated row presents a
/// login of a provider its pool declares.
const DEVELOPER_PROVIDER: &str = "login.example.backend";
const PUBLIC_PROVIDER: &str = "graph.facebook.com";

/// Which operation a row mints its token with.
#[derive(Clone, Copy, Debug)]
enum Mint {
    /// `GetOpenIdToken` for a guest identity, which presents no login at all.
    Guest,
    /// `GetOpenIdToken` for an identity reached through a federated login.
    Federated,
    /// `GetOpenIdTokenForDeveloperIdentity`, for a user the caller's own back end
    /// authenticated.
    Developer,
}

/// Create the pool a row mints in, in `region`, and answer its `IdentityPoolId`.
async fn pool(emulator: &Emulator, region: &str, name: &str) -> String {
    emulator
        .ok_in(
            region,
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": true,
                "DeveloperProviderName": DEVELOPER_PROVIDER,
                "SupportedLoginProviders": {PUBLIC_PROVIDER: "declared-app-id"},
            }),
        )
        .await["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateIdentityPool answers an IdentityPoolId for {name}"))
        .to_string()
}

/// Mint one token in `region` as `mint` says, and answer it with the identity it names.
async fn minted(
    emulator: &Emulator,
    case: &str,
    region: &str,
    pool_id: &str,
    mint: Mint,
) -> (String, String) {
    let answered = match mint {
        Mint::Guest => {
            let identity_id = emulator
                .ok_in(region, "GetId", &json!({"IdentityPoolId": pool_id}))
                .await["IdentityId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: GetId answers an IdentityId"))
                .to_string();
            emulator
                .ok_in(region, "GetOpenIdToken", &json!({"IdentityId": identity_id}))
                .await
        }
        Mint::Federated => {
            let logins = json!({PUBLIC_PROVIDER: format!("an-access-token-{region}")});
            let identity_id = emulator
                .ok_in(
                    region,
                    "GetId",
                    &json!({"IdentityPoolId": pool_id, "Logins": &logins}),
                )
                .await["IdentityId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: GetId answers an IdentityId"))
                .to_string();
            emulator
                .ok_in(
                    region,
                    "GetOpenIdToken",
                    &json!({"IdentityId": identity_id, "Logins": logins}),
                )
                .await
        }
        Mint::Developer => {
            emulator
                .ok_in(
                    region,
                    "GetOpenIdTokenForDeveloperIdentity",
                    &json!({
                        "IdentityPoolId": pool_id,
                        "Logins": {DEVELOPER_PROVIDER: format!("backend-user-{region}")},
                    }),
                )
                .await
        }
    };
    let identity_id = answered["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: an IdentityId is answered: {answered}"))
        .to_string();
    let token = answered["Token"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a Token is answered: {answered}"))
        .to_string();
    (identity_id, token)
}

/// RULE: every vended token's header names `RS512`, the `JWS` media type and the key of the
/// POOL's Region, and its signature verifies against the key that header names in the key set
/// this issuer publishes.
#[tokio::test]
async fn every_vended_tokens_header_names_the_signing_key_of_its_pools_region() {
    let emulator = Emulator::new();

    // The Regions a pool is created in — one per row group, so a token of one Region is
    // asserted beside a token of another.
    for (index, region) in ["us-east-1", "eu-west-2", "ap-northeast-1"]
        .into_iter()
        .enumerate()
    {
        let pool_id = pool(&emulator, region, &format!("jose-header-{index}")).await;
        for mint in [Mint::Guest, Mint::Federated, Mint::Developer] {
            let case = format!("{mint:?} in {region}");
            let (identity_id, token) = minted(&emulator, &case, region, &pool_id, mint).await;

            let segments: Vec<&str> = token.split('.').collect();
            assert_eq!(
                segments.len(),
                3,
                "case {case:?}: a compact JWS has three segments, got {token:?}"
            );
            assert!(
                !segments[2].is_empty(),
                "case {case:?}: a signed JWS carries a signature segment, got {token:?}"
            );

            // The reading a relying party makes of a token its ISSUER handed it: it refuses
            // the unsecured form outright, so a token that gets past it is one something
            // signed.
            let read = ::service_common::jwt::read(&token).unwrap_or_else(|defect| {
                panic!("case {case:?}: a relying party reads no token here: {defect}")
            });
            assert_eq!(
                read.algorithm, SIGNING_ALGORITHM,
                "case {case:?}: expected the header to name {SIGNING_ALGORITHM}, got {:?}",
                read.header
            );
            assert_eq!(
                read.header.get("typ").and_then(Value::as_str),
                Some(SIGNING_HEADER_TYPE),
                "case {case:?}: expected the {SIGNING_HEADER_TYPE} media type, got {:?}",
                read.header
            );
            let kid = read
                .header
                .get("kid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let expected_prefix = token_signing::kid_prefix(region);
            assert!(
                kid.starts_with(&expected_prefix) && kid.len() > expected_prefix.len(),
                "case {case:?}: expected a kid naming the key of {region}, got {kid:?}"
            );

            // And the check itself: the signature verifies against the key the header names
            // in the key set this issuer publishes, over the token's own encoded header and
            // payload.
            let published = token_signing::token_key_set();
            let verified = ::service_common::jwt::verify(&token, &published)
                .unwrap_or_else(|defect| {
                    panic!("case {case:?}: the vended token does not verify: {defect}")
                });
            assert_eq!(
                verified.claim_str("sub"),
                Some(identity_id.as_str()),
                "case {case:?}: expected the identity as subject, got {:?}",
                verified.claims
            );
            assert_eq!(
                verified.claim_str("aud"),
                Some(pool_id.as_str()),
                "case {case:?}: expected the pool as audience, got {:?}",
                verified.claims
            );
            assert!(
                published["keys"]
                    .as_array()
                    .is_some_and(|keys| keys.iter().any(|key| key.get("kid")
                        .and_then(Value::as_str)
                        == Some(kid.as_str()))),
                "case {case:?}: expected the key {kid:?} to be published, got {published}"
            );

            // A signature is over the bytes that were signed: one byte of the payload
            // rewritten after signing verifies against nothing, which is what makes the
            // header's claims worth reading.
            let tampered = format!(
                "{}.{}.{}",
                segments[0],
                ::service_common::jwt::encode_base64url(
                    json!({"sub": "rewritten", "aud": pool_id}).to_string().as_bytes()
                ),
                segments[2]
            );
            assert!(
                ::service_common::jwt::verify(&tampered, &published).is_err(),
                "case {case:?}: a token whose payload was rewritten after signing must not \
                 verify"
            );
        }
    }
}
