// SPDX-License-Identifier: CC0-1.0

//! The patient-insights RUNTIME endpoint addressed at a domain this account cannot reach
//! any more, with a job that really ran under it: the account-scoped refusal, end to end
//! over HTTP, beside the two surfaces that keep their own answers for the same id.
//!
//! RULE: on the host the model binds both patient-insights operations to
//! (`smithy_query(query="operation",operation="GetPatientInsightsJob,StartPatientInsightsJob",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
//! reports `endpoint.hostPrefix` `runtime.` on both), a `domainId` INSIDE what `DomainId`
//! declares (`@length 20..25`, `@pattern ^(hai-|dom-)[a-z0-9]+$`, same query) that this
//! account cannot reach from the Region it signed for is refused with the one FIXED
//! account-scoped sentence — nothing interpolated — on BOTH operations, whatever made the
//! id stop resolving and whatever the job it names has done; the sentence that says a value
//! is no domain id stays for a value OUTSIDE that shape. Neither identifier the request
//! carried appears in the refusal, so the answer is no oracle for the ids an account holds:
//! every account-scoped refusal of this endpoint is the same bytes.
//!
//! WHY a suite beside the parent's rows. The parent asserts the rule over the ways an id can
//! fail to resolve; this one adds the dimension the parent leaves out — what the addressed
//! JOB has done. A job that ran to its terminal status under the domain WHILE IT LIVED, and
//! is then read back after the domain's deletion completed, is still answered by the domain
//! question rather than out of the job record it would otherwise be served from, which is
//! the one case where a handler holding a complete answer could leak one. The two surfaces
//! that must NOT take this wording are asserted in the same run: the control-plane read of
//! the very same id keeps the modelled `ResourceNotFoundException` that NAMES the domain,
//! and the collection read keeps omitting it.
//!
//! The harness, the two routes, the job poller, the refusal readers and the purge poller are
//! the parent suite's and its siblings': one way of driving this service, not two.

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::service::authorizer_refusal::{
    DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE, DOMAIN_NOT_VALID_MESSAGE,
};
use service_com_amazonaws_connecthealth_connecthealth::service::error_detail::domain_not_found_message;

use super::{authorizer_detail, detail, poll_until_unheld, NOT_AUTHORIZED, NOT_FOUND};
use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};
use crate::patient_insights_job_lifecycle::{
    get_job, job_path, minimal_body, poll_until_terminal, start_path,
};

/// The Region every request of this suite is signed for unless a row says otherwise.
const HOME: &str = "us-west-2";

/// A second Region, whose domains resolve through its own endpoint and nowhere else.
const ELSEWHERE: &str = "eu-central-1";

/// A `jobId` inside the modelled bound (`JobId` is `@length 1..36`) that this service never
/// minted: the row that proves the refusal is about the domain and not about the job needs a
/// job the service could never answer for either.
const ABSENT_JOB_ID: &str = "11111111-2222-3333-4444-555555555555";

/// The modelled success status a patient-insights job that ran to completion reports
/// (`smithy_query(query="shape",shape="JobStatus",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
/// lists it among the values of `jobStatus`).
const SUCCEEDED: &str = "SUCCEEDED";

/// A domain of this account with one job STARTED under it: the pair every row below
/// addresses once the job has run to its end and the domain is gone. The job's completion is
/// waited for by the caller, which starts every job of the run before looking at any of them.
async fn domain_with_a_started_job(
    emulator: &Emulator,
    case: &str,
    name: &str,
) -> (String, String) {
    let domain_id = string_at(
        &emulator.create_domain(&json!({ "name": name })).await,
        "domainId",
    );
    let (status, started) = emulator
        .send("POST", &start_path(&domain_id), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the start under the live domain must be accepted, got {status} with \
         {started}"
    );
    (domain_id, string_at(&started, "jobId"))
}

/// The `domainId`s `ListDomains` reports for the signed Region, drawn as one page.
///
/// Read here rather than borrowed, because each suite of this target reads the collection
/// through its own small reader; this one only needs to know whether an id is reported.
async fn listed_domain_ids(emulator: &Emulator, case: &str) -> Vec<String> {
    let (status, page) = emulator.send("GET", "/domain", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListDomains must answer 200, got {status} with {page}"
    );
    page.get("domains")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: domains must be a list, got {page}"))
        .iter()
        .map(|summary| string_at(summary, "domainId"))
        .collect()
}

/// A `domainId` this account cannot reach from [`HOME`] is refused with the one fixed
/// account-scoped sentence on both operations of the runtime endpoint — however it stopped
/// resolving, and whatever the job it names has done — while a value outside `DomainId`'s
/// own shape keeps the sentence that says it names no domain; the control-plane surfaces
/// keep their own answers for the same id.
#[tokio::test]
async fn an_unreachable_domain_is_refused_with_the_account_scoped_sentence_on_both_paths() {
    let emulator = Emulator::new(HOME);

    // The positive control: a live domain of this Region whose job runs to completion, so
    // every refusal below is answered by a service that does hold domains, does serve these
    // operations and does complete their jobs.
    let (live, live_job) =
        domain_with_a_started_job(&emulator, "the live domain", "clinic-live").await;
    // And the subject: the same arrangement, deleted once its job had run to its end.
    let (gone, gone_job) =
        domain_with_a_started_job(&emulator, "the domain to delete", "clinic-deleted").await;
    // A live domain of ANOTHER Region, with a job started through that Region's endpoint:
    // from HOME its id resolves to nothing, exactly as a deleted one does.
    let abroad = string_at(
        &emulator
            .create_domain_in(ELSEWHERE, &json!({ "name": "clinic-abroad" }))
            .await,
        "domainId",
    );
    let (status, started_abroad) = emulator
        .send_in(
            ELSEWHERE,
            "POST",
            &start_path(&abroad),
            Some(&minimal_body()),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the start in the other Region\": expected 200, got {status} with \
         {started_abroad}"
    );
    let abroad_job = string_at(&started_abroad, "jobId");

    // Both jobs of this Region are waited for by LOOKING at them until they report a
    // terminal status, so the row that reads one after its domain is gone names a job this
    // service really ran.
    for (case, domain_id, job_id) in [
        ("the live domain's job", &live, &live_job),
        ("the deleted domain's job", &gone, &gone_job),
    ] {
        let done = poll_until_terminal(&emulator, case, domain_id, job_id).await;
        let reported = string_at(&done, "jobStatus");
        assert_eq!(
            reported, SUCCEEDED,
            "case {case:?}: the job must run to the modelled success status before the rows, \
             got {reported:?} in {done}"
        );
    }

    let (status, deleted) = emulator
        .send("DELETE", &format!("/domain/{gone}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain\": expected 200, got {status} with {deleted}"
    );
    // The purge the clock owes a deleted domain is waited for by looking for it, never by
    // sleeping a span: the transition is owed at an instant, and a fixed wait would make the
    // outcome depend on how fast the host runs.
    poll_until_unheld(&emulator, &gone).await;

    // One row per way a request can address a domain this account cannot reach, and per
    // shape of value that is no domain id at all. The job each row names varies with it: the
    // job that really ran under the domain, one no domain of this service ever held, and the
    // job of the Region that does hold the domain — the sentence may turn on none of them.
    let rows: Vec<(&str, String, String, &str)> = vec![
        (
            "a deleted domain, naming the job that ran to completion under it",
            gone.clone(),
            gone_job.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a deleted domain, naming a job this service never minted",
            gone.clone(),
            ABSENT_JOB_ID.to_string(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a domain live only in another Region, naming the job started there",
            abroad.clone(),
            abroad_job.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a well-sized value of a prefix the modelled pattern does not list",
            format!("res-{}", "0".repeat(17)),
            gone_job.clone(),
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a value one character below the shortest modelled length",
            format!("dom-{}", "a".repeat(15)),
            gone_job.clone(),
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "a value carrying characters outside the modelled class",
            format!("dom-{}", "A".repeat(18)),
            gone_job.clone(),
            DOMAIN_NOT_VALID_MESSAGE,
        ),
    ];

    // Every account-scoped refusal rendered, so they can be compared with one another: the
    // answer must not differ by which domain, which job or which history the request named.
    let mut account_scoped: Vec<(String, String)> = Vec::new();

    for (row, domain_id, job_id, sentence) in &rows {
        for (operation, method, path, body) in [
            (
                "GetPatientInsightsJob",
                "GET",
                job_path(domain_id, job_id),
                None,
            ),
            (
                "StartPatientInsightsJob",
                "POST",
                start_path(domain_id),
                Some(minimal_body()),
            ),
        ] {
            let case = format!("{operation}: {row} ({domain_id}, {job_id})");
            let (status, refused) = emulator.send(method, &path, body.as_ref()).await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, *sentence,
                "case {case:?}: expected the fixed sentence this class earns, {sentence:?}, \
                 got {stated:?}"
            );
            // Nothing the request carried may appear in the refusal: an id echoed back would
            // confirm to an unauthorized caller which ids this account holds.
            let rendered = refused.to_string();
            for (member, value) in [("domainId", domain_id.as_str()), ("jobId", job_id.as_str())] {
                assert!(
                    !rendered.contains(value),
                    "case {case:?}: the refusal must not echo the request's {member}, got \
                     {rendered}"
                );
            }
            if *sentence == DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE {
                account_scoped.push((case, rendered));
            }
        }
    }

    // One answer for every unreachable domain, byte for byte: the refusal tells a caller
    // nothing about which of the ids it named this account ever held.
    let (first_case, first_body) = account_scoped
        .first()
        .expect("the rows carry account-scoped refusals")
        .clone();
    for (case, rendered) in &account_scoped {
        assert_eq!(
            *rendered, first_body,
            "case {case:?}: every account-scoped refusal of this endpoint must be the same \
             answer as {first_case:?}, got {rendered}"
        );
    }

    // The CONTROL-PLANE read of the very same id keeps its own wording, which does name the
    // domain that is gone — the two surfaces must not be collapsed onto one sentence.
    let (status, refused) = emulator
        .send("GET", &format!("/domain/{gone}"), None)
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        NOT_FOUND,
        "case \"GetDomain for the deleted domain\": expected {NOT_FOUND:?}, got {status} with \
         {refused}"
    );
    let stated = detail("GetDomain for the deleted domain", &refused);
    let expected = domain_not_found_message(&gone);
    assert_eq!(
        stated, expected,
        "case \"GetDomain for the deleted domain\": expected {expected:?}, got {stated:?}"
    );

    // And the collection read keeps omitting the deleted domain while still reporting the
    // live one.
    let listed = listed_domain_ids(&emulator, "after the deletion").await;
    assert!(
        !listed.contains(&gone),
        "case \"after the deletion\": ListDomains must omit the deleted domain, got {listed:?}"
    );
    assert!(
        listed.contains(&live),
        "case \"after the deletion\": ListDomains must still report the live domain, got \
         {listed:?}"
    );

    // Nothing above broke the serving path: the live domain's completed job still reads back
    // with its own success status, and a further start under it is still accepted.
    let fetched = get_job(&emulator, "the live job after the refusals", &live, &live_job).await;
    assert_eq!(
        string_at(&fetched, "jobStatus"),
        SUCCEEDED,
        "the live domain's job must still report the status it reached, got {fetched}"
    );
    let (status, again) = emulator
        .send("POST", &start_path(&live), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "a start under the live domain after the refusals must still be accepted, got \
         {status} with {again}"
    );
}
