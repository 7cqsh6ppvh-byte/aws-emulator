// SPDX-License-Identifier: CC0-1.0

//! The ONE envelope this service answers a continuation token it did not issue with,
//! read across every paginated operation it serves.
//!
//! A child suite of `brand_profile_refusal_bodies`, which owns the wire harness; this
//! file owns the reading of the pagination-token gate's envelope. Declared by its
//! parent, because this crate's one test target declares the suites directly under
//! `tests/all/`.
//!
//! The rule under test, over a SET of inputs rather than one recorded request: a
//! `nextToken` that satisfies the member's own modelled constraints
//! (`@length(1..2048)`, `^.+$`) but names no page THIS operation handed out is refused
//! with `400` `ValidationException` whose `message` is this refusal class's one fixed
//! sentence — it echoes nothing of the token, which is opaque — and which names NO
//! member at fault, so no `fieldList` accompanies it: nothing about the member the
//! token arrived on is wrong, the resume point it encodes is. One refusal class, one
//! body: it belongs to the pagination of this service rather than to one operation, so
//! every paginated operation answers it identically.
//!
//! The rows differ in the operation refusing (every paginated one), in where the list
//! is rooted (the whole account, one brand profile), and in the way the value misses a
//! token of this operation: a plain word, the shortest and the longest value the member
//! admits, a decodable encoding carrying no marker of this service's tokens, and — the
//! case no form check can catch — a token another paginated operation of this same
//! service really did issue. Past the gate the pagination still works: the token an
//! operation issues itself resumes that operation.
//!
//! The `brand_profile_default_attributes` suite reads the same gate for the attribute
//! list alone, and only as far as its status and error class; the envelope — the
//! sentence, and the absence of any member at fault — is read here, where every
//! paginated operation answers it.

use serde_json::json;

use service_com_amazonaws_endusermessaging_endusermessaging::state::INVALID_PAGE_TOKEN;

use super::{Emulator, Reply};

/// Every paginated operation of this service, by the `nextToken` query parameter each
/// reads its resume point from, with the path it is reached at: the two lists rooted at
/// one brand profile take the profile's identifier in the path, the other three are
/// rooted at the account.
///
/// Source: the model's `@paginated` operations
/// (`smithy_query(query="digest")` — `ListBrandProfiles`,
/// `ListBrandProfileAttributes`, `ListRegistrationsFromBrandProfile`,
/// `ListNotifyCodeConfigurations`, `ListJobs`), each with the `http` `uri` the same
/// query gives it.
fn paginated_operations(brand_profile_id: &str) -> Vec<(&'static str, String)> {
    vec![
        ("ListBrandProfiles", "/v1/brand-profiles".to_string()),
        (
            "ListBrandProfileAttributes",
            format!("/v1/brand-profiles/{brand_profile_id}/attributes"),
        ),
        (
            "ListRegistrationsFromBrandProfile",
            format!("/v1/brand-profiles/{brand_profile_id}/registrations"),
        ),
        (
            "ListNotifyCodeConfigurations",
            "/v1/notify-code-configurations".to_string(),
        ),
        ("ListJobs", "/v1/jobs".to_string()),
    ]
}

/// Values a `NextToken` member accepts — each is within `@length(1..2048)` and matches
/// `^.+$` — that are no continuation token this service issued.
///
/// The rows span the ways a value misses one: a human-written word, the shortest and
/// the longest value the member admits, an encoding this service's own tokens use
/// (hex) that carries no marker of them, and one that is not even that encoding.
fn tokens_the_service_never_issued() -> Vec<(&'static str, String)> {
    vec![
        ("a plain word", "forged-token".to_string()),
        ("one character, the member's minimum", "x".to_string()),
        ("the member's maximum length", "z".repeat(2048)),
        // Hex of "not-a-marker": decodable the way this service decodes a token of its
        // own, and carrying none of the markers it issues them under.
        (
            "hex carrying no marker of this service",
            "6e6f742d612d6d61726b6572".to_string(),
        ),
        ("hex of an odd length", "abc".to_string()),
        ("a token of another encoding", "eyJwYWdlIjoyfQ".to_string()),
    ]
}

/// The gate's one envelope, asserted on one answer.
fn assert_refused_as_an_unissued_token(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case}: expected 400, got {} / {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error.as_deref(),
        Some("ValidationException"),
        "case {case}: unexpected error code, got {:?}",
        reply.error
    );
    assert_eq!(
        reply.string("message"),
        INVALID_PAGE_TOKEN,
        "case {case}: expected message {INVALID_PAGE_TOKEN:?}, got {:?}",
        reply.body
    );
    assert!(
        reply.body["fieldList"].is_null(),
        "case {case}: an unissued token names no member at fault, \
         got fieldList {:?} in {:?}",
        reply.body["fieldList"],
        reply.body
    );
}

/// One brand profile to root the per-profile lists at, and the emulator holding it.
async fn emulator_with_a_profile(name: &str) -> (Emulator, String) {
    let em = Emulator::new();
    let created = em.create(json!({ "brandProfileName": name })).await;
    assert_eq!(
        created.status, 200,
        "the create must be served, got {} / {:?}",
        created.status, created.body
    );
    let id = created.string("brandProfileId");
    (em, id)
}

#[tokio::test]
async fn an_unissued_pagination_token_is_refused_with_one_body_by_every_paginated_operation() {
    let (em, id) = emulator_with_a_profile("unissued-token-gate").await;

    for (operation, path) in paginated_operations(&id) {
        for (token_class, token) in tokens_the_service_never_issued() {
            let case = format!("{operation} nextToken={token_class} (len {})", token.len());
            let reply = em
                .call("GET", &format!("{path}?nextToken={token}"), None)
                .await;
            assert_refused_as_an_unissued_token(&case, &reply);
        }
    }
}

#[tokio::test]
async fn a_token_another_paginated_operation_issued_is_refused_the_same_way() {
    let (em, id) = emulator_with_a_profile("cross-operation-token-gate").await;
    // A second profile, so the account-rooted list has a page to continue from.
    let second = em
        .create(json!({ "brandProfileName": "cross-operation-token-gate-2" }))
        .await;
    assert_eq!(
        second.status, 200,
        "the second create must be served, got {} / {:?}",
        second.status, second.body
    );

    // One real token per issuing operation, each read off that operation's own first
    // page: a value with the right form AND this service's own encoding, which only
    // the operation that issued it names a page of.
    let issuers = [
        ("ListBrandProfiles", "/v1/brand-profiles".to_string()),
        (
            "ListBrandProfileAttributes",
            format!("/v1/brand-profiles/{id}/attributes"),
        ),
    ];

    for (issuer, issuer_path) in issuers {
        let first_page = em
            .call("GET", &format!("{issuer_path}?maxResults=1"), None)
            .await;
        assert_eq!(
            first_page.status, 200,
            "case {issuer}: the first page must be served, got {} / {:?}",
            first_page.status, first_page.body
        );
        let token = first_page.string("nextToken");

        for (operation, path) in paginated_operations(&id) {
            if operation == issuer {
                continue;
            }
            let case = format!("{operation} resuming a token {issuer} issued");
            let reply = em
                .call("GET", &format!("{path}?nextToken={token}"), None)
                .await;
            assert_refused_as_an_unissued_token(&case, &reply);
        }
    }
}

#[tokio::test]
async fn the_token_an_operation_issues_resumes_that_operation() {
    let (em, id) = emulator_with_a_profile("issued-token-resumes").await;
    let second = em
        .create(json!({ "brandProfileName": "issued-token-resumes-2" }))
        .await;
    assert_eq!(
        second.status, 200,
        "the second create must be served, got {} / {:?}",
        second.status, second.body
    );

    // The gate refuses only what this service did not issue, so each operation's own
    // token still walks its pages: the account-rooted list of profiles, and one
    // profile's own attributes.
    let rows = [
        ("ListBrandProfiles", "/v1/brand-profiles".to_string(), "brandProfiles"),
        (
            "ListBrandProfileAttributes",
            format!("/v1/brand-profiles/{id}/attributes"),
            "brandProfileAttributes",
        ),
    ];

    for (operation, path, items) in rows {
        let first_page = em.call("GET", &format!("{path}?maxResults=1"), None).await;
        assert_eq!(
            first_page.status, 200,
            "case {operation}: the first page must be served, got {} / {:?}",
            first_page.status, first_page.body
        );
        let first_items = first_page.body[items]
            .as_array()
            .unwrap_or_else(|| panic!("case {operation}: {items} is not a list in {:?}", first_page.body))
            .clone();
        assert_eq!(
            first_items.len(),
            1,
            "case {operation}: maxResults=1 pages one item, got {:?}",
            first_page.body
        );
        let token = first_page.string("nextToken");

        let next_page = em
            .call("GET", &format!("{path}?maxResults=1&nextToken={token}"), None)
            .await;
        assert_eq!(
            next_page.status, 200,
            "case {operation}: its own token resumes it, got {} / {:?}",
            next_page.status, next_page.body
        );
        let next_items = next_page.body[items]
            .as_array()
            .unwrap_or_else(|| panic!("case {operation}: {items} is not a list in {:?}", next_page.body))
            .clone();
        assert_eq!(
            next_items.len(),
            1,
            "case {operation}: the resumed page carries one item, got {:?}",
            next_page.body
        );
        assert_ne!(
            next_items[0], first_items[0],
            "case {operation}: a token resumes strictly after the item that produced it, \
             got {:?} twice",
            first_items[0]
        );
    }
}
