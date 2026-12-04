// SPDX-License-Identifier: CC0-1.0

//! The protected-header TEMPLATE a `RegisterClient` secret ends in, read off the one the
//! service's own model records for such a secret.
//!
//! RULE: a registration's `clientSecret` is secret material the service draws for that
//! registration followed by the base64url of its compact-JWS protected header, and that
//! header is the recorded template BYTE FOR BYTE — a JSON object carrying `kid` then
//! `alg`, in that order, with the `alg` the MAC the secret was authenticated under. Only
//! the material and the epoch second the `kid` names its key by vary from one issued
//! secret to the next.
//!
//! The suite beside this one (`registration_credential_form.rs`) asserts the FORMS of the
//! pair — that a `clientSecret` carries such a header at all, parsed as an object, that
//! its `alg` is the service's, that one emulator names one key, and that no other value
//! the service hands out wears either member's form — over a table of Regions. What is
//! asserted HERE is the one thing a parsed object cannot carry: the exact bytes of the
//! tail, so the member order, the member names and the algorithm are compared against the
//! recorded header rather than against this emulator's own idea of one. The template is
//! read off the recording first
//! ([`the_recorded_example_secret_ends_in_the_protected_header_template`]), which is what
//! makes every case below a comparison with the model and not with the implementation.
//! Everything else about the pair — that each secret is drawn for one registration only,
//! and that the reported pair goes on authenticating the registration it was issued for —
//! belongs to those sibling suites and is not restated here.
//!
//! Every case drives the service through the router the production emulator serves, using
//! the harness the device-flow suite beside this file builds.

use serde_json::{json, Value};

use service_com_amazonaws_ssooidc_awsssooidcservice as ssooidc;
use service_common::jwt::encode_base64url;
use ssooidc::state::{client_secret_protected_header, CLIENT_SECRET_ALGORITHM};

use crate::device_authorization_flow::{text, Emulator, REGION};

/// The `clientSecret` of the `RegisterClient`-issued pair this service's own model carries
/// in its `CreateToken` examples
/// (`smithy_query(query="operation",operation="CreateToken")`, `smithy.api#examples`): the
/// example's stand-in for the secret material, then the base64url of the protected header
/// such a secret ends in. The ONE recorded row of this suite — the template is read off
/// it, and the value itself is expected of no response, because the material and the key's
/// creation instant are what the service draws per registration.
const MODEL_EXAMPLE_CLIENT_SECRET: &str =
    "VERYLONGSECRETeyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0";

/// The `kid` the recorded protected header names its key by: the key-naming prefix and the
/// epoch second that key was created, which is the varying part of the template.
const MODEL_EXAMPLE_KEY_ID: &str = "key-1564028099";

/// A credential nobody can guess is not a handful of characters, and the material ahead of
/// the header is what carries that unguessability. The FLOOR is asserted and not this
/// emulator's own width: `ClientSecret` is a plain string with no `@length` and no
/// `@pattern` (`smithy_query(query="shape",shape="ClientSecret")`), so the model states no
/// width to pin.
const MINIMUM_MATERIAL_WIDTH: usize = 32;

/// The tail a secret authenticated under the key `kid` ends in: the base64url of the
/// protected header, written out member by member in the recorded ORDER — the `kid` first,
/// the `alg` behind it — because the order is part of the value a reader decodes.
fn protected_header_tail(kid: &str) -> String {
    encode_base64url(format!(r#"{{"kid":"{kid}","alg":"{CLIENT_SECRET_ALGORITHM}"}}"#).as_bytes())
}

/// The registration metadata the table spans: what the rule generalises over is the
/// metadata a registration carries, and none of it may reach the tail — the required
/// members alone, a grant list with scopes, a name far longer than any of them, and a name
/// outside ASCII (`ClientName` is a plain string the model puts no length or pattern
/// constraint on).
fn registrations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "only the required members",
            json!({"clientName": "aws-cli", "clientType": "public"}),
        ),
        (
            "a grant list and scopes",
            json!({
                "clientName": "device-and-refresh",
                "clientType": "public",
                "grantTypes": [ssooidc::state::GRANT_TYPE_DEVICE_CODE],
                "scopes": ["sso:account:access"],
            }),
        ),
        (
            "a name longer than any other row's",
            json!({"clientName": "n".repeat(400), "clientType": "public"}),
        ),
        (
            "a name outside ASCII",
            json!({"clientName": "клиент-アプリ-ø", "clientType": "public"}),
        ),
    ]
}

/// RULE (above): the recorded secret of the model's own example ends in exactly that
/// template — material, then the base64url of a `{"kid":…,"alg":…}` header in that member
/// order — so every case below is checked against the recording rather than against the
/// implementation, the algorithm the template names included.
#[test]
fn the_recorded_example_secret_ends_in_the_protected_header_template() {
    let case = "the model's own CreateToken example";
    let tail = protected_header_tail(MODEL_EXAMPLE_KEY_ID);
    assert!(
        MODEL_EXAMPLE_CLIENT_SECRET.ends_with(&tail),
        "case {case:?}: the recorded secret does not end in the template this suite asserts: {MODEL_EXAMPLE_CLIENT_SECRET:?} against {tail:?}"
    );
    assert!(
        MODEL_EXAMPLE_CLIENT_SECRET.len() > tail.len(),
        "case {case:?}: the recorded secret carries no material ahead of its header"
    );
}

/// RULE (above): every registration is answered with a secret whose tail is that recorded
/// template byte for byte, with secret material ahead of it — whatever metadata the
/// request carried.
#[tokio::test]
async fn every_registration_secret_ends_in_the_recorded_protected_header_template() {
    let emulator = Emulator::new();

    for (case, body) in registrations() {
        let (status, response) = emulator.post("/client/register", REGION, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {response}"
        );
        let client_secret = text(&response, "clientSecret");

        // The key the secret names is read with the service's own reader of the form, so
        // this suite keeps no second locator of the header.
        let header = client_secret_protected_header(&client_secret).unwrap_or_else(|| {
            panic!("case {case:?}: the clientSecret carries no protected header")
        });
        let key_id = header["kid"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no kid in the protected header {header}"))
            .to_string();

        // The tail is the RECORDED header byte for byte — member order, member names and
        // algorithm together — and what stands ahead of it is the secret material.
        let tail = protected_header_tail(&key_id);
        let material = client_secret.strip_suffix(&tail).unwrap_or_else(|| {
            panic!(
                "case {case:?}: the clientSecret does not end in the base64url of the recorded \
                 {{kid, alg}} header template: {client_secret:?} against {tail:?}"
            )
        });
        assert!(
            material.len() >= MINIMUM_MATERIAL_WIDTH,
            "case {case:?}: expected at least {MINIMUM_MATERIAL_WIDTH} characters of material ahead of the header, got {} in {client_secret:?}",
            material.len()
        );
    }
}
