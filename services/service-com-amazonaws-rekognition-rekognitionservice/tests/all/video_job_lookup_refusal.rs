// SPDX-License-Identifier: CC0-1.0

//! How the stored-video `Get…` FAMILY words an identifier that names no job of the analysis it
//! was handed to, over the wire (`awsJson1_1`, `POST /` with `X-Amz-Target:
//! RekognitionService.Get…`) through the same [`MultiServiceRouter`] the production emulator
//! mounts, with this service and the emulator's own Amazon S3 on ONE engine.
//!
//! THE RULE UNDER TEST: every `Get…` operation of the stored-video family takes a required
//! `JobId` (`@length 1..64`, `@pattern ^[a-zA-Z0-9-_]+$`,
//! `smithy_query(query="operation",operation="GetContentModeration")` and the same for the
//! family's others) and refuses one that names no job of THAT analysis with the modelled
//! `ResourceNotFoundException` — HTTP 400 — carrying ONE CONSTANT sentence. The sentence
//! interpolates nothing: not the identifier, not the analysis asked, not the account or the
//! region. So the same text answers every way an identifier can fail to name a job of the
//! asked analysis — one this service never minted, one of any length the model admits, a
//! near-miss of a real one, and one a SIBLING analysis of the family minted — and it is the
//! same text for every `Get…` of the family, because they all resolve the identifier through
//! the one shared path.
//!
//! The tests assert that rule over a TABLE spanning what it generalises over: which `Get…` of
//! the family is asked (every one this emulator serves), and how the identifier fails to name
//! one of its jobs (never minted; the shortest and the longest the model admits; the whole
//! shape of the admitted character class; each sibling analysis's own identifier; a real
//! identifier with a character dropped and with one changed). The recorded case the issue was
//! filed from — `GetContentModeration` handed the `JobId` `StartLabelDetection` minted — is one
//! row of it, and its mirror is another.
//!
//! Nothing here waits on the clock: a refusal is answered at the instant it is asked, whatever
//! status the job the identifier does not name would have had, so the jobs are not polled.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_rekognition_rekognitionservice::state;
use service_com_amazonaws_rekognition_rekognitionservice::state::video_jobs::VideoJob;
use service_com_amazonaws_rekognition_rekognitionservice::state::video_report::{
    self, NotReported,
};
use service_com_amazonaws_rekognition_rekognitionservice::state::video_source::VideoLocation;
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers and the reduced reply
// come from the suites that already own them rather than being built again here.
use crate::face_collections::{call, Reply};
use crate::face_detection::{harness_with_object_store, s3};

/// The bucket the video of this suite lives in, and the key it is staged at.
const BUCKET: &str = "rekognition-stored-video-job-lookup";
const KEY: &str = "clip.mp4";

/// The one sentence a `JobId` naming no job of the asked analysis is refused with. It is FIXED
/// text for the whole family: no part of it comes from the request, so a client can compare the
/// message it read for equality.
pub(crate) const VIDEO_JOB_NOT_FOUND_MESSAGE: &str = "Could not find JobId";

/// The modelled class that refusal is answered as: "the resource specified in the request
/// cannot be found" (`smithy_query(query="shape",shape="ResourceNotFoundException")`), declared
/// by every `Get…` of the family with `httpError` 400.
pub(crate) const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// The stored-video analyses this emulator serves, each as the pair of operations that mint and
/// report its jobs, plus whatever the start requires beyond the video.
///
/// `SegmentTypes` is required by `StartSegmentDetection` alone
/// (`smithy_query(query="operation",operation="StartSegmentDetection")`), with "valid values
/// … TECHNICAL_CUE and SHOT" (`smithy_query(query="shape",shape="SegmentType")`).
pub(crate) struct Analysis {
    /// The `Start…` operation whose jobs the `Get…` below reports.
    pub(crate) start: &'static str,
    /// The `Get…` operation under test.
    pub(crate) get: &'static str,
    /// The members this analysis's start requires beyond `Video`, if any.
    pub(crate) extra: &'static [(&'static str, &'static str)],
}

/// Every analysis of the family this emulator mints and reports jobs for. The ones whose
/// `Start…`/`Get…` pair is still a 501 stub are left out: they mint no identifier to read back.
pub(crate) const FAMILY: &[Analysis] = &[
    Analysis {
        start: "StartCelebrityRecognition",
        get: "GetCelebrityRecognition",
        extra: &[],
    },
    Analysis {
        start: "StartContentModeration",
        get: "GetContentModeration",
        extra: &[],
    },
    Analysis {
        start: "StartLabelDetection",
        get: "GetLabelDetection",
        extra: &[],
    },
    Analysis {
        start: "StartFaceDetection",
        get: "GetFaceDetection",
        extra: &[],
    },
    Analysis {
        start: "StartSegmentDetection",
        get: "GetSegmentDetection",
        extra: &[("SegmentTypes", "SHOT")],
    },
    Analysis {
        start: "StartTextDetection",
        get: "GetTextDetection",
        extra: &[],
    },
];

/// The emulator with the video of this suite staged in [`BUCKET`].
pub(crate) async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    assert_eq!(
        s3(&router, &format!("/{BUCKET}/{KEY}"), b"stored-video-object").await,
        200,
        "the video object must be stored"
    );
    router
}

/// The request body a start of `analysis` on the staged video is made with.
fn start_body(analysis: &Analysis) -> Value {
    let mut body = json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": KEY } } });
    for (member, value) in analysis.extra {
        body[*member] = json!([value]);
    }
    body
}

/// The `JobId` the start of `analysis` answers with.
pub(crate) async fn minted_job_id(router: &MultiServiceRouter, analysis: &Analysis) -> String {
    let reply = call(router, analysis.start, start_body(analysis)).await;
    assert_eq!(
        reply.status, 200,
        "the start {} must be carried out, got {} with {:?}",
        analysis.start, reply.status, reply.body
    );
    reply.string("JobId").unwrap_or_else(|| {
        panic!(
            "the start {} answers with a JobId, got {:?}",
            analysis.start, reply.body
        )
    })
}

/// What the refusal of an identifier that names no job must carry: the status, the envelope's
/// `__type`, the body's own `Code` and the family's one sentence — and no part of the
/// identifier that was sent.
fn assert_not_found(case: &str, reply: &Reply, job_id: &str) {
    assert_refusal(
        case,
        reply,
        NOT_FOUND_CODE,
        VIDEO_JOB_NOT_FOUND_MESSAGE,
        &[job_id],
    );
}

/// What a 400-class refusal of a `Get…` of the family must carry: the status, the envelope's
/// `__type`, the body's own `Code` and the expected sentence — with no part of `sent`, the
/// values the request carried, interpolated into it.
pub(crate) fn assert_refusal(
    case: &str,
    reply: &Reply,
    code: &str,
    message: &str,
    sent: &[&str],
) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        code,
        "case {case:?}: expected __type {code}, got {:?}",
        reply.body
    );
    assert_eq!(
        reply.string("Code").as_deref(),
        Some(code),
        "case {case:?}: expected the body's own Code {code}, got {:?}",
        reply.body
    );
    let answered = reply.string("Message");
    assert_eq!(
        answered.as_deref(),
        Some(message),
        "case {case:?}: expected the message {message:?}, got {:?}",
        reply.body
    );
    let answered = answered.unwrap_or_default();
    for value in sent {
        // The sentence interpolates nothing, so a value long enough not to be a fragment of
        // ordinary English cannot appear in it.
        if value.len() >= 8 {
            assert!(
                !answered.contains(value),
                "case {case:?}: the message must carry no part of the request, got \
                 {answered:?} for {value:?}"
            );
        }
    }
}

/// Every `Get…` of the stored-video family refuses an identifier that names no job of its own
/// analysis with the family's ONE constant sentence, however the identifier fails to name one —
/// including an identifier a SIBLING analysis of the family minted, which is the case the issue
/// was filed from, and its mirror.
#[tokio::test]
async fn every_get_of_the_family_words_an_unknown_job_id_with_one_constant_sentence() {
    let router = seeded().await;

    // One job per analysis, so every row below can hand one `Get…` an identifier that belongs
    // to each of the others.
    let mut minted: Vec<(&Analysis, String)> = Vec::new();
    for analysis in FAMILY {
        let job_id = minted_job_id(&router, analysis).await;
        minted.push((analysis, job_id));
    }

    let mut answered = std::collections::BTreeSet::new();
    for (analysis, own_job) in &minted {
        let shortened = own_job[..own_job.len() - 1].to_string();
        let mut cases: Vec<(String, String)> = vec![
            (
                "an identifier this service never minted".to_string(),
                "0123456789abcdef".to_string(),
            ),
            (
                "the shortest identifier the model admits".to_string(),
                "j".to_string(),
            ),
            (
                "the longest identifier the model admits".to_string(),
                "a".repeat(64),
            ),
            (
                // Every character class the member's pattern admits, at a length the member's
                // range admits: the refusal is about the job, not about the characters.
                "an identifier spanning the whole admitted character class".to_string(),
                "aZ-_09".to_string(),
            ),
            (
                "a real identifier with its last character dropped".to_string(),
                shortened.clone(),
            ),
            (
                "a real identifier with a character changed".to_string(),
                format!("{shortened}Z"),
            ),
        ];
        for (sibling, sibling_job) in &minted {
            if sibling.get != analysis.get {
                cases.push((
                    format!("an identifier {} minted", sibling.start),
                    sibling_job.clone(),
                ));
            }
        }

        for (how, job_id) in &cases {
            let case = format!("{} given {how}", analysis.get);
            let reply = call(&router, analysis.get, json!({ "JobId": job_id })).await;
            assert_not_found(&case, &reply, job_id);
            answered.insert(reply.string("Message").unwrap_or_default());
        }

        // The job this analysis DID start is still reported, so the refusals above are about
        // the identifier naming no job of this analysis and not about the store.
        let reply = call(&router, analysis.get, json!({ "JobId": own_job })).await;
        assert_eq!(
            reply.status, 200,
            "case {:?}: the job this analysis started is still reported, got {} with {:?}",
            analysis.get, reply.status, reply.body
        );
    }

    assert_eq!(
        answered,
        std::collections::BTreeSet::from([VIDEO_JOB_NOT_FOUND_MESSAGE.to_string()]),
        "the family answers ONE sentence for every unknown identifier, got {answered:?}"
    );
}

/// A job record of `analysis` as a `Start…` of the family writes it, started at `started_at`.
fn recorded_job(job_id: &str, analysis: &str, started_at: SystemTime) -> VideoJob {
    VideoJob::new(
        job_id.to_string(),
        analysis,
        VideoLocation {
            bucket: BUCKET.to_string(),
            name: KEY.to_string(),
            version: None,
        },
        started_at,
    )
}

/// The one shared resolution path the family runs words the refusal the same way for every
/// identifier it cannot resolve, at every instant of a job's life: the identifier is not part
/// of the sentence, so the sentence does not vary with it.
#[tokio::test]
async fn the_shared_resolution_path_words_every_unresolved_identifier_alike() {
    let started_at = UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let store = state::service_state(&*engine).expect("the service's own store on this engine");

    // One job per analysis, each under an identifier minted the way a `Start…` of the family
    // mints one ([`state::new_job_id`]), so the rows below are handed the identifiers the
    // production path really writes rather than values invented for the test.
    let recorded: Vec<(&Analysis, String)> = FAMILY
        .iter()
        .map(|analysis| (analysis, state::new_job_id()))
        .collect();
    for (analysis, job_id) in &recorded {
        store
            .lock()
            .video_jobs
            .record(recorded_job(job_id, analysis.start, started_at));
    }

    // Each row asks one analysis for an identifier it cannot resolve, at an instant of the
    // job's life: before anything is due, and long after everything is.
    let mut worded = std::collections::BTreeSet::new();
    for (analysis, own_job) in &recorded {
        let mut unresolvable: Vec<(String, String)> = vec![
            (
                "an identifier the store holds no job under".to_string(),
                "no-such-job".to_string(),
            ),
            (
                "the shortest identifier the model admits".to_string(),
                "j".to_string(),
            ),
            (
                "a minted identifier this store never recorded".to_string(),
                state::new_job_id(),
            ),
        ];
        // Every other analysis of the family recorded a job above, so these rows hand one
        // analysis each sibling's own minted identifier.
        for (sibling, sibling_job) in &recorded {
            if sibling.start != analysis.start {
                unresolvable.push((
                    format!("the identifier {} recorded its job under", sibling.start),
                    sibling_job.clone(),
                ));
            }
        }
        assert!(
            !unresolvable.iter().any(|(_, id)| id == own_job),
            "no row may name the identifier {own_job:?} this analysis did record"
        );

        for (how, job_id) in &unresolvable {
            for (when, now) in [
                ("before the job it does not name would be due", started_at),
                (
                    "long after every job of the store is due",
                    started_at + Duration::from_secs(86_400),
                ),
            ] {
                let case = format!("{} given {how}, {when}", analysis.start);
                let reason = video_report::report(&store, analysis.start, job_id, now)
                    .expect_err(&format!("case {case:?}: the identifier must not resolve"));
                assert!(
                    matches!(reason, NotReported::UnknownJob(_)),
                    "case {case:?}: expected an unknown job, got {reason:?}"
                );
                assert_eq!(
                    reason.message(),
                    VIDEO_JOB_NOT_FOUND_MESSAGE,
                    "case {case:?}: expected {VIDEO_JOB_NOT_FOUND_MESSAGE:?}, got {:?}",
                    reason.message()
                );
                worded.insert(reason.message().to_string());
            }
        }
    }

    assert_eq!(
        worded,
        std::collections::BTreeSet::from([VIDEO_JOB_NOT_FOUND_MESSAGE.to_string()]),
        "the shared path words one sentence for every unresolved identifier, got {worded:?}"
    );

    // Reads only: every job the test recorded is still the job the store holds, resolvable by
    // its own analysis.
    for (analysis, own_job) in &recorded {
        let reported = video_report::report(&store, analysis.start, own_job, started_at)
            .expect("the job its own analysis recorded still resolves");
        assert_eq!(
            &reported.job.job_id, own_job,
            "the resolution path reports the job it was asked for, got {:?}",
            reported.job.job_id
        );
    }
}
