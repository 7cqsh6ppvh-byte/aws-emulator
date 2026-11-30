// SPDX-License-Identifier: CC0-1.0

//! The broker's TOKEN CACHE, end to end: `GetOAuthToken`'s documented caching rule and the
//! `StartOAuthSession` shortcut that is the same cache read from the other side.
//!
//! The rules under test, each over a table of inputs:
//!
//! * "A call made while a cached token is still valid returns that token instead of
//!   requesting a new one" — a second call with the same input answers the SAME token and
//!   expiry, and holds one entry;
//! * "set `forceAuthentication` to bypass the cache and force a fresh request to the
//!   authorization server" — the token changes, and the new one is what the next cached call
//!   returns;
//! * a token is held under what it was obtained FOR, so a call naming different scopes, a
//!   different grant or a different provider is a different token, while the same scopes in a
//!   different order are the same one;
//! * "when a valid token is already available, this returns it directly and no consent is
//!   needed" — `StartOAuthSession` reports the held token and starts no session;
//! * a grant the provider does not allow is refused with the modelled `ValidationException`.

use serde_json::{json, Value};

use super::consent_flow::{
    consent_provider, restricted_provider, short_key_provider, workload_provider,
    AUTHORIZATION_CODE, CLIENT_CREDENTIALS, TOKEN_EXCHANGE,
};
use super::consent_flow::{epoch_seconds, Broker};
use std::time::SystemTime;

/// RULE: a token request served while a valid token is held returns THAT token, and
/// `forceAuthentication` replaces it with a fresh one — for every shape of scope list.
#[tokio::test]
async fn a_cached_token_is_returned_until_force_authentication_replaces_it() {
    let broker = Broker::new();
    let cases: &[(&str, Option<Vec<&str>>)] = &[
        ("no scopes", None),
        ("one scope", Some(vec!["read"])),
        (
            "several scopes",
            Some(vec!["read", "write", "offline_access"]),
        ),
    ];

    for (name, scopes) in cases {
        let mut request = json!({
            "credentialProviderArn": workload_provider(),
            "grantType": CLIENT_CREDENTIALS,
        });
        if let Some(scopes) = scopes {
            request
                .as_object_mut()
                .expect("the request body is a JSON object")
                .insert("scopes".to_string(), json!(scopes));
        }

        let first = broker.get_token(&request).await;
        assert_eq!(
            first.status, 200,
            "case {name:?}: the first token request must answer 200, got {first:?}"
        );
        let token = first.text("accessToken");
        assert!(
            !token.is_empty(),
            "case {name:?}: the first token request must vend a token, got {first:?}"
        );
        assert!(
            !first.has("sessionStatus"),
            "case {name:?}: a grant with no consent session has no session status, got {first:?}"
        );
        let expires_at = first
            .expires_at()
            .unwrap_or_else(|| panic!("case {name:?}: the token must carry an expiry: {first:?}"));
        assert!(
            expires_at > epoch_seconds(SystemTime::now()),
            "case {name:?}: the token expiry must be in the future, got {expires_at}"
        );

        let second = broker.get_token(&request).await;
        assert_eq!(
            second.text("accessToken"),
            token,
            "case {name:?}: a call made while the cached token is valid must return that \
             token, got {second:?}"
        );
        assert_eq!(
            second.expires_at(),
            Some(expires_at),
            "case {name:?}: the cached token keeps its own expiry, got {second:?}"
        );

        let mut forced = request.clone();
        forced
            .as_object_mut()
            .expect("the request body is a JSON object")
            .insert("forceAuthentication".to_string(), json!(true));
        let fresh = broker.get_token(&forced).await;
        assert_eq!(
            fresh.status, 200,
            "case {name:?}: a forced request must answer 200, got {fresh:?}"
        );
        let fresh_token = fresh.text("accessToken");
        assert_ne!(
            fresh_token, token,
            "case {name:?}: forceAuthentication must bypass the cache and obtain a new token, \
             got {fresh:?}"
        );

        // The fresh token REPLACED the cached one: the next ordinary call returns it.
        let after = broker.get_token(&request).await;
        assert_eq!(
            after.text("accessToken"),
            fresh_token,
            "case {name:?}: the forced token must become the cached one, got {after:?}"
        );
    }
}

/// RULE: the token a call vends is COMPUTED from the request and from stored state, not a
/// canned value: it is a JOSE value whose claims name the provider it was obtained from, the
/// grant it was obtained with, the scopes it was obtained for and the window it was issued
/// for — the same window the response reports.
#[tokio::test]
async fn a_vended_token_carries_claims_computed_from_the_request_and_state() {
    let broker = Broker::new();

    // The consent grant's token, obtained by binding a session.
    let started = broker
        .start_session(&json!({
            "credentialProviderArn": consent_provider(),
            "sessionBindingUrl": "https://example.com/cb",
            "scopes": ["openid", "profile"],
        }))
        .await;
    let session_uri = started.text("sessionUri");
    assert_eq!(
        broker.complete_binding(&session_uri).await.status,
        200,
        "the set-up binding must answer 200"
    );

    struct Case {
        name: &'static str,
        provider: String,
        grant: &'static str,
        scopes: Vec<&'static str>,
        subject: String,
        request: serde_json::Value,
    }
    let cases = vec![
        Case {
            name: "a token an end user granted consent for",
            provider: consent_provider(),
            grant: AUTHORIZATION_CODE,
            scopes: vec!["openid", "profile"],
            subject: session_uri.clone(),
            request: json!({
                "credentialProviderArn": consent_provider(),
                "grantType": AUTHORIZATION_CODE,
                "sessionUri": session_uri,
            }),
        },
        Case {
            name: "a token representing the workload itself",
            provider: workload_provider(),
            grant: CLIENT_CREDENTIALS,
            scopes: vec!["read", "write"],
            subject: workload_provider(),
            request: json!({
                "credentialProviderArn": workload_provider(),
                "grantType": CLIENT_CREDENTIALS,
                "scopes": ["read", "write"],
            }),
        },
        Case {
            name: "a token exchanged for another audience",
            provider: workload_provider(),
            grant: TOKEN_EXCHANGE,
            scopes: Vec::new(),
            subject: workload_provider(),
            request: json!({
                "credentialProviderArn": workload_provider(),
                "grantType": TOKEN_EXCHANGE,
            }),
        },
    ];

    for case in cases {
        let name = case.name;
        let answered = broker.get_token(&case.request).await;
        assert_eq!(
            answered.status, 200,
            "case {name:?}: the token request must answer 200, got {answered:?}"
        );
        let token = answered.text("accessToken");
        let expires_at = answered
            .expires_at()
            .unwrap_or_else(|| panic!("case {name:?}: the token must carry an expiry"));

        // A compact JOSE value: three `.`-separated segments, the second of which is the
        // base64url-encoded claim set (RFC 7515 §3.1). The decoding is the workspace's one
        // base64url reader.
        let segments: Vec<&str> = token.split('.').collect();
        assert_eq!(
            segments.len(),
            3,
            "case {name:?}: the token must be a compact JOSE value, got {token:?}"
        );
        let decoded = service_common::jwt::decode_base64url(segments[1])
            .unwrap_or_else(|| panic!("case {name:?}: the claim set must be base64url"));
        let claims: Value = serde_json::from_slice(&decoded)
            .unwrap_or_else(|error| panic!("case {name:?}: the claim set must be JSON: {error}"));

        assert_eq!(
            claims["iss"].as_str().unwrap_or_default(),
            case.provider,
            "case {name:?}: the token must name the provider it was obtained from, got {claims}"
        );
        assert_eq!(
            claims["sub"].as_str().unwrap_or_default(),
            case.subject,
            "case {name:?}: the token must name whom it represents, got {claims}"
        );
        assert_eq!(
            claims["grant_type"].as_str().unwrap_or_default(),
            case.grant,
            "case {name:?}: the token must name the grant it was obtained with, got {claims}"
        );
        let mut claimed_scopes: Vec<String> = claims["scope"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        claimed_scopes.sort();
        let mut expected_scopes: Vec<String> =
            case.scopes.iter().map(|scope| (*scope).to_string()).collect();
        expected_scopes.sort();
        assert_eq!(
            claimed_scopes, expected_scopes,
            "case {name:?}: the token must carry the scopes it was obtained for, got {claims}"
        );
        assert_eq!(
            claims["exp"].as_i64().unwrap_or_default(),
            expires_at,
            "case {name:?}: the token's own expiry must be the one reported, got {claims}"
        );
        assert!(
            claims["iat"].as_i64().unwrap_or_default() <= expires_at,
            "case {name:?}: the token cannot expire before it was issued, got {claims}"
        );
    }
}

/// RULE: a token is held under the provider, the grant and the scopes it was obtained for, so
/// a request differing in any of those gets its own token — while the same scopes listed in a
/// different order are the same request and therefore the same token.
#[tokio::test]
async fn tokens_are_held_per_provider_grant_and_scope_set() {
    let broker = Broker::new();
    let base = json!({
        "credentialProviderArn": workload_provider(),
        "grantType": CLIENT_CREDENTIALS,
        "scopes": ["read", "write"],
    });
    let baseline = broker.get_token(&base).await;
    assert_eq!(
        baseline.status, 200,
        "the baseline token request must answer 200, got {baseline:?}"
    );
    let baseline_token = baseline.text("accessToken");

    // The same request, scopes reordered: one cache entry, one token.
    let reordered = broker
        .get_token(&json!({
            "credentialProviderArn": workload_provider(),
            "grantType": CLIENT_CREDENTIALS,
            "scopes": ["write", "read"],
        }))
        .await;
    assert_eq!(
        reordered.text("accessToken"),
        baseline_token,
        "the order scopes are listed in must not make a second token, got {reordered:?}"
    );

    // Each of these differs from the baseline in exactly one of the key's parts.
    let cases = vec![
        (
            "a different scope set",
            json!({
                "credentialProviderArn": workload_provider(),
                "grantType": CLIENT_CREDENTIALS,
                "scopes": ["read"],
            }),
        ),
        (
            "no scopes at all",
            json!({
                "credentialProviderArn": workload_provider(),
                "grantType": CLIENT_CREDENTIALS,
            }),
        ),
        (
            "a different audience",
            json!({
                "credentialProviderArn": workload_provider(),
                "grantType": CLIENT_CREDENTIALS,
                "scopes": ["read", "write"],
                "audiences": ["https://aud.example.com"],
            }),
        ),
        (
            "a different resource indicator",
            json!({
                "credentialProviderArn": workload_provider(),
                "grantType": CLIENT_CREDENTIALS,
                "scopes": ["read", "write"],
                "resources": ["https://api.example.com"],
            }),
        ),
        (
            "a different grant",
            json!({
                "credentialProviderArn": workload_provider(),
                "grantType": TOKEN_EXCHANGE,
                "scopes": ["read", "write"],
            }),
        ),
        (
            "a different provider",
            json!({
                "credentialProviderArn": consent_provider(),
                "grantType": CLIENT_CREDENTIALS,
                "scopes": ["read", "write"],
            }),
        ),
    ];

    let mut seen = vec![baseline_token.clone()];
    for (name, request) in cases {
        let answered = broker.get_token(&request).await;
        assert_eq!(
            answered.status, 200,
            "case {name:?}: the token request must answer 200, got {answered:?}"
        );
        let token = answered.text("accessToken");
        assert!(
            !seen.contains(&token),
            "case {name:?}: a request differing in the cache key must get its own token, got \
             {token:?} which was already vended"
        );
        // And it is itself cached: asking again returns it.
        let again = broker.get_token(&request).await;
        assert_eq!(
            again.text("accessToken"),
            token,
            "case {name:?}: the token obtained must itself be held, got {again:?}"
        );
        seen.push(token);
    }
}

/// RULE: a token an end user's consent granted belongs to THAT consent session: two completed
/// sessions of the same provider asking for the same scopes vend different tokens, each the
/// one its own binding obtained, and `forceAuthentication` refreshes only the session named.
#[tokio::test]
async fn a_consent_token_belongs_to_the_session_whose_consent_granted_it() {
    let broker = Broker::new();
    let provider = consent_provider();
    let start = json!({
        "credentialProviderArn": provider,
        "sessionBindingUrl": "https://example.com/cb",
        "scopes": ["openid", "profile"],
    });

    // Two sessions, same provider, same scopes — so nothing but the session itself tells the
    // two tokens apart. Both are started BEFORE either is bound, since a start made while a
    // valid token is held returns that token instead of beginning a session.
    let mut sessions: Vec<String> = Vec::new();
    for round in 0..2_u32 {
        let started = broker.start_session(&start).await;
        assert_eq!(
            started.status, 200,
            "round {round}: StartOAuthSession must answer 200, got {started:?}"
        );
        sessions.push(started.text("sessionUri"));
    }

    let mut tokens: Vec<(String, String)> = Vec::new();
    for (round, session_uri) in sessions.into_iter().enumerate() {
        let bound = broker.complete_binding(&session_uri).await;
        assert_eq!(
            bound.status, 200,
            "round {round}: the binding must answer 200, got {bound:?}"
        );
        let vended = broker
            .get_token(&json!({
                "credentialProviderArn": provider,
                "grantType": AUTHORIZATION_CODE,
                "sessionUri": session_uri,
            }))
            .await;
        assert_eq!(
            vended.text("sessionStatus"),
            "COMPLETED",
            "round {round}: a bound session must report COMPLETED, got {vended:?}"
        );
        let token = vended.text("accessToken");
        assert!(
            !token.is_empty(),
            "round {round}: a bound session must vend a token, got {vended:?}"
        );
        tokens.push((session_uri, token));
    }

    assert_ne!(
        tokens[0].1, tokens[1].1,
        "two consent sessions must not share one token, got {tokens:?}"
    );

    // Asking again for each returns that session's own token, unchanged.
    for (session_uri, token) in &tokens {
        let again = broker
            .get_token(&json!({
                "credentialProviderArn": provider,
                "grantType": AUTHORIZATION_CODE,
                "sessionUri": session_uri,
            }))
            .await;
        assert_eq!(
            &again.text("accessToken"),
            token,
            "the session {session_uri:?} must keep vending its own token, got {again:?}"
        );
    }

    // A forced request refreshes only the session it names.
    let refreshed = broker
        .get_token(&json!({
            "credentialProviderArn": provider,
            "grantType": AUTHORIZATION_CODE,
            "sessionUri": tokens[0].0,
            "forceAuthentication": true,
        }))
        .await;
    let fresh = refreshed.text("accessToken");
    assert_ne!(
        fresh, tokens[0].1,
        "forceAuthentication must obtain a new token for the session, got {refreshed:?}"
    );
    let other = broker
        .get_token(&json!({
            "credentialProviderArn": provider,
            "grantType": AUTHORIZATION_CODE,
            "sessionUri": tokens[1].0,
        }))
        .await;
    assert_eq!(
        other.text("accessToken"),
        tokens[1].1,
        "refreshing one session must leave the other's token alone, got {other:?}"
    );
    let after = broker
        .get_token(&json!({
            "credentialProviderArn": provider,
            "grantType": AUTHORIZATION_CODE,
            "sessionUri": tokens[0].0,
        }))
        .await;
    assert_eq!(
        after.text("accessToken"),
        fresh,
        "the refreshed token must be the one the session now holds, got {after:?}"
    );
}

/// RULE: "when a valid token is already available, this returns it directly and no consent is
/// needed" — `StartOAuthSession` reports the held token as a COMPLETED session and starts
/// none; a request for scopes nothing is held for still starts one.
#[tokio::test]
async fn start_returns_a_held_token_instead_of_starting_a_session() {
    let broker = Broker::new();
    let provider = consent_provider();
    let start_request = json!({
        "credentialProviderArn": provider,
        "sessionBindingUrl": "https://example.com/cb",
        "scopes": ["openid", "profile"],
    });

    // Nothing is held yet, so consent is required.
    let started = broker.start_session(&start_request).await;
    assert_eq!(
        started.status, 200,
        "the first start must answer 200, got {started:?}"
    );
    let session_uri = started.text("sessionUri");
    assert_eq!(
        started.text("sessionStatus"),
        "IN_PROGRESS",
        "with nothing held, consent is required, got {started:?}"
    );

    let bound = broker.complete_binding(&session_uri).await;
    assert_eq!(
        bound.status, 200,
        "the binding must answer 200, got {bound:?}"
    );
    let held = broker
        .get_token(&json!({
            "credentialProviderArn": provider,
            "grantType": AUTHORIZATION_CODE,
            "sessionUri": session_uri,
        }))
        .await;
    let token = held.text("accessToken");
    assert!(!token.is_empty(), "the bound session must vend a token");
    let expires_at = held.expires_at().expect("the token must carry an expiry");
    let sessions_before = broker.state().lock().session_count();

    // A token for those scopes is now available, so the same start returns it and starts
    // nothing.
    let shortcut = broker.start_session(&start_request).await;
    assert_eq!(
        shortcut.status, 200,
        "the second start must answer 200, got {shortcut:?}"
    );
    assert_eq!(
        shortcut.text("accessToken"),
        token,
        "a valid held token must be returned directly, got {shortcut:?}"
    );
    assert_eq!(
        shortcut.expires_at(),
        Some(expires_at),
        "the returned token keeps its own expiry, got {shortcut:?}"
    );
    assert_eq!(
        shortcut.text("sessionStatus"),
        "COMPLETED",
        "a start that needed no consent reports COMPLETED, got {shortcut:?}"
    );
    assert!(
        !shortcut.has("sessionUri") && !shortcut.has("authorizationUrl"),
        "a start that needed no consent reports neither a session handle nor a consent URL, \
         got {shortcut:?}"
    );
    assert_eq!(
        broker.state().lock().session_count(),
        sessions_before,
        "a start served from the held token must record no new session"
    );

    // Different scopes are a different token, so consent is required again.
    let other_scopes = broker
        .start_session(&json!({
            "credentialProviderArn": provider,
            "sessionBindingUrl": "https://example.com/cb",
            "scopes": ["openid", "email"],
        }))
        .await;
    assert_eq!(
        other_scopes.text("sessionStatus"),
        "IN_PROGRESS",
        "scopes no token is held for still require consent, got {other_scopes:?}"
    );
    assert!(
        other_scopes.has("sessionUri"),
        "a start that requires consent reports a session handle, got {other_scopes:?}"
    );
}

/// RULE: a `grantType` the model does not declare is not a grant at all: it is refused with
/// the modelled `ValidationException` and nothing is held for it.
#[tokio::test]
async fn a_grant_type_outside_the_modelled_value_set_is_refused() {
    let broker = Broker::new();
    let cases: &[(&str, &str)] = &[
        ("a value no enum member carries", "NOT_A_GRANT"),
        ("a modelled value in the wrong case", "client_credentials"),
        ("an empty value", ""),
    ];

    for (name, grant_type) in cases {
        let refused = broker
            .get_token(&json!({
                "credentialProviderArn": workload_provider(),
                "grantType": grant_type,
            }))
            .await;
        assert_eq!(
            refused.status, 400,
            "case {name:?}: must be refused with 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {name:?}: must be a ValidationException, got {refused:?}"
        );
        assert!(
            refused.text("message").contains(grant_type) || grant_type.is_empty(),
            "case {name:?}: the refusal must name the value it rejected, got {refused:?}"
        );
    }
    assert_eq!(
        broker.state().lock().cached_token_count(),
        0,
        "a refused request must hold no token"
    );
}

/// RULE: a grant the provider does not allow is refused with the modelled
/// `ValidationException` and `GRANT_TYPE_NOT_ALLOWED`, and a session-binding URL the provider
/// does not allow with `SESSION_BINDING_URL_NOT_ALLOWED`. Nothing is recorded for either.
#[tokio::test]
async fn a_grant_or_binding_url_the_provider_disallows_is_refused() {
    let broker = Broker::new();
    let sessions_before = broker.state().lock().session_count();
    let tokens_before = broker.state().lock().cached_token_count();

    struct Case {
        name: &'static str,
        path: &'static str,
        request: serde_json::Value,
        reason: &'static str,
    }
    let cases = vec![
        Case {
            name: "the consent grant on a provider that allows only workload grants",
            path: "/oauth2/token",
            request: json!({
                "credentialProviderArn": workload_provider(),
                "grantType": AUTHORIZATION_CODE,
                "sessionUri": "urn:ietf:params:oauth:request_uri:whatever",
            }),
            reason: "GRANT_TYPE_NOT_ALLOWED",
        },
        Case {
            name: "a workload grant on a provider that allows only the consent grant",
            path: "/oauth2/token",
            request: json!({
                "credentialProviderArn": restricted_provider(),
                "grantType": CLIENT_CREDENTIALS,
            }),
            reason: "GRANT_TYPE_NOT_ALLOWED",
        },
        Case {
            name: "a token exchange on a provider that allows only the consent grant",
            path: "/oauth2/token",
            request: json!({
                "credentialProviderArn": restricted_provider(),
                "grantType": TOKEN_EXCHANGE,
            }),
            reason: "GRANT_TYPE_NOT_ALLOWED",
        },
        Case {
            name: "any grant on an API key provider, which allows none",
            path: "/oauth2/token",
            request: json!({
                "credentialProviderArn": short_key_provider(),
                "grantType": CLIENT_CREDENTIALS,
            }),
            reason: "GRANT_TYPE_NOT_ALLOWED",
        },
        Case {
            name: "starting consent on a provider that allows no consent grant",
            path: "/StartOAuthSession",
            request: json!({
                "credentialProviderArn": workload_provider(),
                "sessionBindingUrl": "https://example.com/cb",
            }),
            reason: "GRANT_TYPE_NOT_ALLOWED",
        },
        Case {
            name: "a binding URL the provider does not allow",
            path: "/StartOAuthSession",
            request: json!({
                "credentialProviderArn": restricted_provider(),
                "sessionBindingUrl": "https://attacker.example.com/return",
            }),
            reason: "SESSION_BINDING_URL_NOT_ALLOWED",
        },
        Case {
            name: "the consent grant with no session named",
            path: "/oauth2/token",
            request: json!({
                "credentialProviderArn": consent_provider(),
                "grantType": AUTHORIZATION_CODE,
            }),
            reason: "MISSING_REQUIRED_FIELD",
        },
    ];

    for case in cases {
        let name = case.name;
        let refused = broker.post(case.path, &case.request).await;
        assert_eq!(
            refused.status, 400,
            "case {name:?}: must be refused with 400, got {refused:?}"
        );
        assert_eq!(
            refused.error_code(),
            "ValidationException",
            "case {name:?}: must be a ValidationException, got {refused:?}"
        );
        assert_eq!(
            refused.text("reason"),
            case.reason,
            "case {name:?}: the refusal's reason must be {:?}, got {refused:?}",
            case.reason
        );
        assert!(
            !refused.text("message").is_empty(),
            "case {name:?}: the refusal must say what was wrong, got {refused:?}"
        );
    }

    assert_eq!(
        broker.state().lock().session_count(),
        sessions_before,
        "a refused request must record no session"
    );
    assert_eq!(
        broker.state().lock().cached_token_count(),
        tokens_before,
        "a refused request must hold no token"
    );
}
