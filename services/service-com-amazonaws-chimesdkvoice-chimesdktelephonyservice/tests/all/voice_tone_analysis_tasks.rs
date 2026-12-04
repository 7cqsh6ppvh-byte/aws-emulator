// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the voice tone analysis TASK: the resource
//! `StartVoiceToneAnalysisTask` creates and `GetVoiceToneAnalysisTask` reports.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — through the harness the sibling suites share
//! (`crate::voice_connector_lifecycle`), so routing, deserialization, the modelled
//! constraints, the handler and the response envelope are all exercised.
//!
//! Four rules, each pinned over a SET of inputs rather than one request:
//!
//! 1. a started task is PERSISTED: the read answers from the stored record, so the start's
//!    answer and every later read of the same task report one task — over rows that differ
//!    in the transaction the task analyses, in whether the start named a request token, and
//!    in which side of the call the read asks about;
//! 2. the task's `IN_QUEUE -> IN_PROGRESS` move belongs to the service's clock: the start
//!    always reports the queued status, and a reader polling the task sees it move on its
//!    own, with the transition timestamped at the instant it fell due;
//! 3. an id that names no stored resource is the not-found of the class it could not
//!    resolve, which for a task addressed under a connector means the connector first and
//!    then the task — including a task id that belongs to ANOTHER connector;
//! 4. a request that omits a member an operation requires in the QUERY STRING is refused by
//!    input validation — HTTP 400 and the counted validation report naming that member —
//!    rather than reported as an operation the emulator does not serve. The rows span every
//!    operation of this model whose route carries a required query binding.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::state;
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::voice_connector_lifecycle::{
    call, emulator, iso8601_secs, Reply, MODELLED_RULE_CLASS,
};

/// The error class a not-found refusal is answered under: the shape the model declares for
/// it (`smithy_query(query="operation", operation="GetVoiceToneAnalysisTask")` lists
/// `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// Every status a voice tone analysis task may report.
/// Source: `smithy_query(query="shape", shape="VoiceToneAnalysisTask")`, member
/// `VoiceToneAnalysisTaskStatus` — "`IN_QUEUE`, `IN_PROGRESS`, `PARTIAL_SUCCESS`,
/// `SUCCEEDED`, `FAILED`, or `STOPPED`".
const TASK_STATUSES: [&str; 6] = [
    "IN_QUEUE",
    "IN_PROGRESS",
    "PARTIAL_SUCCESS",
    "SUCCEEDED",
    "FAILED",
    "STOPPED",
];

/// The only value `LanguageCode` admits.
/// Source: `smithy_query(query="shape", shape="LanguageCode")`.
const LANGUAGE_CODE: &str = "en-US";

/// How long a poll waits for a transition the clock owes. Far longer than the span itself
/// ([`state::QUEUED_TO_IN_PROGRESS`]), so a loaded host does not decide the outcome; the
/// loop stops as soon as the condition holds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between looks. Nothing is asserted about it — it only bounds how
/// busy the loop is.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Create a Voice Connector and hand back its minted id, so a task has a connector to run
/// under.
async fn connector(router: &MultiServiceRouter, name: &str) -> String {
    let reply = call(
        router,
        "POST",
        "/voice-connectors",
        Some(json!({ "Name": name, "RequireEncryption": true })),
    )
    .await;
    assert_eq!(
        reply.status,
        201,
        "seeding the connector {name:?} failed with {} and body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json("seed")["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .expect("a minted connector id")
        .to_string()
}

/// Start a task on `connector_id` and hand back the whole answer.
async fn start(router: &MultiServiceRouter, connector_id: &str, body: Value) -> Reply {
    call(
        router,
        "POST",
        &format!("/voice-connectors/{connector_id}/voice-tone-analysis-tasks"),
        Some(body),
    )
    .await
}

/// Read a task back, asking about the `is_caller` side of the call.
async fn get(
    router: &MultiServiceRouter,
    connector_id: &str,
    task_id: &str,
    is_caller: bool,
) -> Reply {
    call(
        router,
        "GET",
        &format!(
            "/voice-connectors/{connector_id}/voice-tone-analysis-tasks/{task_id}?isCaller={is_caller}"
        ),
        None,
    )
    .await
}

/// The `message` member of a refusal body, which is where the validation report travels.
fn report(reply: &Reply, case: &str) -> String {
    reply.json(case)["message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a lowercase `message` member, got {}",
                reply.json(case)
            )
        })
        .to_string()
}

/// The `message` member of whatever `reply` carries, or the empty string when it carries
/// none — for an answer a case asserts is NOT a given refusal, which may be a success.
fn stated(reply: &Reply) -> String {
    serde_json::from_slice::<Value>(&reply.body)
        .ok()
        .and_then(|body| body["message"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Whether `id` satisfies `NonEmptyString256` — the shape `VoiceToneAnalysisTaskId` targets
/// (`@length(min: 1, max: 256)`, `@pattern(\S)`).
/// Source: `smithy_query(query="shape", shape="NonEmptyString256")`.
fn is_modelled_task_id(id: &str) -> bool {
    (1..=256).contains(&id.chars().count()) && id.chars().any(|c| !c.is_whitespace())
}

/// RULE 1: a started task is persisted, so the read answers from the record the start wrote
/// and both report one task.
#[tokio::test]
async fn a_started_task_reads_back_from_state() {
    let router = emulator();
    let connector_id = connector(&router, "tone-analysis-roundtrip").await;

    // The rows differ along the transaction the task analyses (a short id, one at the
    // modelled 256-character maximum, one carrying the punctuation `\S` admits), along
    // whether the start named a client request token, and along which side of the call the
    // read asks about.
    let rows: Vec<(String, Value, bool)> = vec![
        (
            "a short transaction id, no token, the caller's side".to_string(),
            json!({ "TransactionId": "tx-1", "LanguageCode": LANGUAGE_CODE }),
            true,
        ),
        (
            "the same analysis read for the callee".to_string(),
            json!({ "TransactionId": "tx-2", "LanguageCode": LANGUAGE_CODE }),
            false,
        ),
        (
            "a transaction id at the modelled maximum".to_string(),
            json!({ "TransactionId": "t".repeat(256), "LanguageCode": LANGUAGE_CODE }),
            true,
        ),
        (
            "a punctuated transaction id and a request token".to_string(),
            json!({
                "TransactionId": "tx/3:with.punctuation",
                "LanguageCode": LANGUAGE_CODE,
                "ClientRequestToken": "token-for-tx-3",
            }),
            false,
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    for (case, body, is_caller) in rows {
        let started = start(&router, &connector_id, body.clone()).await;
        assert_eq!(
            started.status,
            201,
            "case {case:?}: expected HTTP 201, got {} with body {:?}",
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let task = started.json(&case)["VoiceToneAnalysisTask"].clone();
        let task_id = task["VoiceToneAnalysisTaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the started task has no id: {task}"))
            .to_string();
        assert!(
            is_modelled_task_id(&task_id),
            "case {case:?}: expected an id inside NonEmptyString256, got {task_id:?}"
        );
        assert!(
            !minted.contains(&task_id),
            "case {case:?}: the start reused the task id {task_id:?}"
        );
        minted.push(task_id.clone());
        assert_eq!(
            task["VoiceToneAnalysisTaskStatus"],
            json!(state::TASK_STATUS_IN_QUEUE),
            "case {case:?}: expected the queued status the start reports, got {task}"
        );
        assert_eq!(
            task["CallDetails"],
            json!({
                "VoiceConnectorId": connector_id,
                "TransactionId": body["TransactionId"],
            }),
            "case {case:?}: expected the call the task was started on, got {task}"
        );

        let fetched = get(&router, &connector_id, &task_id, is_caller).await;
        assert_eq!(
            fetched.status,
            200,
            "case {case:?}: the read-back failed with {} and body {:?}",
            fetched.status,
            String::from_utf8_lossy(&fetched.body)
        );
        let read = fetched.json(&case)["VoiceToneAnalysisTask"].clone();
        assert_eq!(
            read["VoiceToneAnalysisTaskId"],
            json!(task_id),
            "case {case:?}: the read answered about another task: {read}"
        );
        // The read reports the call the task was started on, plus the SIDE of it the
        // request asked about.
        assert_eq!(
            read["CallDetails"],
            json!({
                "VoiceConnectorId": connector_id,
                "TransactionId": body["TransactionId"],
                "IsCaller": is_caller,
            }),
            "case {case:?}: expected the stored call details and the leg asked about, got {read}"
        );
        assert_eq!(
            read["CreatedTimestamp"], task["CreatedTimestamp"],
            "case {case:?}: the read invented a creation time: {read}"
        );
        assert_eq!(
            read["StartedTimestamp"], task["StartedTimestamp"],
            "case {case:?}: the read invented a start time: {read}"
        );
        let status = read["VoiceToneAnalysisTaskStatus"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the read reports no status: {read}"))
            .to_string();
        assert!(
            TASK_STATUSES.contains(&status.as_str()),
            "case {case:?}: expected one of the published statuses, got {status:?}"
        );
        // A second read reports the same task: reading it changes nothing a later caller
        // sees beyond the transition the clock owes.
        let again = get(&router, &connector_id, &task_id, is_caller).await;
        assert_eq!(
            again.json(&case)["VoiceToneAnalysisTask"]["CreatedTimestamp"],
            task["CreatedTimestamp"],
            "case {case:?}: two reads of one task disagree about it"
        );
    }
}

/// RULE 2: the queued task moves to in-progress on the service's own clock — no caller
/// asks for it — and the move is timestamped at the instant it fell due.
#[tokio::test]
async fn a_queued_task_moves_to_in_progress_on_its_own() {
    let router = emulator();
    let connector_id = connector(&router, "tone-analysis-clock").await;
    let case = "a task left alone";

    let started = start(
        &router,
        &connector_id,
        json!({ "TransactionId": "tx-clock", "LanguageCode": LANGUAGE_CODE }),
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: expected HTTP 201, got {} with body {:?}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    let task = started.json(case)["VoiceToneAnalysisTask"].clone();
    let task_id = task["VoiceToneAnalysisTaskId"]
        .as_str()
        .expect("a minted task id")
        .to_string();
    assert_eq!(
        task["VoiceToneAnalysisTaskStatus"],
        json!(state::TASK_STATUS_IN_QUEUE),
        "case {case:?}: expected the queued status, got {task}"
    );

    // Wait for the CONDITION, looking again until it holds or a deadline far past the span
    // passes. Nothing is asserted about how long it took.
    let deadline = tokio::time::Instant::now() + POLL_DEADLINE;
    let settled = loop {
        let read = get(&router, &connector_id, &task_id, true).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the read failed with {} and body {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let reported = read.json(case)["VoiceToneAnalysisTask"].clone();
        if reported["VoiceToneAnalysisTaskStatus"] == json!(state::TASK_STATUS_IN_PROGRESS) {
            break reported;
        }
        assert_eq!(
            reported["VoiceToneAnalysisTaskStatus"],
            json!(state::TASK_STATUS_IN_QUEUE),
            "case {case:?}: expected the queued or the in-progress status, got {reported}"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: the task never left the queued status: {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };

    // The transition is stamped at the instant it fell due — the span after the start —
    // and not at the instant the read that observed it happened to arrive.
    let created = iso8601_secs(case, "CreatedTimestamp", &settled["CreatedTimestamp"]);
    let updated = iso8601_secs(case, "UpdatedTimestamp", &settled["UpdatedTimestamp"]);
    let owed = state::QUEUED_TO_IN_PROGRESS.as_secs_f64();
    assert!(
        (updated - created - owed).abs() < 0.01,
        "case {case:?}: expected the update {owed}s after the creation, got {} \
         (created {created}, updated {updated})",
        updated - created
    );
}

/// RULE 3: an id that names no stored resource is the not-found of the class that could not
/// be resolved — the connector first, then the task under it.
#[tokio::test]
async fn an_unknown_connector_or_task_is_not_found() {
    let router = emulator();
    let connector_id = connector(&router, "tone-analysis-not-found").await;
    let other_connector_id = connector(&router, "tone-analysis-other").await;

    let started = start(
        &router,
        &other_connector_id,
        json!({ "TransactionId": "tx-elsewhere", "LanguageCode": LANGUAGE_CODE }),
    )
    .await;
    assert_eq!(started.status, 201, "seeding the other connector's task failed");
    let elsewhere = started.json("seed")["VoiceToneAnalysisTask"]["VoiceToneAnalysisTaskId"]
        .as_str()
        .expect("a minted task id")
        .to_string();

    // Both alternatives of the connector id pattern, so the refusal is not keyed to one
    // spelling.
    let absent_connectors = [
        "abcdef0123456789abcde",
        "abcdef0123456789abcdef",
        "0a1b2c3d-4e5f-6a7b-8c9d-0e1f2a3b4c5d",
    ];
    for absent in absent_connectors {
        let expected = format!("Could not find VoiceConnector with Id '{absent}'");
        // Both operations of the resource address the connector the same way, so both
        // answer the same refusal for one that names nothing.
        let replies = vec![
            (
                format!("GET a task of the absent connector {absent}"),
                get(&router, absent, "any-task-id", true).await,
            ),
            (
                format!("POST a task on the absent connector {absent}"),
                start(
                    &router,
                    absent,
                    json!({ "TransactionId": "tx-absent", "LanguageCode": LANGUAGE_CODE }),
                )
                .await,
            ),
        ];
        for (case, reply) in replies {
            assert_eq!(
                reply.status,
                404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            assert_eq!(
                reply.error_type.as_deref(),
                Some(NOT_FOUND_CLASS),
                "case {case:?}: expected the error class {NOT_FOUND_CLASS}, got {:?}",
                reply.error_type
            );
            let body = reply.json(&case);
            assert_eq!(
                body["Code"],
                json!("NotFound"),
                "case {case:?}: expected the NotFound code, got {body}"
            );
            assert_eq!(
                body["Message"],
                json!(expected),
                "case {case:?}: expected {expected:?}, got {body}"
            );
        }
    }

    // A task id nothing holds under a connector that DOES exist, and one that names a task
    // of another connector: a task is addressed under its connector, so both resolve to
    // nothing here.
    for task_id in ["a-task-nothing-holds", "0123456789", elsewhere.as_str()] {
        let case = format!("GET the task {task_id} under {connector_id}");
        let reply = get(&router, &connector_id, task_id, true).await;
        assert_eq!(
            reply.status,
            404,
            "case {case:?}: expected HTTP 404, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let expected = format!("Could not find VoiceToneAnalysisTask with Id '{task_id}'");
        let body = reply.json(&case);
        assert_eq!(
            body["Code"],
            json!("NotFound"),
            "case {case:?}: expected the NotFound code, got {body}"
        );
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {case:?}: expected {expected:?}, got {body}"
        );
    }

    // The task is still readable under the connector it WAS started on, so the refusals
    // above are the rule's edge and not a blanket rejection.
    let own = get(&router, &other_connector_id, &elsewhere, true).await;
    assert_eq!(
        own.status,
        200,
        "case \"the task under its own connector\": expected HTTP 200, got {} with body {:?}",
        own.status,
        String::from_utf8_lossy(&own.body)
    );
}

/// RULE 1, the idempotent half: a start that repeats a `ClientRequestToken` answers with the
/// task the first one minted instead of starting a second.
#[tokio::test]
async fn a_repeated_request_token_answers_with_the_first_task() {
    let router = emulator();
    let connector_id = connector(&router, "tone-analysis-idempotent").await;
    let case = "the same token twice";
    let body = json!({
        "TransactionId": "tx-idempotent",
        "LanguageCode": LANGUAGE_CODE,
        "ClientRequestToken": "a-repeated-token",
    });

    let first = start(&router, &connector_id, body.clone()).await;
    assert_eq!(first.status, 201, "case {case:?}: the first start failed");
    let first_id = first.json(case)["VoiceToneAnalysisTask"]["VoiceToneAnalysisTaskId"]
        .as_str()
        .expect("a minted task id")
        .to_string();

    let second = start(&router, &connector_id, body).await;
    assert_eq!(second.status, 201, "case {case:?}: the replayed start failed");
    assert_eq!(
        second.json(case)["VoiceToneAnalysisTask"]["VoiceToneAnalysisTaskId"],
        json!(first_id),
        "case {case:?}: expected the task the first start minted, got {}",
        second.json(case)["VoiceToneAnalysisTask"]
    );

    // A DIFFERENT token starts a second task, so the replay above is keyed to the token.
    let other = start(
        &router,
        &connector_id,
        json!({
            "TransactionId": "tx-idempotent",
            "LanguageCode": LANGUAGE_CODE,
            "ClientRequestToken": "another-token",
        }),
    )
    .await;
    assert_eq!(other.status, 201, "case {case:?}: the second token's start failed");
    assert_ne!(
        other.json(case)["VoiceToneAnalysisTask"]["VoiceToneAnalysisTaskId"],
        json!(first_id),
        "case {case:?}: a different token answered with the first task"
    );

    // The token is scoped to the connector the start addressed: the SAME token on another
    // connector is another request, so it starts that connector's own task...
    let elsewhere_connector = connector(&router, "tone-analysis-idempotent-elsewhere").await;
    let elsewhere = start(
        &router,
        &elsewhere_connector,
        json!({
            "TransactionId": "tx-idempotent",
            "LanguageCode": LANGUAGE_CODE,
            "ClientRequestToken": "a-repeated-token",
        }),
    )
    .await;
    let case = "the same token on another connector";
    assert_eq!(
        elsewhere.status,
        201,
        "case {case:?}: expected HTTP 201, got {} with body {:?}",
        elsewhere.status,
        String::from_utf8_lossy(&elsewhere.body)
    );
    let elsewhere_task = elsewhere.json(case)["VoiceToneAnalysisTask"].clone();
    assert_ne!(
        elsewhere_task["VoiceToneAnalysisTaskId"],
        json!(first_id),
        "case {case:?}: the token answered with the other connector's task: {elsewhere_task}"
    );
    assert_eq!(
        elsewhere_task["CallDetails"]["VoiceConnectorId"],
        json!(elsewhere_connector),
        "case {case:?}: expected a task of the connector addressed, got {elsewhere_task}"
    );

    // ...and on a connector nothing holds it is that connector's not-found, not the first
    // task.
    let absent = "abcdef0123456789abcde";
    let case = "the same token on a connector nothing holds";
    let refused = start(
        &router,
        absent,
        json!({
            "TransactionId": "tx-idempotent",
            "LanguageCode": LANGUAGE_CODE,
            "ClientRequestToken": "a-repeated-token",
        }),
    )
    .await;
    assert_eq!(
        refused.status,
        404,
        "case {case:?}: expected HTTP 404, got {} with body {:?}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        refused.json(case)["Message"],
        json!(format!("Could not find VoiceConnector with Id '{absent}'")),
        "case {case:?}: expected the connector's not-found, got {}",
        refused.json(case)
    );
}

/// RULE 4: a member an operation requires in the QUERY STRING is a member of the request, so
/// a request that omits it is refused by input validation — the counted validation report
/// naming that member — and not reported as an operation this emulator does not serve.
#[tokio::test]
async fn an_absent_required_query_member_is_the_counted_validation_report() {
    let router = emulator();
    let connector_id = connector(&router, "tone-analysis-query-binding").await;
    let started = start(
        &router,
        &connector_id,
        json!({ "TransactionId": "tx-query", "LanguageCode": LANGUAGE_CODE }),
    )
    .await;
    assert_eq!(started.status, 201, "seeding the task failed");
    let task_id = started.json("seed")["VoiceToneAnalysisTask"]["VoiceToneAnalysisTaskId"]
        .as_str()
        .expect("a minted task id")
        .to_string();

    // One row per operation of this model whose route binds a `@required` member to the
    // query string, with the member path the report names it by (the Smithy member name in
    // lowerCamel). Source: `smithy_query(query="operation",
    // operation="GetVoiceToneAnalysisTask,ListVoiceProfiles,
    // ListSupportedPhoneNumberCountries,ListTagsForResource")`.
    let rows: Vec<(String, String, String, String)> = vec![
        (
            "the task read without isCaller".to_string(),
            format!("/voice-connectors/{connector_id}/voice-tone-analysis-tasks/{task_id}"),
            "isCaller".to_string(),
            format!(
                "/voice-connectors/{connector_id}/voice-tone-analysis-tasks/{task_id}\
                 ?isCaller=true"
            ),
        ),
        (
            "the voice profiles listed without a domain".to_string(),
            "/voice-profiles".to_string(),
            "voiceProfileDomainId".to_string(),
            "/voice-profiles?voice-profile-domain-id=a-domain".to_string(),
        ),
        (
            "the supported countries listed without a product type".to_string(),
            "/phone-number-countries".to_string(),
            "productType".to_string(),
            "/phone-number-countries?product-type=VoiceConnector".to_string(),
        ),
        (
            "the tags listed without a resource".to_string(),
            "/tags".to_string(),
            "resourceARN".to_string(),
            "/tags?arn=arn:aws:chime:us-east-1:000000000000:vc/abcdef0123456789abcde"
                .to_string(),
        ),
    ];

    for (case, without, member, with) in rows {
        let expected = format!(
            "1 validation error detected: Value null at '{member}' failed to satisfy \
             constraint: Member must not be null"
        );
        let reply = call(&router, "GET", &without, None).await;
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            report(&reply, &case),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            report(&reply, &case)
        );
        assert_eq!(
            reply.error_type.as_deref(),
            Some(MODELLED_RULE_CLASS),
            "case {case:?}: expected the error class {MODELLED_RULE_CLASS}, got {:?}",
            reply.error_type
        );
        // Every client-error body of this service names the request it answers, whichever
        // layer answered it.
        assert!(
            reply.json(&case)["RequestId"].is_string(),
            "case {case:?}: expected a RequestId member, got {}",
            reply.json(&case)
        );

        // The same request WITH the member is no longer that refusal: the rule is about the
        // absent member, not about the path.
        let supplied = call(&router, "GET", &with, None).await;
        assert_ne!(
            stated(&supplied),
            expected,
            "case {case:?}: the request carrying {member} was still refused for its absence"
        );
    }

    // A route named by a query LITERAL of its own pattern keeps the framework's answer for a
    // request that does not carry it: `StopVoiceToneAnalysisTask` is
    // `POST .../voice-tone-analysis-tasks/{id}?operation=stop`, so a POST without that
    // literal names no operation at all rather than being served as one.
    let case = "a stop without the operation literal";
    let unnamed = call(
        &router,
        "POST",
        &format!("/voice-connectors/{connector_id}/voice-tone-analysis-tasks/{task_id}"),
        None,
    )
    .await;
    assert_eq!(
        unnamed.status,
        501,
        "case {case:?}: expected the framework's routing refusal, got {} with body {:?}",
        unnamed.status,
        String::from_utf8_lossy(&unnamed.body)
    );
}
