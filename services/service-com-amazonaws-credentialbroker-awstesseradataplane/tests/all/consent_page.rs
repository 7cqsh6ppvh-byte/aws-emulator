// SPDX-License-Identifier: CC0-1.0

//! The address `StartOAuthSession` publishes in `authorizationUrl`.
//!
//! The rules under test:
//!
//! * the address is composed ONCE, by the call that starts the session, out of the endpoint
//!   THIS emulator is served at plus that session's own path, and is then STORED — so it leads
//!   back to this emulator rather than to a host it does not answer on, it carries the scheme
//!   the modelled `authorizationUrl` admits, and every later read of the session reports the
//!   same bytes;
//! * the handle the address names is the session's own, so two sessions never name one
//!   address;
//! * this emulator answers NOTHING at that address: the consent step is performed wherever the
//!   end user's identity provider performs it, and the broker's own surface is its modelled
//!   operations, every one of which the framework authenticates.

use serde_json::json;
use service_com_amazonaws_credentialbroker_awstesseradataplane::service::consent_page;

use super::consent_flow::{consent_provider, served_base, served_path, Broker};

/// The authority of the endpoint this emulator is served at, which the published address
/// carries.
fn served_authority() -> String {
    served_base()
        .split_once("://")
        .map_or_else(
            || served_base().to_string(),
            |(_scheme, authority)| authority.trim_end_matches('/').to_string(),
        )
}

/// RULE: the published address is this emulator's own endpoint followed by the session's own
/// path, under the scheme the model admits — for every shape of start request.
#[tokio::test]
async fn the_published_address_is_this_emulators_own_endpoint_and_the_sessions_own_path() {
    let broker = Broker::new();
    let cases: &[(&str, &[&str])] = &[
        ("no scopes", &[]),
        ("one scope", &["openid"]),
        ("several scopes", &["openid", "profile", "offline_access"]),
    ];

    let mut addresses: Vec<String> = Vec::new();
    for (name, scopes) in cases {
        let mut request = json!({
            "credentialProviderArn": consent_provider(),
            "sessionBindingUrl": "https://example.com/cb",
        });
        if !scopes.is_empty() {
            request
                .as_object_mut()
                .expect("the request body is a JSON object")
                .insert("scopes".to_string(), json!(scopes));
        }
        let started = broker.start_session(&request).await;
        assert_eq!(
            started.status, 200,
            "case {name:?}: StartOAuthSession must answer 200, got {started:?}"
        );
        let session_uri = started.text("sessionUri");
        let authorization_url = started.text("authorizationUrl");
        let handle = session_uri
            .strip_prefix("urn:ietf:params:oauth:request_uri:")
            .unwrap_or_default();

        // The modelled `authorizationUrl` is `^https://[^\s]+$`, and the address is on this
        // emulator's own endpoint.
        assert!(
            authorization_url.starts_with("https://")
                && !authorization_url.contains(char::is_whitespace),
            "case {name:?}: the address must match the modelled pattern, got \
             {authorization_url:?}"
        );
        assert_eq!(
            served_path(&authorization_url),
            consent_page::consent_path(handle),
            "case {name:?}: the address must name this session's own path"
        );
        assert!(
            authorization_url.contains(&served_authority()),
            "case {name:?}: the address must lead back to this emulator at {:?}, got \
             {authorization_url:?}",
            served_authority()
        );

        // Stored, not recomposed: the session holds exactly what the call reported.
        {
            let store = broker.state();
            let store = store.lock();
            let session = store
                .session(&session_uri)
                .unwrap_or_else(|| panic!("case {name:?}: no session stored at {session_uri:?}"));
            assert_eq!(
                session.authorization_url, authorization_url,
                "case {name:?}: the reported address must be the stored one"
            );
        }
        addresses.push(authorization_url);
    }

    let mut unique = addresses.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        addresses.len(),
        "two sessions must never name one address, got {addresses:?}"
    );
}

/// RULE: this emulator answers nothing at the published address — it is where the end user's
/// identity provider performs the consent step, not a surface this service serves. A request
/// carrying no credential reaches no part of this service, and changes nothing.
#[tokio::test]
async fn this_emulator_serves_nothing_at_the_published_address() {
    let broker = Broker::new();
    let started = broker
        .start_session(&json!({
            "credentialProviderArn": consent_provider(),
            "sessionBindingUrl": "https://example.com/cb",
            "scopes": ["openid"],
        }))
        .await;
    let session_uri = started.text("sessionUri");
    let authorization_url = started.text("authorizationUrl");

    for method in [http::Method::GET, http::Method::HEAD, http::Method::POST] {
        let answered = broker.fetch(&authorization_url, method.clone()).await;
        assert_ne!(
            answered.status, 200,
            "a {method} of {authorization_url:?} must not be served, got {answered:?}"
        );
        assert!(
            !answered.body.contains(&session_uri),
            "an unauthenticated request must be told nothing about the session, got \
             {answered:?}"
        );
        assert!(
            !answered.header("content-type").starts_with("text/html"),
            "this service serves no web page, got {answered:?}"
        );
    }

    // And the session is untouched by those requests: it is still waiting to be bound, and the
    // binding still works.
    let bound = broker.complete_binding(&session_uri).await;
    assert_eq!(
        bound.status, 200,
        "the session must still be bindable, got {bound:?}"
    );
}
