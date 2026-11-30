// SPDX-License-Identifier: CC0-1.0

//! `GetApiKey`, end to end: the key it reports and the fact that reporting it changes nothing.
//!
//! The rules under test:
//!
//! * "retrieves the API key held by an API key credential provider" — the key reported is
//!   exactly the one the registry holds for the provider named, whatever that key is;
//! * the operation is `@readonly`: two reads answer the same key and neither records a
//!   session or holds a token;
//! * a provider that holds no API key has no key to retrieve, which is the modelled
//!   `ResourceNotFoundException` echoing the identifier from the request.

use service_com_amazonaws_credentialbroker_awstesseradataplane::state::CredentialProvider;

use super::consent_flow::{
    consent_provider, long_api_key, long_key_provider, provider_arn, restricted_provider,
    short_key_provider, workload_provider, Broker, SHORT_API_KEY,
};

/// RULE: the key reported is the one state holds for the provider named — over keys spanning
/// the modelled `ApiKey` length range (1..65536) and the character shapes a key carries.
#[tokio::test]
async fn the_reported_api_key_is_the_one_state_holds() {
    let broker = Broker::new();
    // Rows beyond the fixture's own two, seeded here so the rule is tested on keys the fixture
    // did not fix: the longest key the model admits, and keys of other shapes.
    let extra: Vec<(&str, String, String)> = vec![
        (
            "the longest key the model admits",
            provider_arn("pool3", "maxkey"),
            "x".repeat(65_536),
        ),
        (
            "a key with punctuation",
            provider_arn("pool3", "punctkey"),
            "sk-live_9f8e.7d6c/5b4a+3=".to_string(),
        ),
        (
            "a key of non-ASCII text",
            provider_arn("pool3", "textkey"),
            "clé-d'accès-日本語".to_string(),
        ),
    ];
    {
        let store = broker.state();
        let mut store = store.lock();
        for (_, arn, key) in &extra {
            store.put_provider(CredentialProvider::api_key(arn, key));
        }
    }

    let mut cases: Vec<(&str, String, String)> = vec![
        (
            "the shortest key the model admits",
            short_key_provider(),
            SHORT_API_KEY.to_string(),
        ),
        ("a long key", long_key_provider(), long_api_key()),
    ];
    cases.extend(extra);

    for (name, arn, expected) in cases {
        let answered = broker.get_api_key(&arn).await;
        assert_eq!(
            answered.status, 200,
            "case {name:?}: GetApiKey must answer 200, got {answered:?}"
        );
        assert_eq!(
            answered.text("apiKey"),
            expected,
            "case {name:?}: GetApiKey must report the key state holds for {arn:?}"
        );

        // `@readonly`: reading it again answers the same key, and nothing was recorded.
        let again = broker.get_api_key(&arn).await;
        assert_eq!(
            again.text("apiKey"),
            expected,
            "case {name:?}: a second read must answer the same key, got {again:?}"
        );
        let store = broker.state();
        let store = store.lock();
        assert_eq!(
            store.session_count(),
            0,
            "case {name:?}: a read must record no consent session"
        );
        assert_eq!(
            store.cached_token_count(),
            0,
            "case {name:?}: a read must hold no token"
        );
    }
}

/// RULE: a provider that holds no API key has no key to retrieve — the modelled 404, echoing
/// the provider from the request, for every provider of another kind.
#[tokio::test]
async fn a_provider_holding_no_api_key_has_none_to_retrieve() {
    let broker = Broker::new();
    let cases: &[(&str, String)] = &[
        (
            "an OAuth provider allowing consent and workload grants",
            consent_provider(),
        ),
        (
            "an OAuth provider allowing only workload grants",
            workload_provider(),
        ),
        (
            "an OAuth provider allowing only the consent grant",
            restricted_provider(),
        ),
    ];

    for (name, arn) in cases {
        let refused = broker.get_api_key(arn).await;
        assert_eq!(
            refused.status, 404,
            "case {name:?}: must be refused with 404, got {refused:?}"
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {name:?}: must be a ResourceNotFoundException, got {refused:?}"
        );
        assert_eq!(
            &refused.text("resourceId"),
            arn,
            "case {name:?}: the refusal must echo the provider from the request, got {refused:?}"
        );
        assert!(
            !refused.has("apiKey"),
            "case {name:?}: a refusal carries no key, got {refused:?}"
        );
    }
}

/// RULE: a provider the control plane removed stops resolving, and one it adds starts — the
/// registry is read on every call rather than captured once.
#[tokio::test]
async fn the_registry_is_read_on_every_call() {
    let broker = Broker::new();
    let arn = provider_arn("pool4", "late");

    let before = broker.get_api_key(&arn).await;
    assert_eq!(
        before.status, 404,
        "a provider nobody registered must not resolve, got {before:?}"
    );

    {
        let store = broker.state();
        let mut store = store.lock();
        store.put_provider(CredentialProvider::api_key(&arn, "later-key"));
    }
    let after = broker.get_api_key(&arn).await;
    assert_eq!(
        after.status, 200,
        "a registered provider must resolve, got {after:?}"
    );
    assert_eq!(
        after.text("apiKey"),
        "later-key",
        "the key reported must be the one just registered, got {after:?}"
    );

    {
        let store = broker.state();
        let mut store = store.lock();
        assert!(
            store.remove_provider(&arn),
            "the provider just registered must be held"
        );
    }
    let removed = broker.get_api_key(&arn).await;
    assert_eq!(
        removed.status, 404,
        "a removed provider must stop resolving, got {removed:?}"
    );
}
