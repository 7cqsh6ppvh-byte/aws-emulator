// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of how the patient-insights RUNTIME endpoint refuses a call.
//!
//! `StartPatientInsightsJob` and `GetPatientInsightsJob` are served by that endpoint
//! (`smithy_query(query="operation",operation="StartPatientInsightsJob,GetPatientInsightsJob",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
//! reports `endpoint.hostPrefix` `runtime.` on both), and its refusals are its own. Nine
//! rules, each asserted over a TABLE of inputs, or over a bounded DRAW of them, rather than
//! one recorded request:
//!
//! 1. That host resolves the domain a request addresses BEFORE the request's own values are
//!    judged, and refuses a caller it cannot resolve one for with its own AUTHORIZATION
//!    refusal: HTTP `AUTHORIZER_REFUSAL_STATUS` and a FIXED sentence per question it asks,
//!    carrying nothing read off the request — `DOMAIN_NOT_VALID_MESSAGE` when the id names no
//!    domain of this service at all and `DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE` when it names
//!    one this account cannot reach now, which questions a path asks being that path's
//!    (`authorizer_refusal::UnresolvedDomain`). Every way each can happen is a row, for BOTH
//!    operations of the endpoint: a value of a foreign prefix, below and above the modelled
//!    length, with characters outside the modelled class; and an id this service never
//!    allocated (both modelled prefixes, both ends of the modelled length), one it allocated
//!    and no longer holds, one on its way out, and a live domain of ANOTHER Region.
//! 2. Once the domain is authorized, a value the request carries in its URI outside the
//!    rules its own shape declares is the modelled 400 `ValidationException` stating the
//!    standard constraint clause — the member path and the requirement it failed — and NOT
//!    the value: the rows span lengths past `JobId`'s modelled maximum, and the maximum
//!    itself is accepted into the lookup behind the door.
//! 3. A value the request carries in its BODY outside the rules its own shape declares is
//!    the modelled 400 `ValidationException` with that endpoint's one fixed
//!    request-validation sentence (`error_detail::REQUEST_VALIDATION_FAILED_MESSAGE`), which
//!    names neither the member nor the value, whenever the member at fault is one the model
//!    marks `@sensitive` — the clinical free text — or is the output location the handler
//!    behind the door judges itself; and it PERSISTS nothing: no job, so an identical retry
//!    is refused again rather than answered with one. The values each shape DOES allow are
//!    accepted at the same time, so the rule is not asserted only on its refusing side, and a
//!    body that names no sensitive member keeps the wording every other request of this
//!    service is refused with.
//! 4. A `jobId` that resolves to no job under a domain that DOES resolve stays the
//!    modelled 404 `ResourceNotFoundException`, and names the job by the ARN this service
//!    would hold it under: `Job <jobArn> does not exist.`
//! 5. A list of input sources longer than `InputDataConfig$s3Sources` accepts is the
//!    modelled 400 `ValidationException` with that bound's OWN sentence — the kind of job the
//!    request asked for, the modelled limit and the count submitted, and nothing else: no
//!    member path, no generic constraint clause and nothing from the list's contents. The
//!    rows span counts past the modelled maximum and, on the accepting side, every count up
//!    to it.
//! 6. Every sentence this endpoint fixes is the one AWS states, character for character,
//!    terminal period included — pinned against literals here, because the TEXT is the
//!    requirement a client matches on.
//! 7. The two questions of rule 1 are never collapsed onto one sentence, and neither of them
//!    reaches the control-plane surface: the same id that earns the runtime endpoint's
//!    account-scoped refusal is still answered by `GetDomain` with the modelled
//!    `ResourceNotFoundException` that names it.
//! 8. Which of the two sentences an id INSIDE `DomainId`'s shape earns is decided by this
//!    service's own allocation history and by the path called, never by the shape of the
//!    value: the rows span the id's history (never allocated, allocated here and no longer
//!    held, allocated in another Region) and, within the never-allocated class, its form —
//!    including an id of the very same prefix and length as one this service really
//!    allocated.
//! 9. The same split, asserted on the READ path over GENERATED ids rather than hand-picked
//!    ones: whether a request earns the account-scoped sentence or the not-a-domain one
//!    turns on the ONE question of whether the value is a domain id as `DomainId` declares
//!    one, and never on the id's form or on how it stopped resolving — so a drawn id inside
//!    that shape, and an id of a domain this service really created and deleted, earn the
//!    same account-scoped sentence, while a drawn id stepped outside any single rule of that
//!    shape earns the other.
//!
//! The harness (`Emulator`, `error_code`, `string_at`), the two routes, the reader, the
//! minimal request body and the web-app setup that keeps a domain in `DELETING` are the
//! sibling suites': one way of driving this service, not two.

/// Rule 1 asserted over the dimension the rows above leave fixed: what the addressed JOB has
/// done, including one that ran to its terminal status under the domain while it lived, and
/// the two control-plane surfaces that keep their own answers for the same id.
///
/// A suite of its own rather than more rows here, because it drives a whole domain lifecycle
/// per row; it is declared HERE, as this suite's own child module, so it can share this
/// file's refusal readers and purge poller, and because `tests/all.rs` is this crate's
/// declaration list and the merge gate refuses a fix that edits it.
///
/// The `#[path]` is what points the declaration into this suite's own directory: `all.rs`
/// declares THIS file through a `#[path]` of its own, so a bare `mod` here would resolve to
/// a second top-level suite beside it instead.
#[path = "patient_insights_runtime_refusals/deleted_domain_account_scoped_refusal.rs"]
mod deleted_domain_account_scoped_refusal;

/// Rule 1 asserted over the other dimension the rows above leave fixed: the REQUEST's own
/// values, on the path that would start a job — the order the endpoint asks its two questions
/// in, which is observable only through a request that would fail both.
///
/// A suite of its own for the same reasons as the sibling above, and declared the same way:
/// it shares this file's refusal readers, its job census and its purge poller, and
/// `tests/all.rs` is this crate's declaration list, which the merge gate refuses a fix that
/// edits.
#[path = "patient_insights_runtime_refusals/unreachable_domain_precedes_request_values.rs"]
mod unreachable_domain_precedes_request_values;

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::ops::types::INSIGHTS_TYPE_VALUES;
use service_com_amazonaws_connecthealth_connecthealth::service::authorizer_refusal::{
    AUTHORIZER_DETAIL_KEY, AUTHORIZER_REFUSAL_CODE, AUTHORIZER_REFUSAL_STATUS,
    DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE, DOMAIN_NOT_VALID_MESSAGE,
};
use service_com_amazonaws_connecthealth_connecthealth::service::error_detail::{
    domain_not_found_message, insights_job_type_word, insights_sources_over_limit_message,
    REQUEST_VALIDATION_FAILED_MESSAGE,
};
use service_com_amazonaws_connecthealth_connecthealth::state::{
    self, DATASTORE_NOT_FOUND_MESSAGE, MAX_INSIGHTS_INPUT_S3_SOURCES, MAX_S3_URI_LEN,
};

use crate::arn_resolution_during_domain_deletion::web_app_setup;
use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};
use crate::patient_insights_job_lifecycle::{job_path, minimal_body, start_path};

/// The refusal the runtime host's authorization layer answers: the status and the wire code
/// of the layer in front of the operations (`src/service/authorizer_refusal.rs`), which
/// this model declares on no shape at all.
const NOT_AUTHORIZED: (u16, &str) = (AUTHORIZER_REFUSAL_STATUS, AUTHORIZER_REFUSAL_CODE);

/// The refusal a value of the request outside its shape earns
/// (`smithy_query(query="operation",operation="StartPatientInsightsJob")`:
/// `ValidationException`, `httpError` 400).
const INVALID_REQUEST: (u16, &str) = (400, "ValidationException");

/// The refusal a resource that does not resolve under a domain that does earns
/// (`smithy_query(query="operation",operation="GetPatientInsightsJob")`:
/// `ResourceNotFoundException`, `httpError` 404).
const NOT_FOUND: (u16, &str) = (404, "ResourceNotFoundException");

/// The MODELLED length bound of `JobId`, both ends
/// (`smithy_query(query="shape",shape="JobId")`: `@length 1..36`), so a row can sit at the
/// maximum and past it.
const MAX_JOB_ID_LEN: usize = 36;

/// The MODELLED length bound of `PatientInsightsEncounterContext$encounterReason`
/// (`smithy_query(query="shape",shape="PatientInsightsEncounterContext")`: `@length 1..256`
/// with pattern `^[a-zA-Z0-9 .,-]+$`, targeting the `@sensitive` `SensitiveNonEmptyString`).
const MAX_ENCOUNTER_REASON_LEN: usize = 256;

/// A `JobId` inside the modelled bound, for a row whose fault is its domain id alone.
const WELL_FORMED_JOB_ID: &str = "job-000000000000";

/// How long [`poll_until_unheld`] keeps looking: many times over the span
/// `state::DOMAIN_DELETION_SPAN` owes, so a loaded host has room while a fast one never
/// waits at all.
const PURGE_DEADLINE: Duration = Duration::from_secs(30);

/// Look at `GET /domain/{domainId}` until this Region holds no record under it — the purge
/// the clock owes a deleted domain, materialised by whichever call reads the store next —
/// or fail once [`PURGE_DEADLINE`] has passed.
///
/// The CONDITION is what is waited for, not an interval: the transition is owed at an
/// instant, so looking again is how a caller observes it, and a fixed wait would make the
/// outcome depend on how fast the host runs.
async fn poll_until_unheld(emulator: &Emulator, domain_id: &str) {
    let deadline = std::time::Instant::now() + PURGE_DEADLINE;
    loop {
        let (status, body) = emulator
            .send("GET", &format!("/domain/{domain_id}"), None)
            .await;
        if status == 404 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the record under {domain_id} was still held after {PURGE_DEADLINE:?}, last read \
             {status} with {body}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// The `message` member of a response body, which an error body this SERVICE answers must
/// carry — the key the model spells for the one member its exception shapes declare.
fn detail(case: &str, body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the error body must carry a message, got {body}"))
        .to_string()
}

/// The detail text of the AUTHORIZATION layer's refusal, under the key that layer writes it
/// at — and under no other, so a client never has to read two keys for one answer.
fn authorizer_detail(case: &str, body: &Value) -> String {
    assert!(
        body.get("message").is_none(),
        "case {case:?}: the layer states its sentence once, under {AUTHORIZER_DETAIL_KEY}, \
         got {body}"
    );
    body.get(AUTHORIZER_DETAIL_KEY)
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the refusal must carry a {AUTHORIZER_DETAIL_KEY}, got {body}")
        })
        .to_string()
}

/// A well-formed `DomainId` that names nothing: `prefix` padded with `filler` to `len`.
///
/// `DomainId` is `@length 20..25` with pattern `^(hai-|dom-)[a-z0-9]+$`
/// (`smithy_query(query="shape",shape="DomainId")`), so both modelled prefixes and both
/// ends of the modelled length are reachable this way.
fn unallocated_domain_id(prefix: &str, filler: char, len: usize) -> String {
    let mut id = prefix.to_string();
    while id.len() < len {
        id.push(filler);
    }
    id
}

/// Every job record this service holds, read straight out of the shared engine — the only
/// way to assert that a refused start persisted NOTHING, since this service models no
/// operation that lists jobs.
fn stored_jobs(emulator: &Emulator) -> BTreeSet<String> {
    let store = state::service_state(&**emulator.engine()).expect("this service's own store");
    let store = store.lock();
    let mut lines = BTreeSet::new();
    for domain in store.domains.values() {
        for (job_id, job) in &domain.patient_insights_jobs {
            let created = job
                .created_at
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            lines.insert(format!(
                "job {}/{job_id} arn={} created={created}ns",
                domain.domain_id, job.arn
            ));
        }
    }
    lines
}

/// The two calls this endpoint serves, each addressed at `domain_id`: the operation, its
/// method, its path and the body it carries.
///
/// Both routes come from the model
/// (`smithy_query(query="digest")`: `GET /domain/{domainId}/patient-insights-job/{jobId}`
/// and `POST /domain/{domainId}/patient-insights-job`), through the sibling suite's
/// helpers. Every companion value is well formed, so the domain id is the only fault in the
/// request.
fn runtime_calls(domain_id: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        (
            "GetPatientInsightsJob",
            "GET",
            job_path(domain_id, WELL_FORMED_JOB_ID),
            None,
        ),
        (
            "StartPatientInsightsJob",
            "POST",
            start_path(domain_id),
            Some(minimal_body()),
        ),
    ]
}

#[tokio::test]
async fn the_runtime_hosts_authorizer_refuses_every_domain_it_cannot_resolve() {
    let home = "us-west-2";
    let elsewhere = "eu-central-1";
    let emulator = Emulator::new(home);

    // The positive control: a live domain in the signed Region, whose start is accepted.
    // Every refusal below is therefore answered by a service that does hold domains and
    // does serve these operations.
    let live = emulator
        .create_domain(&json!({ "name": "clinic-runtime-live" }))
        .await;
    let live_domain = string_at(&live, "domainId");
    let (status, started) = emulator
        .send("POST", &start_path(&live_domain), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "the control start must be accepted, got {status} with {started}"
    );
    let control_job = string_at(&started, "jobId");
    let held_before = stored_jobs(&emulator);

    // An id this service allocated and no longer holds: created, deleted, and purged once
    // the deletion the clock owed fell due.
    let purged = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-runtime-purged" }))
            .await,
        "domainId",
    );
    let (status, body) = emulator
        .send("DELETE", &format!("/domain/{purged}"), None)
        .await;
    assert_eq!(status, 200, "DeleteDomain got {status} with {body}");

    // A domain whose deletion cannot finish inside the deleting call (it owns a web
    // application), so it is still HELD, in `DELETING`, when the row addresses it.
    let deleting = string_at(
        &emulator
            .create_domain(&json!({
                "name": "clinic-runtime-deleting",
                "webAppSetupConfiguration": web_app_setup(),
            }))
            .await,
        "domainId",
    );
    let (status, body) = emulator
        .send("DELETE", &format!("/domain/{deleting}"), None)
        .await;
    assert_eq!(status, 200, "DeleteDomain got {status} with {body}");

    // A live domain of ANOTHER Region: it resolves through its own endpoint and nowhere
    // else, so to this Region's runtime endpoint it is an id that names no domain.
    let other_region = string_at(
        &emulator
            .create_domain_in(elsewhere, &json!({ "name": "clinic-runtime-elsewhere" }))
            .await,
        "domainId",
    );

    // The purge the clock owes the deleted domain is waited for by LOOKING for it: the
    // record is gone when the Region holds nothing under its id, which is what the row
    // below addresses. Never by sleeping for the span — a wait measured in wall-clock time
    // passes on one machine and fails on a loaded or a faster one.
    poll_until_unheld(&emulator, &purged).await;

    // One row per way the authorization layer can fail to resolve a domain, carrying the
    // sentence each of the endpoint's two paths states for it — the READ path first, then
    // the one that would start a job under the domain.
    //
    // The first group is not a domain id at all — outside `DomainId`'s own `@pattern` or
    // `@length`, at each published bound and one past each — which both paths answer as no
    // domain of this service. The second IS a domain id that no domain of this service was
    // ever allocated under: the read path answers account-scoped, while the start path has
    // no domain of this service to start a job in and answers as it does for the first
    // group. The third IS a domain id this service DID allocate and this Region no longer
    // holds live, which is the account-scoped answer on both paths, identical whichever way
    // the domain stopped resolving.
    let rows: Vec<(String, String, &str, &str)> = vec![
        (
            "a foreign prefix at a length inside the bound".to_string(),
            format!("res-{}", "0".repeat(17)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "one character below the shortest modelled length".to_string(),
            format!("dom-{}", "a".repeat(15)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "one character above the longest modelled length".to_string(),
            format!("hai-{}", "b".repeat(22)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "uppercase characters outside the pattern's class".to_string(),
            format!("dom-{}", "A".repeat(18)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a bare token, failing the length and the pattern at once".to_string(),
            "nope".to_string(),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a never-allocated id at the shortest modelled length".to_string(),
            unallocated_domain_id("dom-", 'a', 20),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a never-allocated id at the longest modelled length".to_string(),
            unallocated_domain_id("dom-", 'z', 25),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a never-allocated id of the other modelled prefix".to_string(),
            unallocated_domain_id("hai-", '0', 21),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a never-allocated id of digits".to_string(),
            unallocated_domain_id("dom-", '3', 24),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "an id this service allocated and no longer holds".to_string(),
            purged.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a domain on its way out".to_string(),
            deleting.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a live domain of another Region".to_string(),
            other_region.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
    ];

    for (row, domain_id, read_sentence, start_sentence) in &rows {
        for (operation, method, path, body) in runtime_calls(domain_id) {
            let sentence = match operation {
                "StartPatientInsightsJob" => *start_sentence,
                _ => *read_sentence,
            };
            let case = format!("{operation}: {row} ({domain_id})");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, sentence,
                "case {case:?}: expected the layer's fixed sentence {sentence:?}, got \
                 {stated:?}"
            );
            // Nothing read off the request may appear anywhere in the body: a sentence that
            // named the requested id would tell an unauthorized caller which ids exist, and
            // a diagnostic tail would make the sentence unmatchable.
            let rendered = refused.to_string();
            for (member, value) in [
                ("domainId", domain_id.as_str()),
                ("jobId", WELL_FORMED_JOB_ID),
                ("patientId", "patient-0001"),
                ("s3OutputPath", "s3://clinic-output/insights/"),
            ] {
                assert!(
                    !rendered.contains(value),
                    "case {case:?}: the refusal must not echo the request's {member}, got \
                     {rendered}"
                );
            }
            for tail in ["(Service:", "Status Code:", "Request ID:", "SDK Attempt Count"] {
                assert!(
                    !rendered.contains(tail),
                    "case {case:?}: the refusal must carry no SDK diagnostic tail, got \
                     {rendered}"
                );
            }
        }
    }

    // None of those requests reached a handler: no job was written, and the control job is
    // untouched by any of it.
    let held_after = stored_jobs(&emulator);
    assert_eq!(
        held_after, held_before,
        "a refused call must persist no job, expected {held_before:?}, got {held_after:?}"
    );
    let (status, fetched) = emulator
        .send("GET", &job_path(&live_domain, &control_job), None)
        .await;
    assert_eq!(
        (status, string_at(&fetched, "jobId").as_str()),
        (200, control_job.as_str()),
        "the control job must still be readable, got {status} with {fetched}"
    );
}

#[tokio::test]
async fn a_uri_value_outside_its_shape_is_refused_without_the_value() {
    let emulator = Emulator::new("us-east-2");
    let domain_id = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-runtime-labels" }))
            .await,
        "domainId",
    );

    // The clause this endpoint states: the framework's own envelope and requirement, with
    // the member named and the VALUE withheld. Written out here rather than rendered
    // through the service's own helper, so the suite pins the text a client matches on.
    let expected = format!(
        "1 validation error detected: Value at 'jobId' failed to satisfy constraint: \
         Member must have length less than or equal to {MAX_JOB_ID_LEN}"
    );

    // One row per way a `jobId` can be longer than the modelled maximum: one character
    // past it, the form the corpus recorded, and a caller-sized value.
    let rows: Vec<(String, String)> = vec![
        (
            "one character past the modelled maximum".to_string(),
            "j".repeat(MAX_JOB_ID_LEN + 1),
        ),
        (
            "a named id past the modelled maximum".to_string(),
            format!("sim2real-probe-job-{}", "a".repeat(18)),
        ),
        (
            "a caller-sized value".to_string(),
            "9".repeat(32 * MAX_JOB_ID_LEN),
        ),
    ];

    for (case, job_id) in &rows {
        let (status, refused) = emulator
            .send("GET", &job_path(&domain_id, job_id), None)
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST:?}, got {status} with {refused}"
        );
        let stated = detail(case, &refused);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        assert!(
            !stated.contains(job_id.as_str()),
            "case {case:?}: the rejected value must be withheld, got {stated:?}"
        );
        // The response's size is fixed by the service rather than by the request.
        assert!(
            refused.to_string().len() <= 2 * expected.len(),
            "case {case:?}: the refusal must not be sized by the request, got {} bytes",
            refused.to_string().len()
        );
    }

    // The other side of the same bound: a `jobId` AT the modelled maximum passes the
    // endpoint's judgement and reaches the lookup behind it, which answers for the resource.
    let at_the_bound = "k".repeat(MAX_JOB_ID_LEN);
    let (status, answered) = emulator
        .send("GET", &job_path(&domain_id, &at_the_bound), None)
        .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        NOT_FOUND,
        "case \"a jobId at the modelled maximum\": expected the lookup's own answer \
         {NOT_FOUND:?}, got {status} with {answered}"
    );
}

/// A `StartPatientInsightsJob` body whose output location is `s3_output_path`, carrying
/// `client_token` so a refusal is asserted for a request that carries that member too.
fn body_with_output(s3_output_path: &str, client_token: &str) -> Value {
    let mut body = minimal_body();
    body["outputDataConfig"] = json!({ "s3OutputPath": s3_output_path });
    body["clientToken"] = json!(client_token);
    body
}

/// An `s3://` URI of exactly `len` characters, built on a bucket the modelled pattern
/// allows and padded in its key.
fn s3_uri_of_length(len: usize) -> String {
    let prefix = "s3://clinic-output/";
    let mut uri = prefix.to_string();
    while uri.chars().count() < len {
        uri.push('k');
    }
    uri
}

#[tokio::test]
async fn a_body_value_outside_its_shape_is_refused_with_one_fixed_sentence() {
    let emulator = Emulator::new("eu-west-1");
    let domain_id = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-output-validation" }))
            .await,
        "domainId",
    );

    // One accepted start first, so every refusal below is asserted against a store that
    // already holds a record rather than against an empty one.
    let (status, accepted) = emulator
        .send(
            "POST",
            &start_path(&domain_id),
            Some(&body_with_output("s3://clinic-output/insights/", "token-accepted")),
        )
        .await;
    assert_eq!(
        status, 200,
        "the control start must be accepted, got {status} with {accepted}"
    );
    let before = stored_jobs(&emulator);

    // The rows span the MEMBERS of the body a value can be refused at and the ways it can
    // be refused, so the one sentence is asserted over the class rather than over one
    // member. The output-location rows come from `S3Uri`'s own rules
    // (`smithy_query(query="shape",shape="S3Uri,OutputDataConfig")`: `@length max 1024`,
    // pattern `^s3://[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9](/.*)?$` — an `s3://` scheme and a
    // bucket of 3 to 63 characters of lowercase letters and digits, which dots and hyphens
    // may appear inside but not at either end), including each published bound and one
    // character past it; the `encounterReason` rows come from that member's own
    // (`@length 1..256`, pattern `^[a-zA-Z0-9 .,-]+$`, on the `@sensitive`
    // `SensitiveNonEmptyString`), likewise at its bound and past it.
    let mut refused_rows: Vec<(String, Value)> = vec![
        ("not a URI at all".to_string(), body_with_output("not-an-s3-uri", "token-refused")),
        (
            "another scheme".to_string(),
            body_with_output("https://clinic-output/insights/", "token-refused"),
        ),
        (
            "the scheme alone".to_string(),
            body_with_output("s3://", "token-refused"),
        ),
        (
            "a bucket one character short of the published minimum".to_string(),
            body_with_output("s3://ab", "token-refused"),
        ),
        (
            "a bucket one character past the published maximum".to_string(),
            body_with_output(&format!("s3://{}", "b".repeat(64)), "token-refused"),
        ),
        (
            "an uppercase bucket".to_string(),
            body_with_output("s3://Clinic-Output/insights/", "token-refused"),
        ),
        (
            "a bucket ending in a separator character".to_string(),
            body_with_output("s3://clinic-output./insights/", "token-refused"),
        ),
        (
            "one character past the modelled length bound".to_string(),
            body_with_output(&s3_uri_of_length(MAX_S3_URI_LEN + 1), "token-refused"),
        ),
        (
            "an empty output location".to_string(),
            body_with_output("", "token-refused"),
        ),
    ];
    for (case, reason) in [
        (
            "a sensitive encounter reason one character past its modelled maximum",
            "a".repeat(MAX_ENCOUNTER_REASON_LEN + 1),
        ),
        (
            "a sensitive encounter reason far past its modelled maximum",
            format!("Chief complaint {}", "x".repeat(4 * MAX_ENCOUNTER_REASON_LEN)),
        ),
        (
            "a sensitive encounter reason short of its modelled minimum",
            String::new(),
        ),
    ] {
        let mut body = minimal_body();
        body["encounterContext"] = json!({ "encounterReason": reason });
        refused_rows.push((case.to_string(), body));
    }
    // The other side of the collapse rule: a body that names NO sensitive member is not
    // this endpoint's to word, so a `@required` member left out keeps the wording every
    // other request of this service is refused with — the framework's own absent-member
    // clause, which names the member so a caller can fix the request.
    let mut left_to_the_service: Vec<(String, Value)> = Vec::new();
    for member in ["inputDataConfig", "userContext", "outputDataConfig"] {
        let mut body = minimal_body();
        body.as_object_mut()
            .expect("a JSON object body")
            .remove(member);
        left_to_the_service.push((member.to_string(), body));
    }

    for (case, body) in &refused_rows {
        // Twice with the SAME body: a refused request binds nothing, so the retry is
        // refused in exactly the same words rather than answered with a job.
        for attempt in ["first attempt", "retry of the same request"] {
            let (status, refused) = emulator
                .send("POST", &start_path(&domain_id), Some(body))
                .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                INVALID_REQUEST,
                "case {case:?} ({attempt}): expected {INVALID_REQUEST:?}, got {status} \
                 with {refused}"
            );
            let stated = detail(case, &refused);
            assert_eq!(
                stated, REQUEST_VALIDATION_FAILED_MESSAGE,
                "case {case:?} ({attempt}): expected the endpoint's fixed sentence \
                 {REQUEST_VALIDATION_FAILED_MESSAGE:?}, got {stated:?}"
            );
            // Neither the member that was at fault nor the value it held: the body of this
            // endpoint carries the model's `@sensitive` clinical free text.
            let rendered = refused.to_string();
            for member in [
                "encounterReason",
                "encounterContext",
                "s3OutputPath",
                "patientId",
                "userId",
            ] {
                assert!(
                    !rendered.contains(member),
                    "case {case:?} ({attempt}): the refusal must name no member of the \
                     body, got {rendered}"
                );
            }
        }
        let after = stored_jobs(&emulator);
        assert_eq!(
            after, before,
            "case {case:?}: a refused start must persist no job, expected {before:?}, \
             got {after:?}"
        );
    }

    for (member, body) in &left_to_the_service {
        let case = format!("the required {member} left out");
        let (status, refused) = emulator
            .send("POST", &start_path(&domain_id), Some(body))
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST:?}, got {status} with {refused}"
        );
        let stated = detail(&case, &refused);
        assert_eq!(
            stated,
            ::aws_smithy_schema_server::missing_member_message(member),
            "case {case:?}: expected the framework's own absent-member clause, got \
             {stated:?}"
        );
        let after = stored_jobs(&emulator);
        assert_eq!(
            after, before,
            "case {case:?}: a refused start must persist no job, expected {before:?}, \
             got {after:?}"
        );
    }

    // The refusals above persisted nothing, so a VALID request presenting the token they
    // carried is simply a new job.
    let (status, started) = emulator
        .send(
            "POST",
            &start_path(&domain_id),
            Some(&body_with_output("s3://clinic-output/after/", "token-refused")),
        )
        .await;
    assert_eq!(
        status, 200,
        "a valid request reusing the refused token must be accepted, got {status} with \
         {started}"
    );
    let job_id = string_at(&started, "jobId");
    let (status, fetched) = emulator
        .send("GET", &job_path(&domain_id, &job_id), None)
        .await;
    assert_eq!(
        (status, string_at(&fetched, "jobId").as_str()),
        (200, job_id.as_str()),
        "the job that request started must be readable, got {status} with {fetched}"
    );

    // The other side of the same rules: every value the shapes DO allow is accepted — the
    // published bucket-name bounds, the characters allowed inside a bucket name, a bare
    // bucket with no key, a URI at exactly the modelled length bound, and an encounter
    // reason at each end of its own bound.
    let mut accepted_rows: Vec<(String, Value)> = vec![
        (
            "a bucket at the published minimum".to_string(),
            body_with_output("s3://abc", "token-accepted-min"),
        ),
        (
            "a bucket at the published maximum".to_string(),
            body_with_output(&format!("s3://{}", "b".repeat(63)), "token-accepted-max"),
        ),
        (
            "dots and hyphens inside the bucket name".to_string(),
            body_with_output("s3://clinic.out-put9/insights/", "token-accepted-dots"),
        ),
        (
            "a key path of several segments".to_string(),
            body_with_output(
                "s3://clinic-output/2026/01/insights/run.json",
                "token-accepted-key",
            ),
        ),
        (
            "exactly the modelled length bound".to_string(),
            body_with_output(&s3_uri_of_length(MAX_S3_URI_LEN), "token-accepted-len"),
        ),
    ];
    for (case, reason) in [
        (
            "an encounter reason at its modelled minimum",
            "a".to_string(),
        ),
        (
            "an encounter reason at its modelled maximum",
            "b".repeat(MAX_ENCOUNTER_REASON_LEN),
        ),
        (
            "an encounter reason of every character class the pattern admits",
            "Annual check-up, fasting 12h. Patient 42".to_string(),
        ),
    ] {
        let mut body = minimal_body();
        body["encounterContext"] = json!({ "encounterReason": reason });
        accepted_rows.push((case.to_string(), body));
    }

    for (case, body) in &accepted_rows {
        let (status, started) = emulator
            .send("POST", &start_path(&domain_id), Some(body))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a value every shape allows must be accepted, got {status} \
             with {started}"
        );
        let (status, read_back) = emulator
            .send(
                "GET",
                &job_path(&domain_id, &string_at(&started, "jobId")),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job that request started must be readable, got {status} \
             with {read_back}"
        );
        assert_eq!(
            read_back["encounterContext"], body["encounterContext"],
            "case {case:?}: the stored job must report the encounter context the request \
             carried, got {read_back}"
        );
        assert_eq!(
            read_back["outputDataConfig"], body["outputDataConfig"],
            "case {case:?}: the stored job must report the configured location, got \
             {read_back}"
        );
    }
}

#[tokio::test]
async fn a_job_that_resolves_to_nothing_is_named_by_the_arn_it_would_hold() {
    let emulator = Emulator::new("ap-south-1");
    let created = emulator
        .create_domain(&json!({ "name": "clinic-job-lookup" }))
        .await;
    let domain_id = string_at(&created, "domainId");
    let domain_arn = string_at(&created, "arn");

    // A real job in the domain, and one in a SIBLING domain, so a jobId that exists
    // somewhere else is a row of its own.
    let (status, started) = emulator
        .send("POST", &start_path(&domain_id), Some(&minimal_body()))
        .await;
    assert_eq!(status, 200, "the control start got {status} with {started}");
    let job_id = string_at(&started, "jobId");

    let sibling = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-job-sibling" }))
            .await,
        "domainId",
    );
    let (status, elsewhere) = emulator
        .send("POST", &start_path(&sibling), Some(&minimal_body()))
        .await;
    assert_eq!(status, 200, "the sibling start got {status} with {elsewhere}");
    let sibling_job = string_at(&elsewhere, "jobId");

    // `JobId` is `@length 1..36` (`smithy_query(query="shape",shape="JobId")`), so the
    // rows span both ends of that bound as well as an id this service minted under
    // another domain.
    let rows: Vec<(String, String)> = vec![
        ("a one-character jobId".to_string(), "x".to_string()),
        (
            "a jobId at the longest modelled length".to_string(),
            "0".repeat(MAX_JOB_ID_LEN),
        ),
        (
            "a named jobId nothing minted".to_string(),
            "fake-job-000000".to_string(),
        ),
        (
            "a jobId minted under a sibling domain".to_string(),
            sibling_job.clone(),
        ),
    ];

    for (case, requested) in &rows {
        let (status, refused) = emulator
            .send("GET", &job_path(&domain_id, requested), None)
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            NOT_FOUND,
            "case {case:?} ({requested}): expected {NOT_FOUND:?}, got {status} with \
             {refused}"
        );
        let stated = detail(case, &refused);
        let expected = format!(
            "Job {} does not exist.",
            state::patient_insights_job_arn(&domain_arn, requested)
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The job that does exist is unaffected by any of those lookups.
    let (status, fetched) = emulator
        .send("GET", &job_path(&domain_id, &job_id), None)
        .await;
    assert_eq!(
        (status, string_at(&fetched, "jobId").as_str()),
        (200, job_id.as_str()),
        "the real job must stay readable, got {status} with {fetched}"
    );
}

/// `n` input sources, each a valid `S3Uri`
/// (`smithy_query(query="shape",shape="S3Source,S3Uri")`: `uri` is `@required`, `@length max
/// 1024`, pattern `^s3://[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9](/.*)?$`), so the COUNT is the
/// only thing a row varies.
fn input_sources(n: usize) -> Value {
    Value::Array(
        (0..n)
            .map(|index| json!({ "uri": format!("s3://clinic-input/chart-{index}.json") }))
            .collect(),
    )
}

/// A `StartPatientInsightsJob` body whose `inputDataConfig` is `input_config`, carrying
/// `client_token` so a refusal is asserted for a request that carries that member too.
fn body_with_input(input_config: Value, client_token: &str) -> Value {
    let mut body = minimal_body();
    body["inputDataConfig"] = input_config;
    body["clientToken"] = json!(client_token);
    body
}

#[tokio::test]
async fn an_over_limit_input_source_list_is_refused_with_that_bounds_own_sentence() {
    let emulator = Emulator::new("us-east-2");
    let domain_id = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-input-sources" }))
            .await,
        "domainId",
    );

    // One accepted start first, so every refusal below is asserted against a store that
    // already holds a record rather than against an empty one.
    let (status, accepted) = emulator
        .send(
            "POST",
            &start_path(&domain_id),
            Some(&body_with_input(
                json!({ "s3Sources": input_sources(1) }),
                "token-sources-accepted",
            )),
        )
        .await;
    assert_eq!(
        status, 200,
        "the control start must be accepted, got {status} with {accepted}"
    );
    let before = stored_jobs(&emulator);

    // The rows differ along the COUNT submitted — one past the modelled maximum, two past
    // it, twice it and far past it — because that count is what the sentence names and what
    // the bound is compared against.
    let over_limit = [
        MAX_INSIGHTS_INPUT_S3_SOURCES + 1,
        MAX_INSIGHTS_INPUT_S3_SOURCES + 2,
        2 * MAX_INSIGHTS_INPUT_S3_SOURCES,
        4 * MAX_INSIGHTS_INPUT_S3_SOURCES + 3,
    ];

    for count in over_limit {
        let case = format!("{count} input sources");
        let sources = input_sources(count);
        let body = body_with_input(
            json!({ "s3Sources": sources.clone() }),
            "token-sources-refused",
        );
        // Twice with the SAME body: a refused request binds nothing, so the retry is
        // refused in exactly the same words rather than answered with a job.
        for attempt in ["first attempt", "retry of the same request"] {
            let (status, refused) = emulator
                .send("POST", &start_path(&domain_id), Some(&body))
                .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                INVALID_REQUEST,
                "case {case:?} ({attempt}): expected {INVALID_REQUEST:?}, got {status} with \
                 {refused}"
            );
            // The sentence AWS states for this bound: the job-type word of the
            // `insightsType` the request carried (`PRE_VISIT` here), the modelled limit and
            // the count submitted.
            let expected = format!(
                "A previsit job accepts at most {MAX_INSIGHTS_INPUT_S3_SOURCES} s3Sources, \
                 but {count} were provided."
            );
            let stated = detail(&case, &refused);
            assert_eq!(
                stated, expected,
                "case {case:?} ({attempt}): expected {expected:?}, got {stated:?}"
            );
            // Neither the wire member path nor the generic constraint clause nor any
            // rendering of the rejected list: AWS states this bound in its own words and
            // discloses nothing the request carried beyond the count.
            let rendered = refused.to_string();
            for forbidden in [
                "inputDataConfig",
                "validation error detected",
                "failed to satisfy constraint",
                "items",
                "clinic-input",
            ] {
                assert!(
                    !rendered.contains(forbidden),
                    "case {case:?} ({attempt}): the refusal must not state {forbidden:?}, \
                     got {rendered}"
                );
            }
            // The response's size is fixed by the service rather than by the request, which
            // submitted every one of those sources.
            assert!(
                rendered.len() <= 2 * expected.len(),
                "case {case:?} ({attempt}): the refusal must not be sized by the request, \
                 got {} bytes",
                rendered.len()
            );
        }
        let after = stored_jobs(&emulator);
        assert_eq!(
            after, before,
            "case {case:?}: a refused start must persist no job, expected {before:?}, got \
             {after:?}"
        );
    }

    // The other side of the same bound: every count the member DOES allow is accepted, and
    // the job reports the sources it was started with. The rows span an input config with no
    // list at all, an empty one, one source, one short of the maximum and the maximum
    // itself.
    let mut accepted_rows: Vec<(String, Value)> = vec![(
        "no s3Sources member at all".to_string(),
        json!({}),
    )];
    for count in [
        0,
        1,
        MAX_INSIGHTS_INPUT_S3_SOURCES - 1,
        MAX_INSIGHTS_INPUT_S3_SOURCES,
    ] {
        accepted_rows.push((
            format!("{count} input sources"),
            json!({ "s3Sources": input_sources(count) }),
        ));
    }

    for (case, input_config) in &accepted_rows {
        let body = body_with_input(input_config.clone(), &format!("token-{case}"));
        let (status, started) = emulator
            .send("POST", &start_path(&domain_id), Some(&body))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a count within the modelled maximum must be accepted, got \
             {status} with {started}"
        );
        let (status, read_back) = emulator
            .send(
                "GET",
                &job_path(&domain_id, &string_at(&started, "jobId")),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job that request started must be readable, got {status} with \
             {read_back}"
        );
        assert_eq!(
            read_back["inputDataConfig"], body["inputDataConfig"],
            "case {case:?}: the stored job must report the input sources the request \
             carried, got {read_back}"
        );
    }
}

/// RULE: the sentence that bound is refused with names the KIND of job the request asked
/// for, the limit the member declares and the count submitted — the job-type word being the
/// modelled `insightsType` in lower case with the separators between its words removed.
///
/// Pinned against literals, because the TEXT is the requirement a client matches on, and
/// driven over the whole modelled `InsightsType` catalog plus a value of the form the model
/// may add, so no row is keyed to one enum value.
#[test]
fn the_over_limit_sources_sentence_names_the_job_type_the_limit_and_the_count() {
    // The recorded sentence, and the same template at other limits and counts: the fixed
    // text never moves and each value is interpolated where the recording carries it.
    for (case, insights_type, limit, provided, expected) in [
        (
            "the recorded refusal",
            "PRE_VISIT",
            10,
            11,
            "A previsit job accepts at most 10 s3Sources, but 11 were provided.",
        ),
        (
            "a larger submitted count",
            "PRE_VISIT",
            10,
            41,
            "A previsit job accepts at most 10 s3Sources, but 41 were provided.",
        ),
        (
            "another limit",
            "PRE_VISIT",
            3,
            4,
            "A previsit job accepts at most 3 s3Sources, but 4 were provided.",
        ),
        (
            "a job type of three words",
            "POST_VISIT_FOLLOW_UP",
            10,
            12,
            "A postvisitfollowup job accepts at most 10 s3Sources, but 12 were provided.",
        ),
    ] {
        let stated = insights_sources_over_limit_message(insights_type, limit, provided);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The catalog the word is derived from is the model's own (`INSIGHTS_TYPE_VALUES`), so a
    // value the model adds is named for itself rather than as the one value recorded today.
    for insights_type in INSIGHTS_TYPE_VALUES {
        let word = insights_job_type_word(insights_type);
        assert!(
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
            "case {insights_type:?}: the job-type word must be the modelled value in lower \
             case with its separators removed, got {word:?}"
        );
        let stated = insights_sources_over_limit_message(
            insights_type,
            MAX_INSIGHTS_INPUT_S3_SOURCES,
            MAX_INSIGHTS_INPUT_S3_SOURCES + 1,
        );
        assert!(
            stated.starts_with(&format!("A {word} job accepts at most ")),
            "case {insights_type:?}: the sentence must name that job type, got {stated:?}"
        );
    }
}

/// RULE: every sentence this endpoint fixes is AWS's own, character for character — the
/// TEXT is what a client matches on, so each is pinned here against a literal rather than
/// only against the constant the service builds it from.
///
/// Source: the sentences the corpus recorded for this endpoint. A terminal period is part
/// of a sentence that has one and absent from one that does not, which is the whole of the
/// difference a client sees.
#[test]
fn the_endpoints_fixed_sentences_are_the_ones_aws_states() {
    for (case, stated, expected) in [
        (
            "a value that is not a domain id",
            DOMAIN_NOT_VALID_MESSAGE,
            "Domain is not valid.",
        ),
        (
            "a domain id that resolves to nothing for this account",
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            "Domain cannot be found for this account.",
        ),
        (
            "a value of the request body outside its shape",
            REQUEST_VALIDATION_FAILED_MESSAGE,
            "Request validation failed",
        ),
        (
            "a FHIR endpoint naming a data store that does not exist",
            DATASTORE_NOT_FOUND_MESSAGE,
            "HealthLake datastore not found.",
        ),
    ] {
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE: the authorization layer asks TWO questions and states a sentence of its own for
/// each — a value that is not a domain id at all takes the not-a-domain sentence on both
/// paths, a value that IS a domain id and names a domain this account cannot reach now takes
/// the account-scoped sentence on both, and one that IS a domain id no domain of this service
/// was ever allocated under takes the account-scoped sentence on the read path and the
/// not-a-domain sentence on the path that would start a job under it — and the control-plane
/// read of the very same id keeps the modelled `ResourceNotFoundException` that names it.
///
/// Driven over BOTH operations of the endpoint, and with a job this service really started,
/// so the read addressed at the gone domain names a job that did exist: the refusal is about
/// the domain, not about the job.
#[tokio::test]
async fn each_authorizer_question_states_its_own_sentence() {
    let emulator = Emulator::new("us-west-2");

    // A domain of this account with a job under it, read back while the domain lives, then
    // deleted and purged: the id stays well formed and stops resolving.
    let deleted = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-runtime-deleted" }))
            .await,
        "domainId",
    );
    let (status, started) = emulator
        .send("POST", &start_path(&deleted), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case \"a start under the live domain\": expected 200, got {status} with {started}"
    );
    let job_id = string_at(&started, "jobId");
    let (status, read) = emulator
        .send("GET", &job_path(&deleted, &job_id), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"the job while its domain lives\": expected 200, got {status} with {read}"
    );

    let (status, body) = emulator
        .send("DELETE", &format!("/domain/{deleted}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} with {body}"
    );
    poll_until_unheld(&emulator, &deleted).await;

    // The control-plane surface keeps its own answer for the same id: the modelled 404,
    // which DOES name the domain that is gone.
    let (status, refused) = emulator
        .send("GET", &format!("/domain/{deleted}"), None)
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        NOT_FOUND,
        "case \"GetDomain for the deleted domain\": expected {NOT_FOUND:?}, got {status} with \
         {refused}"
    );
    let stated = detail("GetDomain for the deleted domain", &refused);
    let expected = domain_not_found_message(&deleted);
    assert_eq!(
        stated, expected,
        "case \"GetDomain for the deleted domain\": expected {expected:?}, got {stated:?}"
    );

    // One row per class, each with the sentence that class earns on the read path and on the
    // start path: two ways of being no domain id at all, and two ways of being one that
    // resolves to nothing here.
    let rows: Vec<(&str, String, &str, &str)> = vec![
        (
            "a foreign prefix inside the modelled length",
            format!("res-{}", "0".repeat(17)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "one character below the shortest modelled length",
            format!("dom-{}", "a".repeat(15)),
            DOMAIN_NOT_VALID_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a well-formed id this service never allocated",
            unallocated_domain_id("hai-", '7', 22),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a well-formed id whose domain has been deleted",
            deleted.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
    ];

    for (row, domain_id, read_sentence, start_sentence) in &rows {
        for (operation, method, path, body, sentence) in [
            (
                "GetPatientInsightsJob",
                "GET",
                job_path(domain_id, &job_id),
                None,
                *read_sentence,
            ),
            (
                "StartPatientInsightsJob",
                "POST",
                start_path(domain_id),
                Some(minimal_body()),
                *start_sentence,
            ),
        ] {
            let case = format!("{operation}: {row} ({domain_id})");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, sentence,
                "case {case:?}: expected the sentence this class earns, {sentence:?}, got \
                 {stated:?}"
            );
            // Neither identifier the request carried may appear anywhere in the refusal: a
            // sentence that named one would make the refusal an existence oracle.
            let rendered = refused.to_string();
            for (what, value) in [("the domain id", domain_id.as_str()), ("the job id", &job_id)] {
                assert!(
                    !rendered.contains(value),
                    "case {case:?}: {what} must not appear in the refusal, got {rendered}"
                );
            }
        }
    }
}

/// Whether this service's own allocation ledger holds `domain_id` — the record of every id a
/// domain of this service was allocated under
/// (`state::ComAmazonawsConnecthealthConnecthealthState::has_allocated_domain`), which is the
/// one input the wording of an unresolvable id turns on.
fn allocated_in_ledger(emulator: &Emulator, domain_id: &str) -> bool {
    let store = state::service_state(&**emulator.engine()).expect("this service's own store");
    let store = store.lock();
    store.has_allocated_domain(domain_id)
}

/// RULE: which of the layer's two sentences an id INSIDE `DomainId`'s shape earns is decided
/// by this service's own allocation history and by the path called, never by the shape of the
/// value: the start path — the call that would write a job UNDER the domain — states the
/// account-scoped sentence only for an id this service really allocated a domain under, and
/// otherwise states that the id names no domain of this service, while the read path states
/// the account-scoped sentence for every id that resolves to nothing.
///
/// The rows span the id's HISTORY (never allocated, allocated here and no longer held,
/// allocated in another Region) and, within the never-allocated class, the id's FORM (both
/// modelled prefixes, both ends of the modelled `@length`, digits and letters, and one of the
/// very same prefix and length as an id this service really allocated). Each row's claimed
/// class is checked against the ledger itself first, so no row quietly asserts the rule for
/// the wrong class.
#[tokio::test]
async fn an_unresolvable_domain_is_worded_by_this_services_allocation_history() {
    let home = "us-east-1";
    let elsewhere = "ap-southeast-2";
    let emulator = Emulator::new(home);

    // The positive control: a live domain of this Region with a job under it, so every
    // refusal below is answered by a service that does hold domains and does serve these
    // operations, and the job is there to prove a refused call left it alone.
    let live = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-insights-live" }))
            .await,
        "domainId",
    );
    let (status, started) = emulator
        .send("POST", &start_path(&live), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case \"the control start\": expected 200, got {status} with {started}"
    );
    let control_job = string_at(&started, "jobId");

    // An id this service really allocated and can no longer reach: created here, deleted,
    // and waited for by LOOKING until this Region holds no record under it.
    let purged = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-insights-purged" }))
            .await,
        "domainId",
    );
    let (status, deleted) = emulator
        .send("DELETE", &format!("/domain/{purged}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} with {deleted}"
    );
    poll_until_unheld(&emulator, &purged).await;

    // And one it allocated in ANOTHER Region, which resolves through that Region's endpoint
    // and nowhere else.
    let abroad = string_at(
        &emulator
            .create_domain_in(elsewhere, &json!({ "name": "clinic-insights-abroad" }))
            .await,
        "domainId",
    );

    // An id of the very same prefix and length as one this service allocated, so a row
    // proves the sentence is chosen by the ledger rather than by the shape of the value.
    let twin_of_purged = unallocated_domain_id(&purged[..4], 'x', purged.chars().count());
    assert_ne!(
        twin_of_purged, purged,
        "the twin row must be a DIFFERENT id from the one this service allocated"
    );

    // One row per id: whether the ledger holds it, then the sentence it earns on the read
    // path and on the start path.
    let rows: Vec<(String, String, bool, &str, &str)> = vec![
        (
            "never allocated, at the shortest modelled length".to_string(),
            unallocated_domain_id("dom-", 'b', 20),
            false,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "never allocated, at the longest modelled length".to_string(),
            unallocated_domain_id("dom-", 'y', 25),
            false,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "never allocated, of the other modelled prefix".to_string(),
            unallocated_domain_id("hai-", '5', 23),
            false,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "never allocated, of digits throughout".to_string(),
            unallocated_domain_id("dom-", '3', 24),
            false,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "never allocated, of the same prefix and length as an allocated id".to_string(),
            twin_of_purged.clone(),
            false,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "allocated here and no longer held".to_string(),
            purged.clone(),
            true,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "allocated in another Region, live there".to_string(),
            abroad.clone(),
            true,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
    ];

    for (row, domain_id, in_ledger, read_sentence, start_sentence) in &rows {
        let held = allocated_in_ledger(&emulator, domain_id);
        assert_eq!(
            held, *in_ledger,
            "case {row:?} ({domain_id}): expected this service's allocation ledger to hold \
             it={in_ledger}, got {held}"
        );

        for (operation, method, path, body, sentence) in [
            (
                "GetPatientInsightsJob",
                "GET",
                job_path(domain_id, WELL_FORMED_JOB_ID),
                None,
                *read_sentence,
            ),
            (
                "StartPatientInsightsJob",
                "POST",
                start_path(domain_id),
                Some(minimal_body()),
                *start_sentence,
            ),
        ] {
            let case = format!("{operation}: {row} ({domain_id})");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, sentence,
                "case {case:?}: expected the sentence this class earns on this path, \
                 {sentence:?}, got {stated:?}"
            );
            // Whichever sentence it is, nothing read off the request appears in it: a
            // refusal that named the id would tell a caller which ids this service holds.
            let rendered = refused.to_string();
            for (member, value) in [
                ("domainId", domain_id.as_str()),
                ("jobId", WELL_FORMED_JOB_ID),
            ] {
                assert!(
                    !rendered.contains(value),
                    "case {case:?}: the refusal must not echo the request's {member}, got \
                     {rendered}"
                );
            }
        }
    }

    // The control is untouched by any of those refusals: the live domain still accepts a
    // start, and the job the first one wrote is still readable under it.
    let (status, again) = emulator
        .send("POST", &start_path(&live), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case \"a start under the live domain after the refusals\": expected 200, got {status} \
         with {again}"
    );
    let (status, fetched) = emulator
        .send("GET", &job_path(&live, &control_job), None)
        .await;
    assert_eq!(
        (status, string_at(&fetched, "jobId").as_str()),
        (200, control_job.as_str()),
        "case \"the control job after the refusals\": expected it to still be readable, got \
         {status} with {fetched}"
    );
}

/// The two prefixes the modelled `DomainId` pattern lists, and the characters it admits
/// after one: `^(hai-|dom-)[a-z0-9]+$`
/// (`smithy_query(query="shape",shape="DomainId",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`).
const DOMAIN_ID_PREFIXES: [&str; 2] = ["hai-", "dom-"];

/// The MODELLED length bound of `DomainId`, both ends, in characters: `@length(min: 20,
/// max: 25)` (same query).
const MIN_DOMAIN_ID_LEN: usize = 20;
const MAX_DOMAIN_ID_LEN: usize = 25;

/// How many ids the generator below draws: bounded, so the suite's cost is fixed while the
/// ids it asserts the rule over are not the ones a reader of this file picked.
const DRAWN_DOMAIN_IDS: usize = 24;

/// The generator's seed, fixed so a failing draw is reproducible, and named in every
/// assertion of the drawn case. Thirty-two bytes, the width the generator's RNG takes.
const DOMAIN_ID_SEED: &str = "connecthealth-runtime-domain-id0";

/// The ways a drawn value can sit relative to `DomainId`'s own rules: inside the shape, or
/// outside exactly one of its rules — below the shortest modelled length, above the longest,
/// of a prefix the pattern does not list, and carrying a character outside the class the
/// pattern admits.
const DOMAIN_ID_MUTATIONS: usize = 5;

/// The characters the modelled pattern admits after the prefix.
fn domain_id_suffix_alphabet() -> Vec<char> {
    ('a'..='z').chain('0'..='9').collect()
}

/// `prefix` followed by `suffix`, stepped out of ONE rule of `DomainId`'s shape by
/// `mutation`: `0` leaves the id inside the shape, and each other value breaks a single rule
/// while keeping the rest satisfied, so a refusal cannot be right for the wrong reason.
fn mutated_domain_id(prefix: &str, suffix: &str, mutation: usize) -> String {
    let inside = format!("{prefix}{suffix}");
    match mutation {
        0 => inside,
        // One character below the shortest modelled length, still of a listed prefix and of
        // admitted characters throughout.
        1 => inside.chars().take(MIN_DOMAIN_ID_LEN - 1).collect(),
        // One character above the longest, by the same characters the pattern admits.
        2 => {
            let mut over = inside;
            while over.chars().count() <= MAX_DOMAIN_ID_LEN {
                over.push('z');
            }
            over
        }
        // A prefix the pattern does not list, at a length inside the modelled bound.
        3 => format!("res-{suffix}"),
        // A character outside the class the pattern admits, at the same length.
        _ => {
            let mut outside = inside;
            outside.pop();
            outside.push('Z');
            outside
        }
    }
}

/// Whether `value` satisfies what the model declares for `DomainId`: within
/// [`MIN_DOMAIN_ID_LEN`]..=[`MAX_DOMAIN_ID_LEN`] characters, a listed prefix, and at least
/// one character of the admitted class after it.
///
/// Spelled out here from the model rather than asked of the service, so the CLASS a drawn
/// case belongs to is established independently of the layer this suite asserts — the layer
/// reads the same rules off the same shape in
/// `crate::service::authorizer_refusal::within_domain_id_shape`, which is the predicate to
/// keep this one in step with should the model's bound or pattern ever change.
fn within_modelled_domain_id(value: &str) -> bool {
    let characters = value.chars().count();
    if !(MIN_DOMAIN_ID_LEN..=MAX_DOMAIN_ID_LEN).contains(&characters) {
        return false;
    }
    let Some(rest) = DOMAIN_ID_PREFIXES
        .iter()
        .find_map(|prefix| value.strip_prefix(prefix))
    else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
}

/// The drawn cases: each a value to address the endpoint at and the mutation it was built
/// under. Nothing is written to disk — failure persistence is off and a case is a prefix, a
/// suffix and an index.
///
/// The prefix is drawn from the two the pattern lists, the suffix from the characters it
/// admits at every length the `@length` bound leaves for one, and the mutation from the ways
/// a value can sit outside a single rule of that shape.
fn drawn_domain_ids() -> Vec<(String, usize)> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        DOMAIN_ID_SEED.len(),
        32,
        "seed {DOMAIN_ID_SEED:?}: the generator's seed is 32 bytes, got {}",
        DOMAIN_ID_SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The case count is the caller's below, which draws one value tree per case;
            // what this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, DOMAIN_ID_SEED.as_bytes()),
    );

    let prefix_len = DOMAIN_ID_PREFIXES[0].len();
    // One suffix range serves both prefixes only while they are of one width, which is what
    // the modelled pattern lists today; a prefix of another width would need its own range,
    // and without this check a drawn id could fall outside the modelled `@length` while the
    // case claimed to be inside the shape.
    assert!(
        DOMAIN_ID_PREFIXES
            .iter()
            .all(|prefix| prefix.len() == prefix_len),
        "the modelled prefixes {DOMAIN_ID_PREFIXES:?} are not all {prefix_len} characters \
         wide, so one suffix range cannot serve them"
    );
    let strategy = (
        proptest::sample::select(DOMAIN_ID_PREFIXES.to_vec()),
        proptest::collection::vec(
            proptest::sample::select(domain_id_suffix_alphabet()),
            (MIN_DOMAIN_ID_LEN - prefix_len)..=(MAX_DOMAIN_ID_LEN - prefix_len),
        ),
        0..DOMAIN_ID_MUTATIONS,
    );
    (0..DRAWN_DOMAIN_IDS)
        .map(|case| {
            let (prefix, suffix, mutation) = strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {DOMAIN_ID_SEED:?}: case {case} could not be generated: {error}")
                })
                .current();
            let suffix: String = suffix.into_iter().collect();
            (mutated_domain_id(prefix, &suffix, mutation), mutation)
        })
        .collect()
}

/// RULE: on the READ path of this endpoint, which of the layer's two sentences a request
/// earns is decided by the ONE question of whether the value it names is a domain id as
/// `DomainId` declares one — a value inside that shape which resolves to no live domain of
/// this account takes the account-scoped sentence whatever its form and however it stopped
/// resolving, while a value outside any single rule of that shape takes the sentence that
/// says it names no domain of this service. The path that would START a job under the
/// domain keeps its own extra question, so an id no domain of this service was ever
/// allocated under takes the not-a-domain sentence there.
///
/// Asserted over GENERATED ids, because the rule is an invariant over a whole class of
/// values rather than a list of them: the draw RANGES over both modelled prefixes, every
/// length the `@length` bound leaves and the whole character class the pattern admits, and
/// over each single way out of that shape — of which the sweep asserts every one really was
/// drawn, the published bounds and both prefixes being pinned case by case by the tables
/// above. A domain this service really created and then deleted is asserted
/// beside them, so the read path's answer is shown to be the same for an id that never named
/// a domain and for one whose domain is gone — the two classes this endpoint must not
/// collapse onto one sentence. The drawn ids are checked against the model's own rules first,
/// and against this service's allocation ledger, so no case asserts the rule for a class it
/// is not in.
#[tokio::test]
async fn a_drawn_domain_id_is_worded_by_whether_it_names_a_domain_id_at_all() {
    let emulator = Emulator::new("us-west-2");

    // The positive control: a live domain of this Region with a job under it, so every
    // refusal below is answered by a service that does hold domains and does serve these
    // operations, and the job is there to prove the refusals wrote nothing.
    let live = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-drawn-live" }))
            .await,
        "domainId",
    );
    let (status, started) = emulator
        .send("POST", &start_path(&live), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case \"the control start\": expected 200, got {status} with {started}"
    );
    let control_job = string_at(&started, "jobId");
    let held_before = stored_jobs(&emulator);

    // An id this service really allocated and can no longer reach: created here, deleted,
    // and waited for by LOOKING until this Region holds no record under it.
    let purged = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-drawn-purged" }))
            .await,
        "domainId",
    );
    let (status, deleted) = emulator
        .send("DELETE", &format!("/domain/{purged}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} with {deleted}"
    );
    poll_until_unheld(&emulator, &purged).await;

    // Every drawn id, plus the id of the domain that is gone: for each, whether this
    // service's own ledger holds it, and the sentence the read path and the start path
    // state for it.
    let drawn = drawn_domain_ids();
    // The draw really covered every way a value can sit relative to the modelled shape: a
    // seed (or a generator) that stopped producing one of them would leave that class
    // unasserted while this test still passed.
    for mutation in 0..DOMAIN_ID_MUTATIONS {
        let drawn_for_mutation = drawn.iter().filter(|(_, drawn)| *drawn == mutation).count();
        assert!(
            drawn_for_mutation > 0,
            "seed {DOMAIN_ID_SEED:?}: mutation {mutation} was never drawn across \
             {DRAWN_DOMAIN_IDS} cases, so its class is unasserted"
        );
    }
    let mut cases: Vec<(String, String, bool)> = drawn
        .into_iter()
        .enumerate()
        .map(|(case, (domain_id, mutation))| {
            (
                format!("seed {DOMAIN_ID_SEED:?} drawn case {case} (mutation {mutation})"),
                domain_id,
                false,
            )
        })
        .collect();
    cases.push((
        "a domain this service created and deleted".to_string(),
        purged.clone(),
        true,
    ));

    for (row, domain_id, allocated) in &cases {
        let in_shape = within_modelled_domain_id(domain_id);
        let held = allocated_in_ledger(&emulator, domain_id);
        assert_eq!(
            held, *allocated,
            "case {row:?} ({domain_id}): expected this service's allocation ledger to hold \
             it={allocated}, got {held}"
        );
        if *allocated {
            assert!(
                in_shape,
                "case {row:?} ({domain_id}): an id this service minted is inside the modelled \
                 shape, got outside it"
            );
        }

        // The read path answers the account-scoped sentence for every id inside the shape
        // that resolves to nothing — never allocated or deleted alike — and the not-a-domain
        // sentence for every value outside it. The start path answers the account-scoped
        // sentence only for an id this service really allocated a domain under.
        let read_sentence = if in_shape {
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE
        } else {
            DOMAIN_NOT_VALID_MESSAGE
        };
        let start_sentence = if in_shape && *allocated {
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE
        } else {
            DOMAIN_NOT_VALID_MESSAGE
        };

        for (operation, method, path, body, sentence) in [
            (
                "GetPatientInsightsJob",
                "GET",
                job_path(domain_id, WELL_FORMED_JOB_ID),
                None,
                read_sentence,
            ),
            (
                "StartPatientInsightsJob",
                "POST",
                start_path(domain_id),
                Some(minimal_body()),
                start_sentence,
            ),
        ] {
            let case = format!("{operation}: {row} ({domain_id})");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, sentence,
                "case {case:?}: expected the sentence this class earns on this path, \
                 {sentence:?}, got {stated:?}"
            );
            // Whichever sentence it is, nothing read off the request appears in it: a
            // refusal that named the id would tell a caller which ids this service holds.
            let rendered = refused.to_string();
            for (member, value) in [
                ("domainId", domain_id.as_str()),
                ("jobId", WELL_FORMED_JOB_ID),
            ] {
                assert!(
                    !rendered.contains(value),
                    "case {case:?}: the refusal must not echo the request's {member}, got \
                     {rendered}"
                );
            }
        }
    }

    // None of those refusals wrote anything: the jobs this service holds are the ones it
    // held before the sweep, and the control job is still readable under its live domain.
    let held_after = stored_jobs(&emulator);
    assert_eq!(
        held_after, held_before,
        "case \"the store after the drawn refusals\": expected the jobs held before the \
         sweep, {held_before:?}, got {held_after:?}"
    );
    let (status, fetched) = emulator
        .send("GET", &job_path(&live, &control_job), None)
        .await;
    assert_eq!(
        (status, string_at(&fetched, "jobId").as_str()),
        (200, control_job.as_str()),
        "case \"the control job after the drawn refusals\": expected it to still be \
         readable, got {status} with {fetched}"
    );
}
