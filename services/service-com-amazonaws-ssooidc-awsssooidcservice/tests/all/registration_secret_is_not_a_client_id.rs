// SPDX-License-Identifier: CC0-1.0

//! RULE: the `clientSecret` a registration is issued is never a value a reader can take
//! for a `clientId`.
//!
//! The two members of the pair are vended in two different forms — the id begins with
//! `CLIENT_ID_PREFIX` and carries its Region, the secret ends in the base64url of its
//! compact-JWS protected header — and a secret is drawn from random bytes whose base64url
//! can begin with ANY character of the alphabet, that prefix among them. So the
//! distinctness of the two forms is a property of the MINTER, not of one draw: a client
//! holding a registration, or a tool reading a persisted one, must be able to tell which
//! member it is looking at for every registration the service ever issues, not for most
//! of them.
//!
//! Asserted over many registrations rather than over the handful one flow makes, because
//! one draw colliding with the prefix has a 1-in-64 chance: a suite that registers a few
//! clients passes against a minter that hands out an id-shaped secret, and this one does
//! not. Every case drives the service through the router the production emulator serves,
//! using the harness the device-flow suite beside this file builds.

use std::collections::HashSet;

use serde_json::json;

use service_com_amazonaws_ssooidc_awsssooidcservice as ssooidc;
use ssooidc::state::{client_secret_protected_header, CLIENT_ID_PREFIX, CLIENT_SECRET_ALGORITHM};

use crate::device_authorization_flow::{text, Emulator, REGION};

/// How many registrations the rule is asserted over.
///
/// A single draw escapes a minter that can hand out a prefixed secret with probability
/// 63/64, so this many independent draws leave such a minter a chance of about one in
/// 10^3 of passing — while the whole table is a few hundred in-process registrations and
/// nothing on disk.
const REGISTRATIONS: usize = 512;

#[tokio::test]
async fn no_registration_is_issued_a_secret_shaped_like_a_client_id() {
    let emulator = Emulator::new();
    let mut secrets: HashSet<String> = HashSet::new();

    for index in 0..REGISTRATIONS {
        let case = format!("registration {index}");
        let (status, response) = emulator
            .post(
                "/client/register",
                REGION,
                &json!({"clientName": format!("probe-{index}"), "clientType": "public"}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected HTTP 200, got {status} with {response}"
        );
        let client_id = text(&response, "clientId");
        let client_secret = text(&response, "clientSecret");

        // The id's own form is what the secret must not wear.
        assert!(
            client_id.starts_with(CLIENT_ID_PREFIX),
            "case {case}: expected a clientId beginning with {CLIENT_ID_PREFIX:?}, got {client_id:?}"
        );
        assert!(
            !client_secret.starts_with(CLIENT_ID_PREFIX),
            "case {case}: the clientSecret wears the clientId's prefix: {client_secret:?}"
        );

        // And the secret is still the secret: redrawing one that collided cannot cost it
        // its own form, nor its uniqueness.
        let header = client_secret_protected_header(&client_secret).unwrap_or_else(|| {
            panic!("case {case}: the clientSecret carries no protected header: {client_secret:?}")
        });
        assert_eq!(
            header["alg"].as_str(),
            Some(CLIENT_SECRET_ALGORITHM),
            "case {case}: unexpected alg in the protected header {header}"
        );
        assert!(
            secrets.insert(client_secret.clone()),
            "case {case}: a clientSecret another registration was already issued"
        );
    }

    assert_eq!(
        secrets.len(),
        REGISTRATIONS,
        "case the whole table: expected one secret per registration, got {}",
        secrets.len()
    );
}
