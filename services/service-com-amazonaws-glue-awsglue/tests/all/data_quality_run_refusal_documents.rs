// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH MEMBERS each answer of the data quality RUN lookup surface
//! carries, over every implemented operation that addresses one of this service's data
//! quality runs by id.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is the document a client parses and not a direct call into a handler.
//!
//! The rule under test: an operation's answer carries exactly the members the service words
//! for it, so two answers of the same class are not interchangeable across operations. For an
//! id outside the grammar this service mints a data quality run id in
//! ([`DATA_QUALITY_RUN_ID_PREFIX`]) the BATCH read of ruleset evaluation runs refuses with the
//! error class alone — `InvalidInputException`, HTTP 400, and no detail message member in any
//! casing — where each operation that addresses ONE run states the grammar in its `Message`;
//! and an id OF that grammar is no refusal of the batch at all but an absence it REPORTS in
//! `RunsNotFound`, which the single-run operations report instead as
//! `EntityNotFoundException` naming the account and the id the request sent.
//!
//! This is the document a caller branches on: a batch rejection that carried the single-run
//! read's wording would claim to diagnose WHICH element of a `RunIds` list was bad, a
//! per-element diagnosis this operation does not word.
//!
//! The sibling suite [`crate::data_quality_run_id_grammar`] pins the CLASS and the status of
//! each of those answers and the partitioning behind them; this one pins the member set of
//! the body, element for element.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::DATA_QUALITY_RUN_ID_PREFIX;

use crate::wire::{
    call, call_text, emulator, error_code, error_message, ok, string_list, ACCOUNT_ID,
};

/// The published ceiling on one `RunId`: `HashString`, `length 1..255`
/// (`smithy_query(query="shape",shape="DataQualityRulesetEvaluationRunIdList")`, whose member
/// targets it, and `GetDataQualityRulesetEvaluationRunRequest$RunId`).
const MAX_RUN_ID_LENGTH: usize = 255;

/// How wide the token of a minted run id is: 32 lowercase hexadecimal characters.
const MINTED_TOKEN_WIDTH: usize = 32;

/// The sentence the operations that address a SINGLE run state when the id they were handed is
/// no data quality run id at all. RECORDED wording; it quotes the one prefix every minted id
/// carries.
const STATED_GRAMMAR: &str = "Invalid RunId: must start with 'dqrun-'";

/// The operations that address ONE data quality run by id, over both kinds of run.
const SINGLE_RUN_OPERATIONS: &[&str] = &[
    "GetDataQualityRuleRecommendationRun",
    "CancelDataQualityRuleRecommendationRun",
    "GetDataQualityRulesetEvaluationRun",
    "CancelDataQualityRulesetEvaluationRun",
];

/// The members a response document carries, in a stable order — the whole member set, so an
/// extra member is a failure and not something an assertion on one member can miss.
fn document_members(body: &Value) -> Vec<String> {
    let mut members: Vec<String> = body
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    members.sort();
    members
}

/// The ids every table below rejects: one row per way a value departs from the minted grammar,
/// all of them inside `HashString`'s own `@pattern` and `length`, so what each row exercises is
/// the GRAMMAR refusal and not the member's constraint clause.
fn ids_outside_the_grammar() -> Vec<(&'static str, String)> {
    let token = "0123456789abcdef0123456789abcdef";
    assert_eq!(token.len(), MINTED_TOKEN_WIDTH, "a token of the minted width");
    vec![
        (
            "the grammar of another id family",
            format!("jr_{token}"),
        ),
        (
            "the prefix uppercased",
            format!("{}{token}", DATA_QUALITY_RUN_ID_PREFIX.to_uppercase()),
        ),
        (
            "the prefix without its separator",
            format!("dqrun{token}"),
        ),
        (
            "the prefix behind a leading space",
            format!(" {DATA_QUALITY_RUN_ID_PREFIX}{token}"),
        ),
        ("a bare token with no prefix", token.to_string()),
        ("a single character", "x".to_string()),
        (
            "a value at the published length ceiling",
            "9".repeat(MAX_RUN_ID_LENGTH),
        ),
    ]
}

/// A well-formed address of a run nothing minted: the grammar's prefix and `length` further
/// characters of its token.
fn well_formed_id(length: usize) -> String {
    format!("{DATA_QUALITY_RUN_ID_PREFIX}{}", "a".repeat(length))
}

// ---------------------------------------------------------------------------
// The batch refusal document
// ---------------------------------------------------------------------------

/// The batch read's refusal of an id outside the grammar carries the error class ALONE: the
/// document's only member is the class discriminator, and the serialised body mentions no
/// message member in either casing — not the lowercase one a constraint refusal is carried in,
/// and not the `Message` its three single-run siblings state the grammar in.
///
/// The rows are the ways an id departs from the grammar, crossed with where the offending
/// element sits in the request's list and what it is sent beside, because the member set of
/// the refusal is the operation's own and cannot depend on either.
#[tokio::test]
async fn the_batch_refusal_carries_the_error_class_alone() {
    let router = emulator();
    let well_formed = well_formed_id(MINTED_TOKEN_WIDTH);

    for (case, run_id) in ids_outside_the_grammar() {
        let placements: Vec<(&str, Vec<String>)> = vec![
            ("alone", vec![run_id.clone()]),
            (
                "first of a list",
                vec![run_id.clone(), well_formed.clone()],
            ),
            ("last of a list", vec![well_formed.clone(), run_id.clone()]),
            ("repeated", vec![run_id.clone(), run_id.clone()]),
        ];

        for (placement, requested) in placements {
            let body = json!({ "RunIds": requested });
            let (status, parsed) =
                call(&router, "BatchGetDataQualityRulesetEvaluationRun", &body).await;
            assert_eq!(
                status, 400,
                "case {case}/{placement}: expected 400 for {requested:?}, got {status} with \
                 {parsed}"
            );
            assert!(
                error_code(&parsed).ends_with("InvalidInputException"),
                "case {case}/{placement}: expected InvalidInputException, got {} in {parsed}",
                error_code(&parsed)
            );
            assert_eq!(
                document_members(&parsed),
                vec!["__type".to_string()],
                "case {case}/{placement}: the batch refusal carries the class alone, got {parsed}"
            );

            // The SERIALISED document, because an omitted member and a member carried under
            // another casing parse to the same thing when only `Message` is read back.
            let (text_status, text) =
                call_text(&router, "BatchGetDataQualityRulesetEvaluationRun", &body).await;
            assert_eq!(
                text_status, 400,
                "case {case}/{placement}: the serialised answer is the same refusal, got {text}"
            );
            assert!(
                !text.to_lowercase().contains("message"),
                "case {case}/{placement}: the batch refusal words no message, got {text}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The single-run refusal document
// ---------------------------------------------------------------------------

/// Each operation that addresses ONE run states the grammar: its refusal of the very same ids
/// carries the class AND a `Message` of the recorded wording, and nothing else — so the two
/// refusal documents of one malformed id stay distinguishable per operation.
#[tokio::test]
async fn every_single_run_refusal_states_the_grammar_in_its_message() {
    let router = emulator();

    for operation in SINGLE_RUN_OPERATIONS {
        for (case, run_id) in ids_outside_the_grammar() {
            let (status, parsed) = call(&router, operation, &json!({ "RunId": &run_id })).await;
            assert_eq!(
                status, 400,
                "case {operation}/{case}: expected 400 for {run_id:?}, got {status} with {parsed}"
            );
            assert!(
                error_code(&parsed).ends_with("InvalidInputException"),
                "case {operation}/{case}: expected InvalidInputException, got {} in {parsed}",
                error_code(&parsed)
            );
            assert_eq!(
                error_message(&parsed),
                STATED_GRAMMAR,
                "case {operation}/{case}: expected the stated grammar, got {:?}",
                error_message(&parsed)
            );
            assert_eq!(
                document_members(&parsed),
                vec!["Message".to_string(), "__type".to_string()],
                "case {operation}/{case}: the refusal carries the class and its wording, got \
                 {parsed}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// An id OF the grammar: an absence, not a malformed request
// ---------------------------------------------------------------------------

/// An id OF the grammar that addresses no run is answered as an ABSENCE, and the two surfaces
/// word that absence their own way: the batch answers 200 reporting the id in `RunsNotFound`
/// with no error member at all, while each single-run operation answers 400
/// `EntityNotFoundException` naming the account and the id the request sent.
///
/// The rows are the length of the well-formed id — one character of token, the minted width,
/// and the published `length` ceiling of the member.
#[tokio::test]
async fn an_id_of_the_grammar_is_reported_as_an_absence() {
    let router = emulator();

    for width in [
        1,
        MINTED_TOKEN_WIDTH,
        MAX_RUN_ID_LENGTH - DATA_QUALITY_RUN_ID_PREFIX.len(),
    ] {
        let run_id = well_formed_id(width);
        assert!(
            run_id.len() <= MAX_RUN_ID_LENGTH,
            "case token of {width}: the id must stay inside the published ceiling, got {}",
            run_id.len()
        );

        let batched = ok(
            &router,
            "BatchGetDataQualityRulesetEvaluationRun",
            &json!({ "RunIds": [&run_id] }),
        )
        .await;
        assert_eq!(
            document_members(&batched),
            vec!["Runs".to_string(), "RunsNotFound".to_string()],
            "case token of {width}: the batch reports both lists and no error, got {batched}"
        );
        assert_eq!(
            string_list(&batched, "RunsNotFound"),
            vec![run_id.clone()],
            "case token of {width}: the batch reports the absence, got {batched}"
        );
        assert_eq!(
            batched["Runs"].as_array().map(Vec::len),
            Some(0),
            "case token of {width}: no run is stored under it, got {batched}"
        );

        for operation in SINGLE_RUN_OPERATIONS {
            let (status, parsed) = call(&router, operation, &json!({ "RunId": &run_id })).await;
            assert_eq!(
                status, 400,
                "case {operation}/token of {width}: a well-formed id nothing minted misses, got \
                 {status} with {parsed}"
            );
            assert!(
                error_code(&parsed).ends_with("EntityNotFoundException"),
                "case {operation}/token of {width}: a well-formed id must reach the lookup, got \
                 {} in {parsed}",
                error_code(&parsed)
            );
            assert_eq!(
                error_message(&parsed),
                format!("Cannot find Data Quality Run in account {ACCOUNT_ID} with id {run_id}"),
                "case {operation}/token of {width}: the miss must name the account and the id, \
                 got {:?}",
                error_message(&parsed)
            );
            assert_eq!(
                document_members(&parsed),
                vec!["Message".to_string(), "__type".to_string()],
                "case {operation}/token of {width}: the miss carries the class and its wording, \
                 got {parsed}"
            );
        }
    }
}
