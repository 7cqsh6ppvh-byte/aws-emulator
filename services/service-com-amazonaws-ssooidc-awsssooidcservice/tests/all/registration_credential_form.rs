// SPDX-License-Identifier: CC0-1.0

//! The FORM of the credential pair `RegisterClient` issues.
//!
//! RULE: each kind of credential this service hands out is minted in the form IAM
//! Identity Center OIDC vends for THAT kind, never from one generic opaque minter — a
//! `clientId` is a short `_`-prefixed token whose body carries the Region the
//! registration was made in, and a `clientSecret` is a long base64url secret whose tail
//! is the base64url of its compact-JWS protected header naming the key and the MAC
//! algorithm it was minted under. The two members of a registration's credential are
//! therefore structurally distinct from one another and from the device codes and tokens
//! the same service hands out, and a registration made at one regional endpoint is
//! distinguishable from one made at another.
//!
//! The forms are the ones the service's own model carries: the `CreateToken` examples of
//! `com-amazonaws-ssooidc-awsssooidcservice.json`
//! (`smithy_query(query="operation",operation="CreateToken")`, `smithy.api#examples`) hold
//! a `RegisterClient`-issued pair, whose `clientId` is `_`-prefixed with the Region
//! encoded in its body and whose `clientSecret` ends in the base64url of a
//! `{"kid":…,"alg":"HS384"}` protected header. `ClientId` and `ClientSecret` are plain
//! strings with no `@length` and no `@pattern`
//! (`smithy_query(query="shape",shape="ClientId,ClientSecret")`), so what is asserted here
//! is the FORM and never one recorded value.
//!
//! Every case drives the service through the router the production emulator serves, using
//! the harness the device-flow suite beside this file builds.

use std::collections::HashSet;

use serde_json::{json, Value};

use service_com_amazonaws_ssooidc_awsssooidcservice as ssooidc;
use ssooidc::state::{
    client_id_names_region, client_secret_protected_header, CLIENT_ID_PREFIX,
    CLIENT_SECRET_ALGORITHM, GRANT_TYPE_DEVICE_CODE, GRANT_TYPE_REFRESH_TOKEN,
};

use crate::device_authorization_flow::{start_url, text, Emulator};

/// The Regions the table spans. A request's Region is the one its SigV4 credential scope
/// names (`ssooidc::state::request_region`), a plain Region label the model constrains
/// nowhere, so the rows vary what the form has to carry: label length, the number of
/// hyphen-separated parts, and a partition prefix — and none of them is the Region the
/// issue's own recording was made in.
const REGIONS: [&str; 6] = [
    "us-east-1",
    "eu-central-1",
    "ap-southeast-2",
    "me-central-1",
    "us-gov-west-1",
    "ap-northeast-3",
];

/// The registration metadata the table spans beside the Region: the required members
/// alone, and two registrations carrying grants and scopes, so the form is asserted to be
/// the same whatever the request said.
fn registrations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "only the required members",
            json!({"clientName": "aws-cli", "clientType": "public"}),
        ),
        (
            "the device-code grant",
            json!({
                "clientName": "device-only",
                "clientType": "public",
                "grantTypes": [GRANT_TYPE_DEVICE_CODE],
            }),
        ),
        (
            "two grants and a scope",
            json!({
                "clientName": "device-and-refresh",
                "clientType": "public",
                "grantTypes": [GRANT_TYPE_DEVICE_CODE, GRANT_TYPE_REFRESH_TOKEN],
                "scopes": ["sso:account:access"],
            }),
        ),
    ]
}

/// Register `body` in `region` and report the pair the 200 carries.
async fn register(emulator: &Emulator, case: &str, region: &str, body: &Value) -> (String, String) {
    let (status, response) = emulator.post("/client/register", region, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {response}"
    );
    (
        text(&response, "clientId"),
        text(&response, "clientSecret"),
    )
}

/// Whether every character of `value` is in the base64url alphabet (RFC 4648 §5), which
/// both members of the pair are spelled in.
fn is_base64url(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether `value` is the generic opaque spelling this service draws its device codes and
/// tokens in: lower-case hexadecimal and nothing else.
fn is_lowercase_hex(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// RULE (above): a `clientId` is the `_`-prefixed token whose body carries the Region the
/// registration was made in — so it names its own Region and no other, and it is not the
/// generic opaque value.
#[tokio::test]
async fn every_registration_is_issued_a_client_id_tagged_with_its_own_region() {
    let emulator = Emulator::new();
    let mut seen: HashSet<String> = HashSet::new();

    for region in REGIONS {
        for (metadata, body) in registrations() {
            let case = format!("{region} with {metadata}");
            let (client_id, _) = register(&emulator, &case, region, &body).await;

            assert!(
                client_id.starts_with(CLIENT_ID_PREFIX),
                "case {case:?}: expected a clientId beginning with {CLIENT_ID_PREFIX:?}, got {client_id:?}"
            );
            assert!(
                client_id
                    .strip_prefix(CLIENT_ID_PREFIX)
                    .is_some_and(is_base64url),
                "case {case:?}: expected a base64url clientId body, got {client_id:?}"
            );
            assert!(
                !is_lowercase_hex(&client_id),
                "case {case:?}: the clientId is the generic opaque value: {client_id:?}"
            );
            assert!(
                client_id_names_region(&client_id, region),
                "case {case:?}: expected the clientId to carry its own Region, got {client_id:?}"
            );
            for other in REGIONS.iter().filter(|other| **other != region) {
                assert!(
                    !client_id_names_region(&client_id, other),
                    "case {case:?}: the clientId names {other}, a Region it was not registered in: {client_id:?}"
                );
            }
            assert!(
                seen.insert(client_id.clone()),
                "case {case:?}: a clientId another registration was already issued: {client_id:?}"
            );

            // The reported id is the one the registration is held under, so the form is
            // what a later call resolves the registration by.
            assert!(
                emulator.state().lock().clients.contains_key(&client_id),
                "case {case:?}: no registration is held under the reported clientId {client_id:?}"
            );
        }
    }
}

/// RULE (above): a `clientSecret` is the long base64url secret whose tail is its compact-JWS
/// protected header — naming the MAC algorithm and the one key of this service — and it is
/// neither the `clientId`'s form nor the generic opaque value.
#[tokio::test]
async fn every_client_secret_carries_the_protected_header_of_the_key_it_was_minted_under() {
    let emulator = Emulator::new();
    let mut key_ids: HashSet<String> = HashSet::new();
    let mut secrets: HashSet<String> = HashSet::new();

    for region in REGIONS {
        for (metadata, body) in registrations() {
            let case = format!("{region} with {metadata}");
            let (client_id, client_secret) = register(&emulator, &case, region, &body).await;

            assert!(
                is_base64url(&client_secret),
                "case {case:?}: expected a base64url clientSecret, got {client_secret:?}"
            );
            assert!(
                !is_lowercase_hex(&client_secret),
                "case {case:?}: the clientSecret is the generic opaque value: {client_secret:?}"
            );
            assert!(
                secrets.insert(client_secret.clone()),
                "case {case:?}: a clientSecret another registration was already issued"
            );

            // The two members are not one another's shape: the secret is not of the id's
            // FORM — the prefix TOGETHER WITH the Region-tagged body, which is what makes
            // an id an id and what `client_id_names_region` reads as a whole — and it is
            // the longer of the two. The prefix on its own is one character of the
            // base64url alphabet a secret may legitimately be drawn starting with, so
            // asserting that character alone would refuse one secret in 64 for a reason
            // that is not about the form.
            assert!(
                !client_id_names_region(&client_secret, region),
                "case {case:?}: the clientSecret has the clientId's Region-tagged form: \
                 {client_secret:?}"
            );
            assert!(
                client_secret.len() > client_id.len(),
                "case {case:?}: expected the clientSecret to be the longer member, got {} against {}",
                client_secret.len(),
                client_id.len()
            );

            let header = client_secret_protected_header(&client_secret).unwrap_or_else(|| {
                panic!("case {case:?}: the clientSecret carries no protected header")
            });
            assert_eq!(
                header["alg"].as_str(),
                Some(CLIENT_SECRET_ALGORITHM),
                "case {case:?}: unexpected alg in the protected header {header}"
            );
            let key_id = header["kid"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no kid in the protected header {header}"))
                .to_string();
            assert!(
                key_id
                    .split_once('-')
                    .is_some_and(|(_, created)| created.parse::<u64>().is_ok_and(|at| at > 0)),
                "case {case:?}: expected a kid naming the key by the instant it was created, got {key_id:?}"
            );
            key_ids.insert(key_id);
        }
    }

    // One service, one client-secret key: every secret it minted names that key.
    assert_eq!(
        key_ids.len(),
        1,
        "expected every clientSecret of one emulator to name one key, got {key_ids:?}"
    );
}

/// RULE (above): only the registration's two credentials carry these forms — the device
/// code and the tokens of the flow that pair authenticates carry neither — and the pair
/// goes on authenticating the registration, so the form is the credential and not a
/// decoration of the response.
#[tokio::test]
async fn no_other_value_this_service_hands_out_carries_a_registration_credential_form() {
    let emulator = Emulator::new();

    for region in REGIONS {
        let case = format!("the device flow in {region}");
        let (client_id, client_secret) = register(
            &emulator,
            &case,
            region,
            &json!({
                "clientName": "device-and-refresh",
                "clientType": "public",
                "grantTypes": [GRANT_TYPE_DEVICE_CODE, GRANT_TYPE_REFRESH_TOKEN],
            }),
        )
        .await;

        let (status, started) = emulator
            .post(
                "/device_authorization",
                region,
                &json!({
                    "clientId": client_id,
                    "clientSecret": client_secret,
                    "startUrl": start_url(),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the registration's own pair was refused: {started}"
        );
        emulator.approve(&text(&started, "userCode"));
        let (status, token) = emulator
            .post(
                "/token",
                region,
                &json!({
                    "clientId": client_id,
                    "clientSecret": client_secret,
                    "grantType": GRANT_TYPE_DEVICE_CODE,
                    "deviceCode": text(&started, "deviceCode"),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the approved poll answered {token}"
        );

        for member in ["deviceCode", "userCode"] {
            let value = text(&started, member);
            assert_other_form(&case, member, &value, region);
        }
        for member in ["accessToken", "refreshToken"] {
            let value = text(&token, member);
            assert_other_form(&case, member, &value, region);
        }
    }
}

/// A value that is NOT a registration credential: it is not of the client id's FORM — the
/// prefix TOGETHER WITH the Region-tagged body, which `client_id_names_region` reads as a
/// whole — and carries no client secret's protected header, so a reader cannot take it for
/// either member of a registration's pair. The prefix on its own is one character of the
/// base64url alphabet any opaque value may be drawn starting with, so asserting that
/// character alone would refuse one value in 64 for a reason that is not about the form.
fn assert_other_form(case: &str, member: &str, value: &str, region: &str) {
    assert!(
        !client_id_names_region(value, region),
        "case {case:?}: {member} has the clientId's Region-tagged form: {value:?}"
    );
    assert!(
        client_secret_protected_header(value).is_none(),
        "case {case:?}: {member} carries a client secret's protected header: {value:?}"
    );
}
