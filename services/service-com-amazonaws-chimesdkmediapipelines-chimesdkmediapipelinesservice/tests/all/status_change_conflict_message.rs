// SPDX-License-Identifier: CC0-1.0

//! The WORDING of this service's status-clash refusal, end to end over HTTP.
//!
//! The wire harness is the sibling suite's ([`crate::kinesis_video_stream_pool_lifecycle`]):
//! one `MultiServiceRouter` with this service mounted on one shared engine, so every
//! assertion here is about the emulator's HTTP behaviour rather than an internal helper.
//!
//! The RULE pinned here, one level above the recorded case (one status, one requested
//! change):
//!
//! > A change this service refuses because the resource's CURRENT status does not admit it
//! > is the modelled 409 `ConflictException` carrying one fixed sentence over a single
//! > variable part — the status the store reads the resource in — and nothing of the
//! > request: neither the identifier it addressed nor the change it asked for appears in the
//! > body. A refused change leaves the resource exactly as it was, and an identifier naming
//! > no resource is the service's 404 instead, whatever status anything else is in.
//!
//! The table spans what the rule generalises over: the resource's CURRENT status (each of
//! the three a media insights pipeline takes), the change ASKED FOR (`Pause` and `Resume`),
//! and the identifying FORM the request used (the pipeline's id and its ARN).

use std::time::Duration;

use serde_json::json;
use service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::state::{
    STATUS_INITIALIZING, STATUS_IN_PROGRESS, STATUS_PAUSED,
};

use crate::kinesis_video_stream_pool_lifecycle::{encode_label, Emulator, Response};
use crate::media_insights_pipeline_status::configuration_arn;

/// The sentence a change the resource's current status does not admit is refused with:
/// fixed text around the ONE variable part, the status the resource is in. Written out HERE
/// rather than taken from the service's own formatter, so a change to that wording fails
/// this suite — the same way the sibling suite writes out the recorded name-in-use sentence.
fn status_conflict_message(status: &str) -> String {
    format!("Resource with status {status} cannot be updated")
}

/// The one sentence this service answers an absent resource with, written out here for the
/// same reason.
const NOT_FOUND_MESSAGE: &str = "Unable to find the requested identifier";

/// The routes this suite drives, from `smithy_query(query="digest")`.
const PIPELINES: &str = "/media-insights-pipelines";
const PIPELINE_STATUS: &str = "/media-insights-pipeline-status";
const MEDIA_PIPELINES: &str = "/sdk-media-pipelines";

/// The wire error-shape names restJson1 resolves from `x-amzn-errortype`.
const CONFLICT_EXCEPTION: &str = "ConflictException";
const NOT_FOUND_EXCEPTION: &str = "NotFoundException";

/// How long a poll waits for the clock-owed `Initializing -> InProgress` transition before
/// giving up. Generously above the span itself, so a loaded host does not decide the
/// outcome; the loop asks again rather than sleeping the span out.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll loop pauses between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Ask for a status change (`Pause` / `Resume`) on the pipeline `identifier` names.
async fn update_status(emulator: &Emulator, identifier: &str, to: &str) -> Response {
    emulator
        .call(
            "PUT",
            &format!("{PIPELINE_STATUS}/{}", encode_label(identifier)),
            Some(json!({ "UpdateStatus": to })),
        )
        .await
}

/// The `Status` `GetMediaPipeline` reports for the media insights pipeline `id` names.
async fn reported_status(emulator: &Emulator, id: &str) -> String {
    emulator
        .call("GET", &format!("{MEDIA_PIPELINES}/{id}"), None)
        .await
        .str_at("/MediaPipeline/MediaInsightsPipeline/Status")
}

/// Read the pipeline until it reports `wanted`, or fail once [`TRANSITION_DEADLINE`] has
/// passed: the condition is waited FOR rather than a span waited OUT.
async fn poll_until_status(emulator: &Emulator, id: &str, wanted: &str) {
    let started = std::time::Instant::now();
    loop {
        let seen = reported_status(emulator, id).await;
        if seen == wanted {
            return;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {wanted:?}: the pipeline never reached the status, last read {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `response` is the modelled 409 carrying the service's fixed conflict sentence over
/// `current_status`, and that it reports nothing of the request.
///
/// That the change ASKED FOR is not named either is pinned by the callers: the same sentence
/// is expected for `Pause` and for `Resume` at one status, so no clause of it can have come
/// from the request.
fn assert_status_conflict(case: &str, response: &Response, current_status: &str, identifier: &str) {
    assert_eq!(
        response.status, 409,
        "case {case:?}: expected the modelled 409, got {} body {:?}",
        response.status, response.body
    );
    assert_eq!(
        response.error_code(),
        CONFLICT_EXCEPTION,
        "case {case:?}: expected the modelled error shape, got {:?}",
        response.body
    );
    let expected = status_conflict_message(current_status);
    let message = response.str_at("/Message");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
    let rendered = response.body.to_string();
    assert!(
        !rendered.contains(identifier),
        "case {case:?}: the refusal must report none of the identifier {identifier:?}, got \
         {rendered}"
    );
    assert!(
        !response.str_at("/RequestId").is_empty(),
        "case {case:?}: every error of this service carries a RequestId: {:?}",
        response.body
    );
}

/// RULE: every status clash of this service is worded alike — the one fixed sentence over the
/// current status alone — whichever status the resource is in, whichever change was asked
/// for and whichever identifying form the request used; and the refused change leaves the
/// resource as it was.
#[tokio::test]
async fn a_status_clash_is_worded_over_the_current_status_alone() {
    let emulator = Emulator::new();
    let configuration = configuration_arn(&emulator, "conflict-conf").await;
    let created = emulator
        .call(
            "POST",
            PIPELINES,
            Some(json!({ "MediaInsightsPipelineConfigurationArn": configuration })),
        )
        .await;
    assert_eq!(created.status, 201, "{:?}", created.body);
    let id = created.str_at("/MediaInsightsPipeline/MediaPipelineId");
    let arn = created.str_at("/MediaInsightsPipeline/MediaPipelineArn");
    let forms = [("by id", id.clone()), ("by ARN", arn.clone())];

    // The transient status a create leaves the pipeline in admits NEITHER change.
    for (form, identifier) in &forms {
        for requested in ["Pause", "Resume"] {
            let refused = update_status(&emulator, identifier, requested).await;
            assert_status_conflict(
                &format!("still initialising / {requested} / {form}"),
                &refused,
                STATUS_INITIALIZING,
                identifier,
            );
            assert_eq!(
                reported_status(&emulator, &id).await,
                STATUS_INITIALIZING,
                "case \"still initialising / {requested} / {form}\": a refused change must \
                 leave the status alone"
            );
        }
    }

    // Once the clock-owed transition has been materialised, the running status admits a
    // pause but not a resume.
    poll_until_status(&emulator, &id, STATUS_IN_PROGRESS).await;
    for (form, identifier) in &forms {
        let refused = update_status(&emulator, identifier, "Resume").await;
        assert_status_conflict(
            &format!("running / Resume / {form}"),
            &refused,
            STATUS_IN_PROGRESS,
            identifier,
        );
    }

    // And the paused status admits a resume but not a second pause.
    let paused = update_status(&emulator, &id, "Pause").await;
    assert_eq!(
        paused.status, 200,
        "a pause from the running status is served, got {} body {:?}",
        paused.status, paused.body
    );
    for (form, identifier) in &forms {
        let refused = update_status(&emulator, identifier, "Pause").await;
        assert_status_conflict(
            &format!("paused / Pause / {form}"),
            &refused,
            STATUS_PAUSED,
            identifier,
        );
        assert_eq!(
            reported_status(&emulator, &id).await,
            STATUS_PAUSED,
            "case \"paused / Pause / {form}\": a refused change must leave the status alone"
        );
    }

    // A resume from the paused status is served, and the pipeline is back to running.
    assert_eq!(
        update_status(&emulator, &arn, "Resume").await.status,
        200,
        "a resume from the paused status is served"
    );
    assert_eq!(
        reported_status(&emulator, &id).await,
        STATUS_IN_PROGRESS,
        "the resume must be observable by a later read"
    );
}

/// RULE (the other half): an identifier that names no resource is reported as the service's
/// 404 rather than as a status clash — the pipeline's status is read only once the
/// identifier has resolved.
#[tokio::test]
async fn an_identifier_naming_no_pipeline_is_the_not_found_rather_than_a_clash() {
    let emulator = Emulator::new();
    let configuration = configuration_arn(&emulator, "gone-conf").await;
    let created = emulator
        .call(
            "POST",
            PIPELINES,
            Some(json!({ "MediaInsightsPipelineConfigurationArn": configuration })),
        )
        .await;
    assert_eq!(created.status, 201, "{:?}", created.body);
    let id = created.str_at("/MediaInsightsPipeline/MediaPipelineId");
    let arn = created.str_at("/MediaInsightsPipeline/MediaPipelineArn");

    // Deleted while still in the transient status the clash above is reported for, so what
    // decides the answer is the resolution and not the status.
    let deleted = emulator
        .call("DELETE", &format!("{MEDIA_PIPELINES}/{id}"), None)
        .await;
    assert_eq!(
        deleted.status, 204,
        "the pipeline must delete, got {} body {:?}",
        deleted.status, deleted.body
    );

    for (case, identifier) in [("the deleted id", &id), ("the deleted ARN", &arn)] {
        for requested in ["Pause", "Resume"] {
            let refused = update_status(&emulator, identifier, requested).await;
            assert_eq!(
                refused.status, 404,
                "case {case:?} / {requested}: expected the modelled 404, got {} body {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                NOT_FOUND_EXCEPTION,
                "case {case:?} / {requested}: expected the modelled error shape, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.str_at("/Message"),
                NOT_FOUND_MESSAGE,
                "case {case:?} / {requested}: expected the service's fixed not-found message"
            );
        }
    }
}
