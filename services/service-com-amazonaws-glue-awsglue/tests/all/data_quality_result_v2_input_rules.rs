// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what the Glue PUBLISHED data quality result surface REFUSES, and for
//! the form of the identifier it mints.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rules under test:
//!
//! * a publish validates its own input before it records anything, and every refusal of that
//!   input is the operation's modelled `InvalidInputException` (HTTP 400): the `ClientToken`
//!   one publish is keyed by is REQUIRED even though the model leaves the member optional, an
//!   execution window whose completion instant precedes its start instant describes a run that
//!   never happened, and a `DataQualitySecurityConfiguration` is RESOLVED against the security
//!   configurations this account holds;
//! * the `ClientToken` stands for ONE publish, so the same token carrying a different result is
//!   the modelled `IdempotentParameterMismatchException` and says so in AWS's own words;
//! * every data quality RESULT id this service mints carries the kind of record it names
//!   followed by that record's own token, exactly as a data quality run id carries `dqrun-`,
//!   and the BATCH read holds every element of `ResultIds` to that grammar — an element outside
//!   it addresses no result that could ever have been published, so it refuses the whole batch.
//!
//! The rows of each table differ along what the rule generalises over: which members the
//! publish carries, how the window is stated (both ends, one end, neither, equal ends), how a
//! named security configuration misses, and where in a batch a malformed element sits.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The fixed text every data quality RESULT id begins with, written out here rather than read
/// from the crate's own constant so this suite pins the grammar.
const RESULT_ID_PREFIX: &str = "dqresult-";

/// How many hexadecimal characters the token of a data quality identifier carries.
const RESULT_ID_TOKEN_WIDTH: usize = 32;

/// The sentence the publish states its `ClientToken` requirement with.
const CLIENT_TOKEN_REQUIRED: &str = "Invalid request: ClientToken is required";

/// The sentence the publish refuses an execution window that runs backwards with.
const WINDOW_OUT_OF_ORDER: &str =
    "Invalid request: ExecutionCompletedOn should be before ExecutionStartedOn";

/// The sentence the publish refuses a reused `ClientToken` carrying another result with.
const TOKEN_REUSED: &str = "ClientToken was reused with a different request body";

/// An instant inside the window the publishes below state: whole seconds since the epoch, a
/// fixed value, so nothing here depends on how fast the host runs.
const STARTED_ON: i64 = 1_735_689_600;

/// The smallest publish the model admits, under the evaluation context `context`.
fn smallest_publish(context: &str) -> Value {
    json!({
        "Dimensions": { "cluster": "cluster-1" },
        "EvaluationContext": context,
        "Score": 0.5,
        "RuleResults": [],
    })
}

/// `request` with `token` as its `ClientToken`.
fn with_token(request: &Value, token: &str) -> Value {
    let mut body = request.clone();
    body["ClientToken"] = json!(token);
    body
}

/// Publish `request` and answer the `ResultId` it minted.
async fn publish(router: &MultiServiceRouter, request: &Value) -> String {
    let published = ok(router, "PublishDataQualityResultV2", request).await;
    published
        .get("ResultId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the publish must answer a ResultId, got {published}"))
        .to_string()
}

/// The `ResultId`s `ListDataQualityResultsV2` reports, in the order it reported them.
async fn published_ids(router: &MultiServiceRouter) -> Vec<String> {
    let listed = ok(router, "ListDataQualityResultsV2", &json!({})).await;
    listed
        .get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a listing must report Results, got {listed}"))
        .iter()
        .map(|result| {
            result
                .get("ResultId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every listed result carries a ResultId, got {result}"))
                .to_string()
        })
        .collect()
}

/// Register a security configuration under `name`.
async fn given_security_configuration(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateSecurityConfiguration",
        &json!({
            "Name": name,
            // `S3EncryptionMode` `SSE-S3`, as the modelled enum spells it
            // (`smithy_query shape="S3Encryption"`).
            "EncryptionConfiguration": { "S3Encryption": [{ "S3EncryptionMode": "SSE-S3" }] },
        }),
    )
    .await;
}

/// Assert that `body` is the publish's own refusal of its input: HTTP 400, the modelled
/// `InvalidInputException`, and `message` as the service words that check.
fn assert_invalid_input(case: &str, status: u16, body: &Value, message: &str) {
    assert_eq!(
        status, 400,
        "case {case}: the input is refused with 400, got {status} with {body}"
    );
    assert!(
        error_code(body).ends_with("InvalidInputException"),
        "case {case}: expected InvalidInputException, got {}",
        error_code(body)
    );
    assert_eq!(
        error_message(body),
        message,
        "case {case}: unexpected wording"
    );
}

/// Whether `id` is one of this service's minted data quality result ids: the grammar every
/// result id carries over a token of [`RESULT_ID_TOKEN_WIDTH`] lowercase hexadecimal
/// characters.
fn is_minted_result_id(id: &str) -> bool {
    id.strip_prefix(RESULT_ID_PREFIX).is_some_and(|token| {
        token.chars().count() == RESULT_ID_TOKEN_WIDTH
            && token.chars().all(|digit| matches!(digit, '0'..='9' | 'a'..='f'))
    })
}

/// A publish that carries no `ClientToken` is refused, whatever else it carries, and records
/// nothing; the same request carrying one is recorded.
#[tokio::test]
async fn a_publish_without_a_client_token_is_refused_and_records_nothing() {
    let router = emulator();
    given_security_configuration(&router, "dq-token-config").await;

    // The rows differ along how much the publish carries: the smallest request the model
    // admits, one with rule results and an aggregate, one stating an execution window, and one
    // naming a ruleset and a security configuration.
    let cases: Vec<(&str, Value)> = vec![
        (
            "the smallest publish the model admits",
            smallest_publish("ctx-no-token-smallest"),
        ),
        (
            "rule results and the maps a publish may carry",
            json!({
                "Dimensions": { "cluster": "cluster-2", "application": "app-7" },
                "Tags": { "team": "data" },
                "Descriptors": { "database": "sales" },
                "EvaluationContext": "ctx-no-token-rules",
                "Score": 1.0,
                "RuleResults": [{ "Name": "Rule_1", "Result": "PASS" }],
            }),
        ),
        (
            "an execution window the publish states",
            json!({
                "Dimensions": { "workgroup": "wg-1" },
                "EvaluationContext": "ctx-no-token-window",
                "Score": 0.0,
                "RuleResults": [],
                "ExecutionStartedOn": STARTED_ON,
                "ExecutionCompletedOn": STARTED_ON + 300,
            }),
        ),
        (
            "a ruleset and a security configuration this account holds",
            json!({
                "Dimensions": { "project": "project-9" },
                "EvaluationContext": "ctx-no-token-named",
                "RulesetName": "orders-ruleset",
                "DataQualitySecurityConfiguration": "dq-token-config",
                "Score": 0.75,
                "RuleResults": [{ "Name": "Rule_1", "Result": "FAIL" }],
            }),
        ),
    ];

    for (case, request) in &cases {
        assert!(
            request.get("ClientToken").is_none(),
            "case {case:?}: the row must carry no ClientToken, got {request}"
        );
        let (status, parsed) = call(&router, "PublishDataQualityResultV2", request).await;
        assert_invalid_input(case, status, &parsed, CLIENT_TOKEN_REQUIRED);
        assert!(
            parsed.get("ResultId").is_none(),
            "case {case:?}: a refused publish mints no ResultId, got {parsed}"
        );
    }

    assert!(
        published_ids(&router).await.is_empty(),
        "no refused publish recorded a result"
    );

    // The same requests, each carrying a token, are recorded — so what was refused is the
    // missing member and nothing else about them.
    for (index, (case, request)) in cases.iter().enumerate() {
        let result_id = publish(&router, &with_token(request, &format!("tok-{index}"))).await;
        assert!(
            is_minted_result_id(&result_id),
            "case {case:?}: the publish must mint a data quality result id, got {result_id:?}"
        );
    }
    assert_eq!(
        published_ids(&router).await.len(),
        cases.len(),
        "each publish carrying a token recorded one result"
    );
}

/// An execution window is refused only when it runs BACKWARDS: the instant the run completed
/// precedes the instant it started.
#[tokio::test]
async fn an_execution_window_that_runs_backwards_is_refused() {
    let router = emulator();

    // (case, ExecutionStartedOn, ExecutionCompletedOn, whether the publish is recorded) — the
    // rows differ along how the window is stated and by how much the ends are apart.
    let cases: Vec<(&str, Option<i64>, Option<i64>, bool)> = vec![
        (
            "completed one second before started",
            Some(STARTED_ON),
            Some(STARTED_ON - 1),
            false,
        ),
        (
            "completed a day before started",
            Some(STARTED_ON),
            Some(STARTED_ON - 86_400),
            false,
        ),
        (
            "completed at the epoch, started later",
            Some(STARTED_ON),
            Some(0),
            false,
        ),
        (
            "completed at the same instant as started",
            Some(STARTED_ON),
            Some(STARTED_ON),
            true,
        ),
        (
            "completed one second after started",
            Some(STARTED_ON),
            Some(STARTED_ON + 1),
            true,
        ),
        (
            "completed well after started",
            Some(STARTED_ON),
            Some(STARTED_ON + 86_400),
            true,
        ),
        ("only the start of the window", Some(STARTED_ON), None, true),
        (
            "only the end of the window",
            None,
            Some(STARTED_ON - 86_400),
            true,
        ),
        ("neither end of the window", None, None, true),
    ];

    let mut recorded = 0usize;
    for (index, (case, started, completed, is_recorded)) in cases.iter().enumerate() {
        let mut request = with_token(
            &smallest_publish(&format!("ctx-window-{index}")),
            &format!("window-tok-{index}"),
        );
        if let Some(started) = started {
            request["ExecutionStartedOn"] = json!(started);
        }
        if let Some(completed) = completed {
            request["ExecutionCompletedOn"] = json!(completed);
        }

        let (status, parsed) = call(&router, "PublishDataQualityResultV2", &request).await;
        if *is_recorded {
            assert_eq!(
                status, 200,
                "case {case:?}: the window is in order, so the publish is recorded, got {status} \
                 with {parsed}"
            );
            recorded += 1;
            let result_id = parsed
                .get("ResultId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: the publish answers a ResultId"));
            // The window the publish stated is what the read reports back.
            let read = ok(
                &router,
                "GetDataQualityResultV2",
                &json!({ "ResultId": result_id }),
            )
            .await;
            for (member, instant) in [
                ("ExecutionStartedOn", started),
                ("ExecutionCompletedOn", completed),
            ] {
                assert_eq!(
                    read.get(member).and_then(Value::as_f64),
                    instant.map(|seconds| seconds as f64),
                    "case {case:?}: the read reports {member} as the publish stated it, got {read}"
                );
            }
        } else {
            assert_invalid_input(case, status, &parsed, WINDOW_OUT_OF_ORDER);
        }
    }

    assert_eq!(
        published_ids(&router).await.len(),
        recorded,
        "only the publishes whose window is in order recorded a result"
    );
}

/// A `DataQualitySecurityConfiguration` is resolved against the security configurations this
/// account holds: a name nothing was registered under refuses the publish and records nothing.
#[tokio::test]
async fn a_publish_resolves_the_security_configuration_it_names() {
    let router = emulator();
    for name in ["dq-sec-1", "another-dq-sec"] {
        given_security_configuration(&router, name).await;
    }
    // One registered configuration is DELETED, so a name that resolved once no longer does.
    given_security_configuration(&router, "dq-sec-deleted").await;
    ok(
        &router,
        "DeleteSecurityConfiguration",
        &json!({ "Name": "dq-sec-deleted" }),
    )
    .await;

    // (case, the name the publish states, whether this account holds it) — the rows differ along
    // how the name relates to what is registered.
    let cases: Vec<(&str, &str, bool)> = vec![
        ("a registered configuration", "dq-sec-1", true),
        ("another registered configuration", "another-dq-sec", true),
        ("a name nothing registered", "dq-sec-absent", false),
        ("a registered name recased", "DQ-SEC-1", false),
        ("a registered name with a suffix", "dq-sec-10", false),
        ("the name of a deleted configuration", "dq-sec-deleted", false),
    ];

    let mut resolved: Vec<String> = Vec::new();
    for (index, (case, named, is_held)) in cases.iter().enumerate() {
        let mut request = with_token(
            &smallest_publish(&format!("ctx-sec-{index}")),
            &format!("sec-tok-{index}"),
        );
        request["DataQualitySecurityConfiguration"] = json!(named);
        let (status, parsed) = call(&router, "PublishDataQualityResultV2", &request).await;
        if *is_held {
            assert_eq!(
                status, 200,
                "case {case:?}: the name resolves, so the publish is recorded, got {status} with \
                 {parsed}"
            );
            resolved.push(
                parsed
                    .get("ResultId")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("case {case:?}: the publish answers a ResultId"))
                    .to_string(),
            );
        } else {
            assert_invalid_input(
                case,
                status,
                &parsed,
                &format!("Security configuration not found: {named}. Verify that it exists."),
            );
        }
    }

    // A publish naming NO security configuration states no name to resolve.
    let unnamed = publish(
        &router,
        &with_token(&smallest_publish("ctx-sec-unnamed"), "sec-tok-unnamed"),
    )
    .await;
    resolved.push(unnamed);

    let stored = published_ids(&router).await;
    assert_eq!(
        stored.len(),
        resolved.len(),
        "only the publishes whose named configuration resolves recorded a result, got {stored:?}"
    );
    for result_id in &resolved {
        assert!(
            stored.contains(result_id),
            "the listing must report {result_id}, got {stored:?}"
        );
    }
}

/// One `ClientToken` stands for ONE publish: a repeat carrying it and the same result is that
/// publish's retry, and a repeat carrying a DIFFERENT result is refused in AWS's own words.
#[tokio::test]
async fn one_client_token_stands_for_one_publish() {
    let router = emulator();
    given_security_configuration(&router, "dq-idem-config").await;
    given_security_configuration(&router, "dq-idem-other").await;

    let request = json!({
        "Dimensions": { "cluster": "cluster-1", "stage": "prod" },
        "EvaluationContext": "ctx-idempotent",
        "Score": 0.5,
        "RuleResults": [{ "Name": "Rule_1", "Result": "PASS" }],
        "ExecutionStartedOn": STARTED_ON,
        "ExecutionCompletedOn": STARTED_ON + 60,
        "DataQualitySecurityConfiguration": "dq-idem-config",
        "ClientToken": "idem-token",
    });
    let first = publish(&router, &request).await;
    assert_eq!(
        publish(&router, &request).await,
        first,
        "a repeat of the same publish is answered with the id it minted"
    );

    // (case, the member the repeat changes, its other value) — the rows differ along WHICH
    // member of the publish the second request carries differently.
    let mutations: Vec<(&str, &str, Value)> = vec![
        ("the score", "Score", json!(0.25)),
        (
            "a dimension",
            "Dimensions",
            json!({ "cluster": "cluster-2", "stage": "prod" }),
        ),
        (
            "the evaluation context",
            "EvaluationContext",
            json!("ctx-other"),
        ),
        (
            "one rule result more",
            "RuleResults",
            json!([
                { "Name": "Rule_1", "Result": "PASS" },
                { "Name": "Rule_2", "Result": "FAIL" },
            ]),
        ),
        (
            "the end of the execution window",
            "ExecutionCompletedOn",
            json!(STARTED_ON + 120),
        ),
        (
            "the security configuration, which no read reports",
            "DataQualitySecurityConfiguration",
            json!("dq-idem-other"),
        ),
    ];

    for (case, member, value) in &mutations {
        let mut different = request.clone();
        different[*member] = value.clone();
        let (status, parsed) = call(&router, "PublishDataQualityResultV2", &different).await;
        assert_eq!(
            status, 400,
            "case {case:?}: one token cannot stand for two results, got {status} with {parsed}"
        );
        assert!(
            error_code(&parsed).ends_with("IdempotentParameterMismatchException"),
            "case {case:?}: expected IdempotentParameterMismatchException, got {}",
            error_code(&parsed)
        );
        assert_eq!(
            error_message(&parsed),
            TOKEN_REUSED,
            "case {case:?}: the refusal names the member that stands for one publish"
        );
    }

    assert_eq!(
        published_ids(&router).await,
        vec![first],
        "neither the retry nor a refused repeat recorded a second result"
    );
}

/// Every result id the service mints carries the kind of record it names followed by that
/// record's own token, is the id every read of the result is addressed by, and belongs to the
/// one publish that minted it.
#[tokio::test]
async fn every_minted_result_id_carries_the_result_kind_prefix() {
    let router = emulator();

    // The rows differ along what the publish carries, which decides nothing about the id.
    let cases: Vec<(&str, Value)> = vec![
        (
            "the smallest publish the model admits",
            smallest_publish("ctx-id-smallest"),
        ),
        (
            "a publish with rule results and tags",
            json!({
                "Dimensions": { "cluster": "cluster-3" },
                "Tags": { "team": "data" },
                "EvaluationContext": "ctx-id-rules",
                "Score": 1.0,
                "RuleResults": [{ "Name": "Rule_1", "Result": "PASS" }],
            }),
        ),
        (
            "a publish stating the same members as the first",
            smallest_publish("ctx-id-smallest"),
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    for (index, (case, request)) in cases.iter().enumerate() {
        let result_id = publish(&router, &with_token(request, &format!("id-tok-{index}"))).await;
        assert!(
            is_minted_result_id(&result_id),
            "case {case:?}: a result id is {RESULT_ID_PREFIX:?} and {RESULT_ID_TOKEN_WIDTH} \
             lowercase hexadecimal characters, got {result_id:?}"
        );
        assert!(
            !minted.contains(&result_id),
            "case {case:?}: every publish mints its own id, got {result_id:?} twice"
        );
        minted.push(result_id.clone());

        // The id is the record's: both reads resolve it and report it back unchanged.
        let read = ok(
            &router,
            "GetDataQualityResultV2",
            &json!({ "ResultId": result_id }),
        )
        .await;
        assert_eq!(
            read.get("ResultId").and_then(Value::as_str),
            Some(result_id.as_str()),
            "case {case:?}: the read reports the id it was addressed by, got {read}"
        );
        let batch = ok(
            &router,
            "BatchGetDataQualityResultV2",
            &json!({ "ResultIds": [result_id] }),
        )
        .await;
        assert_eq!(
            batch["Results"]
                .as_array()
                .and_then(|results| results.first())
                .and_then(|result| result.get("ResultId"))
                .and_then(Value::as_str),
            Some(result_id.as_str()),
            "case {case:?}: the batch resolves the id the publish minted, got {batch}"
        );
    }

    let mut listed = published_ids(&router).await;
    listed.sort();
    minted.sort();
    assert_eq!(
        listed, minted,
        "the listing reports exactly the ids the publishes minted"
    );
}

/// The batch read holds every element of `ResultIds` to the grammar a result id carries: one
/// element outside it refuses the whole batch, where an id inside the grammar that nothing
/// minted is reported as a miss.
#[tokio::test]
async fn the_batch_read_refuses_an_id_outside_the_result_id_grammar() {
    let router = emulator();
    let known = publish(
        &router,
        &with_token(&smallest_publish("ctx-batch"), "batch-tok"),
    )
    .await;
    let unminted = format!("{RESULT_ID_PREFIX}{}", "0".repeat(RESULT_ID_TOKEN_WIDTH));
    assert_ne!(
        unminted, known,
        "the row must name an id no publish minted"
    );

    // The rows differ along HOW the element leaves the grammar: no kind prefix at all, the
    // prefix recased, the prefix somewhere other than the start, the shortest and the longest
    // `HashString` the model admits (`length 1..255`), and the prefix missing its separator.
    let outside: Vec<(&str, String)> = vec![
        ("no kind prefix at all", "no-such-result-id".to_string()),
        ("the prefix recased", known.to_uppercase()),
        (
            "the prefix inside the id rather than at its start",
            format!("probe-{known}"),
        ),
        ("the shortest id the model admits", "a".to_string()),
        ("the longest id the model admits", "z".repeat(255)),
        (
            "the prefix without its separator",
            known.replacen(RESULT_ID_PREFIX, "dqresult", 1),
        ),
    ];

    for (case, result_id) in &outside {
        // Alone, first beside a minted id, and last beside one: where the element sits in the
        // batch decides nothing.
        let batches: Vec<(String, Value)> = vec![
            (format!("{case}, alone"), json!([result_id])),
            (
                format!("{case}, first of three"),
                json!([result_id, known, unminted]),
            ),
            (
                format!("{case}, last of three"),
                json!([known, unminted, result_id]),
            ),
        ];
        for (case, result_ids) in &batches {
            let (status, parsed) = call(
                &router,
                "BatchGetDataQualityResultV2",
                &json!({ "ResultIds": result_ids }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: an element outside the grammar refuses the whole batch, got \
                 {status} with {parsed}"
            );
            assert!(
                error_code(&parsed).ends_with("InvalidInputException"),
                "case {case:?}: expected InvalidInputException, got {}",
                error_code(&parsed)
            );
            assert!(
                parsed.get("Results").is_none(),
                "case {case:?}: a refused batch resolves nothing, got {parsed}"
            );
        }
    }

    // An id INSIDE the grammar that nothing minted is a miss and not a refusal, reported beside
    // the result the batch did resolve.
    let batch = ok(
        &router,
        "BatchGetDataQualityResultV2",
        &json!({ "ResultIds": [known.clone(), unminted.clone()] }),
    )
    .await;
    assert_eq!(
        batch["Results"]
            .as_array()
            .map(|results| results.len())
            .unwrap_or_default(),
        1,
        "the batch resolves the one id a publish minted, got {batch}"
    );
    assert_eq!(
        batch
            .get("ResultsNotFound")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("the batch reports the id that missed, got {batch}"))
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<&str>>(),
        vec![unminted.as_str()],
        "the id inside the grammar that nothing minted is reported as a miss, got {batch}"
    );

    // None of those reads changed anything: the published result is still there.
    assert_eq!(
        published_ids(&router).await,
        vec![known],
        "a refused or missing read records nothing"
    );
}
