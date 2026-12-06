// SPDX-License-Identifier: CC0-1.0

//! WHEN a stored-video analysis job is FINISHED, and what `GetFaceDetection` serves once it
//! is, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: RekognitionService.StartFaceDetection` / `.GetFaceDetection`), dispatched
//! through the same [`MultiServiceRouter`] the production emulator mounts, with this service
//! and the emulator's own Amazon S3 on ONE engine.
//!
//! THE RULE UNDER TEST: a `Start…` of this family "starts asynchronous detection … in a stored
//! video" and its whole answer is the `JobId`, so the analysis runs OFF the request that
//! started it and the job is reported running until BOTH the span the clock owes its
//! completion has passed AND the analysis it was started for has finished; from then on
//! `GetFaceDetection` "returns an array of detected faces (Faces) sorted by the time the faces
//! were detected", served a page at a time — "use MaxResults parameter to limit the number of
//! labels returned. If there are more results than specified in MaxResults, the value of
//! NextToken in the operation response contains a pagination token for getting the next set of
//! results" (the operation's own documentation).
//!
//! The first two tests drive the completion rule at instants the job record is HANDED, so it
//! is decided by arithmetic and never by how fast the host runs, over a table whose rows differ
//! along the state of the analysis (still running, landed having measured nothing, landed with
//! what it measured off a real clip) and along where the instant falls relative to the span.
//! The third spans the sizes a page can be cut at — one result per page, two, exactly as many
//! as there are, more than there are, and the default the operation documents — and compares
//! each walk against the one unpaged read, which is the rule the recorded one-result-per-page
//! walk is one row of; the `video_measured_face_detection` suite drives two of those sizes
//! beside WHAT the analysis measured, and the staged media, the start and the polled read all
//! come from that suite rather than being set up again here.
//!
//! The one thing the clock owes a job is waited for as a CONDITION, under a deadline generous
//! enough that a loaded host still reaches it; nothing here asserts on elapsed time.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_jobs::{
    JobStatus, Measured, VideoJob, VideoJobs, COMPLETION_SPAN,
};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_media::{
    measured_bytes, Measurement,
};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_source::VideoLocation;

// The staged media, the start, the polled read and the encoded fixture clip all come from the
// suite that already owns them, so this one sets none of them up again.
use crate::video_measured_face_detection::{
    finished, fixture_clip, get_faces, seeded, start_faces, BUCKET, CLIP_KEY,
};

/// The analysis whose jobs this suite starts and reports.
const ANALYSIS: &str = "StartFaceDetection";

/// An instant the clock arithmetic below is driven from: a fixed point, so no row of the table
/// depends on when the test ran.
fn an_instant() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_225_600)
}

/// One job record of this analysis, started at `started_at` on the staged clip.
fn job(job_id: &str, started_at: SystemTime) -> VideoJob {
    VideoJob::new(
        job_id.to_string(),
        ANALYSIS,
        VideoLocation {
            bucket: BUCKET.to_string(),
            name: CLIP_KEY.to_string(),
            version: None,
        },
        started_at,
    )
}

/// RULE: a job is reported running until its completion is due AND the analysis it was started
/// for has landed; a job whose analysis is still running is never reported finished, however
/// long ago it was started.
#[tokio::test]
async fn a_job_is_finished_only_once_the_clock_is_due_and_its_analysis_has_landed() {
    let started_at = an_instant();
    // A real measurement of the fixture clip, so the row that carries a landed analysis carries
    // what this emulator's own detector measured rather than a shape built here.
    let measured = measured_bytes(&fixture_clip(), &Measurement::Faces)
        .expect("the fixture clip is media this process measures");
    assert!(
        !measured.frames.is_empty(),
        "the fixture clip must carry measured frames for the landed row to mean anything"
    );

    let analyses: Vec<(&str, Measured, Option<usize>)> = vec![
        ("its analysis is still running", Measured::Running, None),
        (
            "its analysis landed having measured nothing",
            Measured::Landed(None),
            Some(0),
        ),
        (
            "its analysis landed with what it measured",
            Measured::Landed(Some(measured.clone())),
            Some(measured.frames.len()),
        ),
    ];
    let instants: [(&str, Duration); 4] = [
        ("the instant it started", Duration::ZERO),
        (
            "a nanosecond before it is due",
            COMPLETION_SPAN - Duration::from_nanos(1),
        ),
        ("the instant it is due", COMPLETION_SPAN),
        (
            "long after it is due",
            COMPLETION_SPAN + Duration::from_secs(3_600),
        ),
    ];

    for (analysis, state, reported_frames) in analyses {
        let mut recorded = job("job-under-test", started_at);
        recorded.measured = state;
        for (when, into) in instants {
            let case = format!("{analysis}, read {when}");
            let expected = if reported_frames.is_some() && into >= COMPLETION_SPAN {
                JobStatus::Succeeded
            } else {
                JobStatus::InProgress
            };
            let actual = recorded.status_at(started_at + into);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            assert_eq!(
                actual.modeled(),
                expected.modeled(),
                "case {case:?}: expected the modelled value {:?}, got {:?}",
                expected.modeled(),
                actual.modeled()
            );
        }
        // A job reports only what its OWN analysis measured: a measurement that has not landed
        // is nothing to report, exactly as media this process could not read is.
        let case = format!("{analysis}, what it reports");
        let actual = recorded.media().map(|media| media.frames.len());
        let expected = reported_frames.filter(|frames| *frames > 0);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the measurement {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: the measurement an analysis lands is written onto the job it was started for, once:
/// the job is finished from then on, reports what was measured, and a second landing leaves
/// that measurement alone.
#[tokio::test]
async fn a_landed_analysis_finishes_the_job_it_was_started_for() {
    let started_at = an_instant();
    let due = started_at + COMPLETION_SPAN;
    let measured = measured_bytes(&fixture_clip(), &Measurement::Faces)
        .expect("the fixture clip is media this process measures");
    let frames = measured.frames.len();

    let mut jobs = VideoJobs::default();
    let mut recorded = job("job-being-analysed", started_at);
    recorded.measured = Measured::Running;
    jobs.record(recorded);

    let before = jobs
        .get("job-being-analysed")
        .map(|job| job.status_at(due))
        .expect("the recorded job is the one its identifier names");
    assert_eq!(
        before,
        JobStatus::InProgress,
        "case \"before its analysis lands\": a job whose analysis is still running is not \
         finished, got {before:?}"
    );
    assert_eq!(
        jobs.running_at(due),
        1,
        "case \"before its analysis lands\": a job whose analysis is still running is running, \
         got {}",
        jobs.running_at(due)
    );

    jobs.landed("job-being-analysed", Some(measured));
    let after = jobs
        .get("job-being-analysed")
        .expect("the job is still the one its identifier names");
    assert_eq!(
        after.status_at(due),
        JobStatus::Succeeded,
        "case \"once its analysis lands\": the job is finished from the instant it is due, got \
         {:?}",
        after.status_at(due)
    );
    assert_eq!(
        after.status_at(started_at),
        JobStatus::InProgress,
        "case \"once its analysis lands\": the span is still owed, got {:?}",
        after.status_at(started_at)
    );
    assert_eq!(
        after.media().map(|media| media.frames.len()),
        Some(frames),
        "case \"once its analysis lands\": the job reports what was measured, got {:?}",
        after.media().map(|media| media.frames.len())
    );

    // One start's analysis is measured once: a second landing does not replace it.
    jobs.landed("job-being-analysed", None);
    assert_eq!(
        jobs.get("job-being-analysed")
            .and_then(|job| job.media().map(|media| media.frames.len())),
        Some(frames),
        "case \"a second landing\": the measurement the job's own analysis landed is kept, got \
         {:?}",
        jobs.get("job-being-analysed")
            .and_then(|job| job.media().map(|media| media.frames.len()))
    );

    // A job the store never held has no analysis to land, and landing one adds none.
    jobs.landed("job-this-store-never-held", None);
    assert!(
        jobs.get("job-this-store-never-held").is_none(),
        "case \"a job this store never held\": landing a measurement mints no job"
    );
}

/// RULE: once the job is finished its results are served in the order of the media's timeline,
/// and a caller that follows the cursors at ANY page size is served exactly what one unpaged
/// read serves — each element once, with a cursor only while results are left.
#[tokio::test]
async fn following_the_cursors_at_any_page_size_serves_the_time_sorted_whole_result() {
    let router = seeded().await;
    let case = "the clip the fixture suite staged";
    let job_id = start_faces(&router, case, CLIP_KEY, None).await;

    // The whole result, as one read with no page size asked for serves it.
    let whole = finished(&router, case, &job_id, json!({})).await;
    let faces = whole.list("Faces");
    assert!(
        faces.len() >= 2,
        "case {case:?}: the clip's frames carry the drawn face at several moments, got {:?}",
        whole.body
    );
    assert!(
        whole.field("NextToken").is_none(),
        "case {case:?}: a page holding every result carries no cursor, got {:?}",
        whole.field("NextToken")
    );
    let mut last = i64::MIN;
    for detection in &faces {
        let at = detection
            .get("Timestamp")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| {
                panic!("case {case:?}: a detection carries its moment, got {detection:?}")
            });
        assert!(
            at >= last,
            "case {case:?}: the faces run by the time they were detected, got {at} after {last}"
        );
        last = at;
    }

    // The sizes a caller may cut the results at: the smallest the model admits (`MaxResults` is
    // `range 1..`), one more, exactly as many results as there are, more than there are, and
    // the largest the operation documents ("the largest value you can specify is 1000 … the
    // default value is 1000").
    let sizes = [1, 2, faces.len(), faces.len() + 3, 1000];
    for asked in sizes {
        let case = format!("pages of {asked} over {} results", faces.len());
        let mut served: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut extra = json!({ "MaxResults": asked });
            if let Some(token) = cursor.as_deref() {
                extra
                    .as_object_mut()
                    .expect("the members are an object")
                    .insert("NextToken".to_string(), json!(token));
            }
            let reply = get_faces(&router, &job_id, extra).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: every page of a finished job is answered, got {} with {:?}",
                reply.status, reply.body
            );
            let page = reply.list("Faces");
            assert!(
                page.len() <= asked,
                "case {case:?}: a page serves at most what was asked for, got {}",
                page.len()
            );
            served.extend(page);
            pages += 1;
            cursor = reply.string("NextToken");
            match cursor {
                None => break,
                Some(_) => assert!(
                    served.len() < faces.len() && pages <= faces.len(),
                    "case {case:?}: a cursor is served only while results are left, got {} of \
                     {} over {pages} page(s)",
                    served.len(),
                    faces.len()
                ),
            }
        }
        assert_eq!(
            served, faces,
            "case {case:?}: following the cursors serves exactly what one read serves, over \
             {pages} page(s)"
        );
        let expected_pages = faces.len().div_ceil(asked.max(1)).max(1);
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: {} results cut at {asked} is {expected_pages} page(s), got {pages}",
            faces.len()
        );
    }

    // Reporting a job is a READ: the same request again answers exactly the same.
    let again = get_faces(&router, &job_id, json!({})).await;
    assert_eq!(
        again.body, whole.body,
        "case {case:?}: reading a job must not change what a later caller sees"
    );
}
