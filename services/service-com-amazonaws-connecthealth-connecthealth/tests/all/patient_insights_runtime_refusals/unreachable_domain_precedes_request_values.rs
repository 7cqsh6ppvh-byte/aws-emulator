// SPDX-License-Identifier: CC0-1.0

//! The patient-insights RUNTIME endpoint's domain question asked BEFORE the request's own
//! values, on the path that would START a job: which sentence a domain id earns turns on the
//! domain alone, never on what else the body carries.
//!
//! RULE: on the host the model binds both patient-insights operations to
//! (`smithy_query(query="operation",operation="StartPatientInsightsJob,GetPatientInsightsJob",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`
//! reports `endpoint.hostPrefix` `runtime.` on both), a `domainId` INSIDE what `DomainId`
//! declares (`@length 20..25`, `@pattern ^(hai-|dom-)[a-z0-9]+$`, same query) that this
//! service allocated a domain under and this account cannot reach from the Region it signed
//! for is refused with the ONE fixed account-scoped sentence, with nothing interpolated —
//! whatever else the request carries, including a body the model itself would refuse — while
//! the sentence that says a value names no domain of this service stays for a value OUTSIDE
//! that shape and, on this write path, for an id no domain of this service was ever allocated
//! under. No refused call writes a job.
//!
//! WHY a suite beside the parent's rows and its deleted-domain sibling's. Those two assert
//! the rule over the ways an id can stop resolving and over what the addressed JOB has done,
//! each with a body the model accepts. This one adds the dimension both leave fixed: the
//! REQUEST's own values. The order the two questions are asked in is observable only through
//! a request that would fail BOTH — a body the same service refuses 400 under a domain that
//! does resolve, sent to a domain that does not — and that pair is exactly where a layer that
//! judged the body first, or that resolved the domain by parsing the request, would answer
//! the wrong class. The bodies are shown to be refusable in the same run, against a live
//! domain, so the rows cannot pass by being accepted.
//!
//! The harness, the route, the valid body, the refusal readers, the purge poller, the job
//! census and the web-app setup that keeps a domain in `DELETING` are the parent suite's and
//! its siblings': one way of driving this service, not two.

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::service::authorizer_refusal::{
    DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE, DOMAIN_NOT_VALID_MESSAGE,
};
use service_com_amazonaws_connecthealth_connecthealth::state::MAX_INSIGHTS_INPUT_S3_SOURCES;

use super::{
    authorizer_detail, input_sources, poll_until_unheld, stored_jobs, unallocated_domain_id,
    INVALID_REQUEST, MAX_ENCOUNTER_REASON_LEN, NOT_AUTHORIZED,
};
use crate::arn_resolution_during_domain_deletion::web_app_setup;
use crate::domain_subscription_lifecycle::{error_code, string_at, Emulator};
use crate::patient_insights_job_lifecycle::{minimal_body, start_path};

/// The Region every request of this suite is signed for unless a row says otherwise.
const HOME: &str = "us-west-2";

/// A second Region, whose domains resolve through its own endpoint and nowhere else.
const ELSEWHERE: &str = "eu-central-1";

/// `minimal_body()` with one member replaced at `path` (`"member"` or `"member.member"`),
/// or with it removed when `replacement` is `None`.
///
/// The valid body is the sibling suite's, so a row varies ONE member of the request every
/// other suite of this target sends rather than spelling a second body. Named for what it
/// takes — the member path — because the parent module already has two body builders of its
/// own, each fixed to one member (`body_with_output`, `body_with_input`).
fn minimal_body_with_member(path: &str, replacement: Option<Value>) -> Value {
    let mut body = minimal_body();
    let mut segments = path.split('.');
    let outer = segments.next().expect("a member path names a member");
    match segments.next() {
        None => match replacement {
            Some(value) => {
                body[outer] = value;
            }
            None => {
                body.as_object_mut()
                    .expect("the request body is an object")
                    .remove(outer);
            }
        },
        Some(inner) => match replacement {
            Some(value) => {
                body[outer][inner] = value;
            }
            None => {
                body[outer]
                    .as_object_mut()
                    .expect("a context member is an object")
                    .remove(inner);
            }
        },
    }
    body
}

/// The bodies every row below is sent with: the one the model accepts, and one per way this
/// service refuses a `StartPatientInsightsJob` body on its own values — a member outside its
/// shape, a `@sensitive` member past its modelled maximum, a required member left out, and a
/// list past the modelled bound of `InputDataConfig$s3Sources`.
///
/// Each constraint is the model's own
/// (`smithy_query(query="closure",operation="StartPatientInsightsJob",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`:
/// `patientContext`/`insightsContext`/`encounterContext`/`userContext`/`inputDataConfig`/`outputDataConfig`
/// are each `@required`, `encounterReason` is `@length 1..256` on a `@sensitive` target, and
/// `s3Sources` carries the list bound this crate states once in
/// `state::MAX_INSIGHTS_INPUT_S3_SOURCES`).
///
/// The flag is whether the MODEL accepts the body, which is what the live-domain control at
/// the end of the test asserts: the account-scoped rows are not passing because their bodies
/// were fine.
///
/// The over-limit list is built by the parent suite's own source builder
/// ([`input_sources`]), so the rows of this target that vary that count vary the same list.
fn bodies() -> Vec<(&'static str, Value, bool)> {
    vec![
        ("the required members only", minimal_body(), true),
        (
            "an output location that is no s3 URI",
            minimal_body_with_member(
                "outputDataConfig.s3OutputPath",
                Some(Value::from("not-an-s3-uri")),
            ),
            false,
        ),
        (
            "a sensitive encounter reason one character past its modelled maximum",
            minimal_body_with_member(
                "encounterContext.encounterReason",
                Some(Value::from("a".repeat(MAX_ENCOUNTER_REASON_LEN + 1))),
            ),
            false,
        ),
        (
            "a required member left out of the body",
            minimal_body_with_member("userContext", None),
            false,
        ),
        (
            "an input source list one past the modelled bound",
            minimal_body_with_member(
                "inputDataConfig.s3Sources",
                Some(input_sources(MAX_INSIGHTS_INPUT_S3_SOURCES + 1)),
            ),
            false,
        ),
    ]
}

/// A start addressed at a domain this account cannot reach takes the one fixed account-scoped
/// sentence whatever the body carries, a value outside `DomainId`'s shape and an id this
/// service never allocated keep the sentence that says they name no domain of it, and no
/// refused call writes a job — while every one of those bodies is really refused by the same
/// service under a domain that does resolve.
#[tokio::test]
async fn the_domain_question_is_answered_before_the_requests_own_values() {
    let emulator = Emulator::new(HOME);

    // The positive control: a live domain of this Region, so every refusal below is answered
    // by a service that does hold domains and does serve this operation.
    let live = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-order-live" }))
            .await,
        "domainId",
    );
    let (status, started) = emulator
        .send("POST", &start_path(&live), Some(&minimal_body()))
        .await;
    assert_eq!(
        status, 200,
        "case \"the control start under the live domain\": expected 200, got {status} with \
         {started}"
    );

    // An id this service allocated and no longer holds: created, deleted, and purged once the
    // deletion the clock owed fell due.
    let purged = string_at(
        &emulator
            .create_domain(&json!({ "name": "clinic-order-purged" }))
            .await,
        "domainId",
    );
    let (status, body) = emulator
        .send("DELETE", &format!("/domain/{purged}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain for the purged domain\": expected 200, got {status} with {body}"
    );

    // A domain whose deletion cannot finish inside the deleting call, so it is still HELD, on
    // its way out, when the rows address it.
    let deleting = string_at(
        &emulator
            .create_domain(&json!({
                "name": "clinic-order-deleting",
                "webAppSetupConfiguration": web_app_setup(),
            }))
            .await,
        "domainId",
    );
    let (status, body) = emulator
        .send("DELETE", &format!("/domain/{deleting}"), None)
        .await;
    assert_eq!(
        status, 200,
        "case \"DeleteDomain for the domain on its way out\": expected 200, got {status} with \
         {body}"
    );

    // A live domain of ANOTHER Region: it resolves through that Region's endpoint and nowhere
    // else, so from HOME its id names a domain this account cannot reach.
    let abroad = string_at(
        &emulator
            .create_domain_in(ELSEWHERE, &json!({ "name": "clinic-order-abroad" }))
            .await,
        "domainId",
    );

    // The purge the clock owes the deleted domain is waited for by LOOKING for it, never by
    // sleeping a span: the transition is owed at an instant, and a fixed wait would make the
    // outcome depend on how fast the host runs.
    poll_until_unheld(&emulator, &purged).await;

    // One row per class of `domainId` this write path refuses, with the sentence that class
    // earns: three ways of naming a domain this account cannot reach now, and two ways of
    // naming no domain of this service at all — a value outside `DomainId`'s own shape, and an
    // id inside it that no domain of this service was ever allocated under.
    let domains: Vec<(&str, String, &str)> = vec![
        (
            "an id this service allocated and no longer holds",
            purged.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a domain on its way out",
            deleting.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a live domain of another Region",
            abroad.clone(),
            DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
        ),
        (
            "a well-sized value of a prefix the modelled pattern does not list",
            format!("res-{}", "0".repeat(17)),
            DOMAIN_NOT_VALID_MESSAGE,
        ),
        (
            "an id inside the modelled shape this service never allocated",
            unallocated_domain_id("hai-", '5', 23),
            DOMAIN_NOT_VALID_MESSAGE,
        ),
    ];

    // The job census before the rows: a refused start must leave it exactly as it is.
    let held_before = stored_jobs(&emulator);

    // Built once: every row is sent the same set of bodies.
    let bodies = bodies();

    // Every account-scoped refusal rendered, so they can be compared with one another: the
    // answer must not differ by which domain the request named or by what its body carried.
    let mut account_scoped: Vec<(String, String)> = Vec::new();

    // Each expected sentence is this service's own constant rather than a literal: the TEXT of
    // both sentences is pinned against the literals AWS states in the parent suite
    // (`the_endpoints_fixed_sentences_are_the_ones_aws_states`), so what this suite pins is
    // which CLASS earns which of them.
    for (row, domain_id, sentence) in &domains {
        for (body_case, body, _) in &bodies {
            let case = format!("StartPatientInsightsJob: {row} with {body_case} ({domain_id})");
            let (status, refused) = emulator
                .send("POST", &start_path(domain_id), Some(body))
                .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                NOT_AUTHORIZED,
                "case {case:?}: expected {NOT_AUTHORIZED:?}, got {status} with {refused}"
            );
            let stated = authorizer_detail(&case, &refused);
            assert_eq!(
                stated, *sentence,
                "case {case:?}: expected the fixed sentence this class earns, {sentence:?}, got \
                 {stated:?}"
            );
            // Nothing the request carried may appear in the refusal: an id echoed back would
            // confirm to an unauthorized caller which ids this account holds.
            let rendered = refused.to_string();
            assert!(
                !rendered.contains(domain_id.as_str()),
                "case {case:?}: the refusal must not echo the request's domainId, got {rendered}"
            );
            if *sentence == DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE {
                account_scoped.push((case, rendered));
            }
        }
    }

    // One answer for every unreachable domain, byte for byte, whatever the body carried.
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

    // Nothing above wrote a job: the refusal is answered in front of the operation, so the
    // store is exactly what it was.
    let held_after = stored_jobs(&emulator);
    assert_eq!(
        held_after, held_before,
        "case \"after the refusals\": a refused start must write no job, got {held_after:?} \
         where {held_before:?} was held"
    );

    // And the control that makes the order above observable: each of those bodies addressed
    // at the domain that DOES resolve is judged on its own values — the one the model accepts
    // is accepted, every other is the modelled 400 — so the rows above were refused on the
    // domain question rather than on the body.
    for (body_case, body, accepted) in &bodies {
        let case = format!("StartPatientInsightsJob: the live domain with {body_case}");
        let (status, answered) = emulator
            .send("POST", &start_path(&live), Some(body))
            .await;
        if *accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: the body the model accepts must be accepted, got {status} with \
                 {answered}"
            );
            assert!(
                !string_at(&answered, "jobId").is_empty(),
                "case {case:?}: an accepted start must report a jobId, got {answered}"
            );
        } else {
            assert_eq!(
                (status, error_code(&answered).as_str()),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST:?}, got {status} with {answered}"
            );
        }
    }

    // The accepted control start is the ONLY job the second half added, so the refused bodies
    // wrote nothing under the live domain either.
    let held_last = stored_jobs(&emulator);
    assert_eq!(
        held_last.len(),
        held_before.len() + 1,
        "case \"after the live-domain controls\": only the accepted start may have written a \
         job, got {held_last:?} where {held_before:?} was held"
    );
    assert!(
        held_before.is_subset(&held_last),
        "case \"after the live-domain controls\": the jobs held before must still be held, got \
         {held_last:?} where {held_before:?} was held"
    );
}
