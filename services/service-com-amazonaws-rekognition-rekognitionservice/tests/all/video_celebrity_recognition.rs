// SPDX-License-Identifier: CC0-1.0

//! The CELEBRITY RECOGNITION of a stored video end to end over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.StartCelebrityRecognition` /
//! `.GetCelebrityRecognition`), dispatched through the same [`MultiServiceRouter`] the
//! production emulator mounts, with this service and the emulator's own Amazon S3 on ONE
//! engine — the video an analysis runs on is always an object of the object store
//! (`smithy_query(query="shape",shape="Video")` models `S3Object` as its only member).
//!
//! THE RULE UNDER TEST: `StartCelebrityRecognition` records a stored-video analysis JOB — it
//! establishes that the object store serves the video the request names, mints a `JobId` and
//! answers with it, a `ClientRequestToken` makes the start idempotent ("if you use the same
//! token with multiple StartCelebrityRecognition requests, the same JobId is returned") and a
//! video it cannot reach is refused with the modelled error for the reason — and
//! `GetCelebrityRecognition` REPORTS that job under that identifier: the status the clock owes
//! it, the job's own identity, the media's measured properties, and "detected celebrities and
//! the time(s) they are detected in an array (Celebrities) of CelebrityRecognition objects",
//! each carrying "information about the celebrity in a CelebrityDetail object and the time,
//! Timestamp, the celebrity was detected". A reported celebrity is a face the analysis measured
//! in a frame resolved against the celebrities this service holds, so its `Id` is the key of
//! the documented follow-on lookup — "the CelebrityDetail object includes the celebrity
//! identifer and additional information urls. If you don't store the additional information
//! urls, you can get them later by calling GetCelebrityInfo with the celebrity identifer" — and
//! "no information is returned for faces not recognized as celebrities". The array is "sorted
//! by time (milliseconds from the start of the video)" unless the request asks for `ID`, it is
//! served a page at a time, an identifier naming no job of this analysis and a cursor no page of
//! it minted are each refused with the modelled error, and reporting a job writes nothing.
//!
//! The tables span what the rule generalises over: which object the video names (one key per
//! container extension `Video` documents, one under a key prefix), which optional members the
//! start carries and at what values (`JobTag`, `NotificationChannel`, both, neither), which
//! member a reused token differs in, how an unreachable video is unreachable, which sorting the
//! report asks for (none, each value the enum admits) and how large a page is cut. The clip is
//! ENCODED here from the same drawn portrait the still-image suites submit, so each assertion
//! compares the service's answer against the picture the test drew.
//!
//! The one thing the clock owes a job is waited for as a CONDITION: a job is polled until it
//! reports SUCCEEDED, under a deadline generous enough that a loaded host still reaches it, and
//! nothing here asserts on elapsed time.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The router harness with the object store mounted, the dispatch helpers, the reduced reply, the
// drawn portrait and the encoded fixture clip all come from the suites that already own them.
use crate::face_collections::{bytes_image, call, Reply};
use crate::face_detection::{harness_with_object_store, s3};
use crate::video_measured_face_detection::{fixture_clip, portrait, CLIP_FRAMES, CLIP_RATE};

/// The bucket the media of this suite lives in, and one the store never holds.
const BUCKET: &str = "rekognition-celebrity-videos";
const ABSENT_BUCKET: &str = "rekognition-celebrity-videos-missing";

/// Where the real clip and the object that is not a container at all are staged.
const CLIP_KEY: &str = "celebrities/clip.mp4";
const OPAQUE_KEY: &str = "celebrities/not-a-video.mp4";

/// The keys the cheap rows of this suite stage an object at: one per container format `Video`
/// documents as supported ("the supported file formats are .mp4, .mov and .avi",
/// `smithy_query(query="shape",shape="Video")`), with one under a key prefix because a key is a
/// key whatever it looks like. Their bytes are not a container, so a start on one of them
/// establishes that the object is SERVED and measures nothing of the media.
const STAGED_KEYS: &[&str] = &[
    "celebrities/named.mp4",
    "celebrities/named.mov",
    "celebrities/named.avi",
    "celebrities/recordings/2026/01/named.mp4",
];

/// The members of a reported face the detector MEASURES, which are exactly "the default facial
/// attributes (BoundingBox, Confidence, Landmarks, Pose, and Quality)" this operation documents
/// as the ones it returns.
const MEASURED_MEMBERS: [&str; 5] = ["BoundingBox", "Confidence", "Landmarks", "Pose", "Quality"];

/// Members of a `FaceDetail` a classifier would have had to judge, and no classifier runs in
/// this process (`smithy_query(query="shape",shape="FaceDetail")` lists the shape's members).
const UNJUDGED_MEMBERS: [&str; 5] = [
    "AgeRange",
    "Emotions",
    "Smile",
    "FaceOccluded",
    "EyeDirection",
];

/// Every value a `KnownGender.Type` may carry: "the known gender identity can be Male, Female,
/// Nonbinary, or Unlisted" (`smithy_query(query="shape",shape="KnownGenderType")`).
const KNOWN_GENDERS: [&str; 4] = ["Male", "Female", "Nonbinary", "Unlisted"];

/// The sortings a report may ask for: none, and each value the enum admits ("specify ID to sort
/// by the celebrity identifier, specify TIMESTAMP to sort by the time the celebrity was
/// recognized", `smithy_query(query="shape",shape="CelebrityRecognitionSortBy")`).
const SORTINGS: [Option<&str>; 3] = [None, Some("TIMESTAMP"), Some("ID")];

/// The wording a `JobId` naming no job of the asked analysis is refused with, and the one a
/// cursor no page of it minted is refused with. Fixed text for the class: no part of either
/// comes from the request.
const VIDEO_JOB_NOT_FOUND_MESSAGE: &str = "Could not find JobId";
const INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token";

/// The wording AWS answers an object it could not read the metadata of with, and the sentences
/// each way of naming the video INCOMPLETELY is refused with: fixed text per condition, naming
/// the half of the reference that is missing and nothing of the request.
const UNREADABLE_OBJECT_MESSAGE: &str =
    "Unable to get object metadata from S3. Check object key, region and/or access permissions.";
const MISSING_VIDEO_LOCATION_MESSAGE: &str = "S3 location of input video file not specified.";
const MISSING_BUCKET_MESSAGE: &str =
    "The bucket name parameter must be specified when requesting an object's metadata";
const MISSING_KEY_MESSAGE: &str =
    "The key parameter must be specified when requesting an object's metadata";

/// How long a job is given to reach its terminal status, and how often it is looked at while it
/// has not. The deadline is generous — far beyond the span the store owes the transition at —
/// because what is waited for is the CONDITION and not an elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The sentence a reused `ClientRequestToken` that names a different request is refused with:
/// fixed text QUOTING the token the request sent, which is the one value of the request it
/// carries.
fn idempotent_mismatch_message(token: &str) -> String {
    format!("The ClientRequestToken: '{token}' you have supplied is already in use.")
}

/// The emulator with the real clip, the opaque object and the cheap staged objects in
/// [`BUCKET`].
async fn seeded() -> MultiServiceRouter {
    let router = harness_with_object_store();
    assert_eq!(
        s3(&router, &format!("/{BUCKET}"), &[]).await,
        200,
        "the video bucket must be created first"
    );
    assert_eq!(
        s3(&router, &format!("/{BUCKET}/{CLIP_KEY}"), &fixture_clip()).await,
        200,
        "the fixture clip must be stored"
    );
    assert_eq!(
        s3(
            &router,
            &format!("/{BUCKET}/{OPAQUE_KEY}"),
            b"not a container at all"
        )
        .await,
        200,
        "the opaque object must be stored"
    );
    for key in STAGED_KEYS {
        assert_eq!(
            s3(&router, &format!("/{BUCKET}/{key}"), b"stored-video-object").await,
            200,
            "the object {key} must be stored"
        );
    }
    router
}

/// The request body a start on `key` with the members `extra` carries is made of.
fn start_body(key: &str, extra: Value) -> Value {
    let mut body = json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": key } } });
    let members = body.as_object_mut().expect("the request is an object");
    for (member, value) in extra.as_object().expect("the extra members are an object") {
        members.insert(member.clone(), value.clone());
    }
    body
}

/// One `StartCelebrityRecognition` call.
async fn start(router: &MultiServiceRouter, key: &str, extra: Value) -> Reply {
    call(router, "StartCelebrityRecognition", start_body(key, extra)).await
}

/// The `JobId` a start on `key` answers with, with the start's success already checked.
async fn started(router: &MultiServiceRouter, case: &str, key: &str, extra: Value) -> String {
    let reply = start(router, key, extra).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: the start must be carried out, got {} with {:?}",
        reply.status, reply.body
    );
    let job_id = reply.string("JobId").unwrap_or_else(|| {
        panic!(
            "case {case:?}: a start answers with a JobId, got {:?}",
            reply.body
        )
    });
    // `JobId` is `@length 1..64`, `@pattern ^[a-zA-Z0-9-_]+$`
    // (`smithy_query(query="operation",operation="StartCelebrityRecognition")`).
    assert!(
        (1..=64).contains(&job_id.len())
            && job_id
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_'),
        "case {case:?}: a minted JobId satisfies its own constraints, got {job_id:?}"
    );
    job_id
}

/// One `GetCelebrityRecognition` read of `job_id`, with the choices `extra` makes.
async fn report(router: &MultiServiceRouter, job_id: &str, extra: Value) -> Reply {
    let mut body = extra;
    body.as_object_mut()
        .expect("the extra members are an object")
        .insert("JobId".to_string(), json!(job_id));
    call(router, "GetCelebrityRecognition", body).await
}

/// Read the job until it reports its terminal status, or until [`SETTLE_DEADLINE`] has passed
/// without it doing so.
async fn finished(router: &MultiServiceRouter, case: &str, job_id: &str, extra: Value) -> Reply {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = report(router, job_id, extra.clone()).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: reading a job the service started must answer, got {} with {:?}",
            reply.status, reply.body
        );
        if reply.string("JobStatus").as_deref() == Some("SUCCEEDED") {
            return reply;
        }
        assert_eq!(
            reply.string("JobStatus").as_deref(),
            Some("IN_PROGRESS"),
            "case {case:?}: a job is reported running until it is finished, got {:?}",
            reply.body
        );
        assert!(
            reply.field("Celebrities").is_none(),
            "case {case:?}: an analysis that is still running reports no result, got {:?}",
            reply.body
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job must reach SUCCEEDED, last answer {:?}",
            reply.body
        );
        // The poll waits for the CONDITION; the interval is only how often it looks again.
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The identifier of the celebrity one reported recognition names.
fn reported_id(case: &str, recognition: &Value) -> String {
    recognition
        .get("Celebrity")
        .and_then(|celebrity| celebrity.get("Id"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: a recognition names the celebrity it is, got {recognition:?}")
        })
        .to_string()
}

/// The moment of the media one reported recognition was made at.
fn reported_at(case: &str, recognition: &Value) -> i64 {
    recognition
        .get("Timestamp")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| {
            panic!("case {case:?}: a recognition carries its moment, got {recognition:?}")
        })
}

/// How many celebrities the still-image operation reports for the very picture the clip's frames
/// show, through the operation whose whole job is reporting them: what the clip's frames can
/// carry at most, and the fixture's own precondition.
async fn celebrities_in_the_picture(router: &MultiServiceRouter) -> usize {
    let reply = call(
        router,
        "RecognizeCelebrities",
        json!({ "Image": bytes_image(&portrait().png()) }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "the same picture must be recognisable as an image, got {} with {:?}",
        reply.status, reply.body
    );
    reply.list("CelebrityFaces").len()
}

/// RULE: a start on a served object records a job and answers with its identifier, and that
/// identifier reports the job back — its own identity, the video it runs on and the tag it was
/// given — for every way the video is named and every set of optional members a start may carry.
#[tokio::test]
async fn a_started_job_is_reported_back_under_the_identifier_the_start_answered_with() {
    let router = seeded().await;
    let channel = json!({
        "SNSTopicArn": "arn:aws:sns:us-east-1:123456789012:AmazonRekognitionCelebrities",
        "RoleArn": "arn:aws:iam::123456789012:role/AmazonRekognitionServiceRole",
    });
    let member_sets: Vec<(&str, Value)> = vec![
        ("no optional member", json!({})),
        ("a job tag", json!({ "JobTag": "celebrity-group-1" })),
        ("a notification channel", json!({ "NotificationChannel": channel })),
        (
            "a job tag and a notification channel",
            json!({ "JobTag": "celebrity.group:2+a=b/c", "NotificationChannel": channel }),
        ),
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for key in STAGED_KEYS {
        for (how, extra) in &member_sets {
            let case = format!("{key} started with {how}");
            let job_id = started(&router, &case, key, extra.clone()).await;
            assert!(
                minted.insert(job_id.clone()),
                "case {case:?}: every start mints its own identifier, got {job_id:?} twice"
            );

            let reply = report(&router, &job_id, json!({})).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: the job must be reported, got {} with {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.string("JobId").as_deref(),
                Some(job_id.as_str()),
                "case {case:?}: the report names the job it was asked for, got {:?}",
                reply.body
            );
            assert_eq!(
                reply.field("Video").cloned(),
                Some(json!({ "S3Object": { "Bucket": BUCKET, "Name": key } })),
                "case {case:?}: the report names the video the start was given, got {:?}",
                reply.body
            );
            assert_eq!(
                reply.string("JobTag"),
                extra
                    .get("JobTag")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                "case {case:?}: the report carries the tag the start was given, got {:?}",
                reply.body
            );
            assert!(
                reply
                    .string("JobStatus")
                    .is_some_and(|status| status == "IN_PROGRESS" || status == "SUCCEEDED"),
                "case {case:?}: a job of this service is reported running or finished, got {:?}",
                reply.body
            );
            assert!(
                reply.field("StatusMessage").is_none(),
                "case {case:?}: no job of this service fails, so nothing describes one, got {:?}",
                reply.body
            );
        }
    }
}

/// RULE: a finished job reports the celebrities the analysis recognised in the clip's frames —
/// each at a moment of the media, carrying the identity its catalogue entry holds and the face
/// it was measured as — beside the clip's own measured properties, and reporting it changes
/// nothing.
#[tokio::test]
async fn a_finished_job_reports_the_celebrities_recognised_in_the_clips_frames() {
    let router = seeded().await;
    let in_the_picture = celebrities_in_the_picture(&router).await;
    assert!(
        in_the_picture > 0,
        "the fixture portrait must carry a recognisable celebrity for the clip's frames to \
         carry one"
    );
    let drawn = portrait();
    let span = i64::from(CLIP_FRAMES) * 1000 / i64::from(CLIP_RATE);

    let case = "the clip the test encoded";
    let job_id = started(&router, case, CLIP_KEY, json!({})).await;
    let reply = finished(&router, case, &job_id, json!({})).await;
    let recognised = reply.list("Celebrities");
    assert!(
        !recognised.is_empty(),
        "case {case:?}: the clip's frames carry the drawn face the catalogue names, got {:?}",
        reply.body
    );

    let mut last_at = -1i64;
    let mut at_this_moment: BTreeSet<String> = BTreeSet::new();
    for recognition in &recognised {
        let at = reported_at(case, recognition);
        assert!(
            (0..span).contains(&at),
            "case {case:?}: a recognition's moment is inside the clip's own span, got {at}"
        );
        assert!(
            at >= last_at,
            "case {case:?}: the array is sorted by time, got {at} after {last_at}"
        );
        if at != last_at {
            at_this_moment.clear();
        }
        last_at = at;

        let id = reported_id(case, recognition);
        assert!(
            at_this_moment.insert(id.clone()),
            "case {case:?}: one entry is one person, so {id:?} is named once per frame, got {:?}",
            reply.body
        );
        assert!(
            !id.is_empty() && id.chars().all(|character| character.is_ascii_alphanumeric()),
            "case {case:?}: an Id is a non-empty RekognitionUniqueId, got {id:?}"
        );

        let celebrity = recognition
            .get("Celebrity")
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            celebrity
                .get("Name")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.is_empty()),
            "case {case:?}: a recognised celebrity carries its Name, got {celebrity:?}"
        );
        assert!(
            celebrity
                .get("Urls")
                .and_then(Value::as_array)
                .is_some_and(|urls| !urls.is_empty()),
            "case {case:?}: a recognised celebrity carries its Urls, got {celebrity:?}"
        );
        let gender = celebrity
            .get("KnownGender")
            .and_then(|known| known.get("Type"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            KNOWN_GENDERS.contains(&gender.as_str()),
            "case {case:?}: a known gender is one of {KNOWN_GENDERS:?}, got {gender:?}"
        );
        let confidence = celebrity
            .get("Confidence")
            .and_then(Value::as_f64)
            .unwrap_or(-1.0);
        assert!(
            (0.0..=100.0).contains(&confidence),
            "case {case:?}: a match confidence is a percentage, got {confidence}"
        );
        // "Bounding box around the BODY of a celebrity": nothing here locates a body, so the
        // member is absent while the face's own box is reported with the face.
        assert!(
            celebrity.get("BoundingBox").is_none_or(Value::is_null),
            "case {case:?}: no body was located, so no box of one is reported, got {celebrity:?}"
        );
        let face = celebrity.get("Face").cloned().unwrap_or(Value::Null);
        for member in MEASURED_MEMBERS {
            assert!(
                face.get(member).is_some_and(|value| !value.is_null()),
                "case {case:?}: a measured face carries {member}, got {face:?}"
            );
        }
        for member in UNJUDGED_MEMBERS {
            assert!(
                face.get(member).is_none_or(Value::is_null),
                "case {case:?}: {member} is a judgement nothing here makes, got {face:?}"
            );
        }

        // The `Id` is the key of the documented follow-on lookup, which resolves it to the same
        // identity the recognition reported.
        let looked_up = call(&router, "GetCelebrityInfo", json!({ "Id": id })).await;
        assert_eq!(
            looked_up.status, 200,
            "case {case:?}: the Id {id:?} the report handed out must resolve, got {} with {:?}",
            looked_up.status, looked_up.body
        );
        for member in ["Name", "Urls", "KnownGender"] {
            assert_eq!(
                looked_up.field(member),
                celebrity.get(member).filter(|value| !value.is_null()),
                "case {case:?}: the lookup of {id:?} reports the same {member} as the report, \
                 got {:?} against {celebrity:?}",
                looked_up.body
            );
        }
    }

    // No frame can carry more recognitions than the picture it shows does.
    let moments: BTreeSet<i64> = recognised
        .iter()
        .map(|recognition| reported_at(case, recognition))
        .collect();
    for moment in &moments {
        let at_moment = recognised
            .iter()
            .filter(|recognition| reported_at(case, recognition) == *moment)
            .count();
        assert!(
            at_moment <= in_the_picture,
            "case {case:?}: the picture carries {in_the_picture} celebrity face(s), so the frame \
             at {moment} cannot carry {at_moment}"
        );
    }

    // The clip's own measured properties: the geometry the drawn portrait was encoded at, and
    // the span its pictures cover.
    let metadata = reply.field("VideoMetadata").cloned().unwrap_or(Value::Null);
    assert_eq!(
        metadata.get("FrameWidth").and_then(Value::as_i64),
        Some(i64::from(drawn.width)),
        "case {case:?}: the width the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("FrameHeight").and_then(Value::as_i64),
        Some(i64::from(drawn.height)),
        "case {case:?}: the height the clip's track declares, got {metadata:?}"
    );
    assert_eq!(
        metadata.get("DurationMillis").and_then(Value::as_i64),
        Some(span),
        "case {case:?}: the span the clip covers, got {metadata:?}"
    );

    // Reporting a job is a READ: the same request again answers exactly the same.
    let again = report(&router, &job_id, json!({})).await;
    assert_eq!(
        again.body, reply.body,
        "case {case:?}: reading a job must not change what a later caller sees"
    );
}

/// RULE: the recognitions are served a page at a time, each element exactly once, in the order
/// the sorting the request asked for puts them in — by the celebrity's identifier for `ID`, and
/// by the time of the media otherwise.
#[tokio::test]
async fn the_recognitions_are_sorted_as_asked_and_served_one_page_at_a_time() {
    let router = seeded().await;
    let case = "the clip read with each sorting";
    let job_id = started(&router, case, CLIP_KEY, json!({})).await;
    let whole = finished(&router, case, &job_id, json!({}))
        .await
        .list("Celebrities");
    assert!(
        !whole.is_empty(),
        "case {case:?}: the clip's frames carry the drawn face the catalogue names"
    );

    for sorting in SORTINGS {
        let case = format!("the sorting {sorting:?}");
        let mut extra = json!({});
        if let Some(sorting) = sorting {
            extra
                .as_object_mut()
                .expect("the members are an object")
                .insert("SortBy".to_string(), json!(sorting));
        }
        let sorted = report(&router, &job_id, extra.clone()).await.list("Celebrities");
        assert_eq!(
            sorted.len(),
            whole.len(),
            "case {case:?}: a sorting reports the same recognitions, got {} of {}",
            sorted.len(),
            whole.len()
        );
        let mut as_set: Vec<String> = sorted.iter().map(|value| value.to_string()).collect();
        let mut expected: Vec<String> = whole.iter().map(|value| value.to_string()).collect();
        as_set.sort();
        expected.sort();
        assert_eq!(
            as_set, expected,
            "case {case:?}: a sorting reorders the recognitions and changes none of them"
        );

        if sorting == Some("ID") {
            let mut last: Option<(String, i64)> = None;
            for recognition in &sorted {
                let id = reported_id(&case, recognition);
                let at = reported_at(&case, recognition);
                if let Some((previous_id, previous_at)) = last {
                    assert!(
                        id >= previous_id,
                        "case {case:?}: sorted by celebrity, got {id:?} after {previous_id:?}"
                    );
                    if id == previous_id {
                        assert!(
                            at >= previous_at,
                            "case {case:?}: one celebrity's own recognitions keep the order of \
                             the media, got {at} after {previous_at}"
                        );
                    }
                }
                last = Some((id, at));
            }
        } else {
            let mut last = -1i64;
            for recognition in &sorted {
                let at = reported_at(&case, recognition);
                assert!(
                    at >= last,
                    "case {case:?}: sorted by time, got {at} after {last}"
                );
                last = at;
            }
        }

        // The same answer, cut into pages: every element is served exactly once and the pages
        // together are what one read serves.
        for size in [1usize, whole.len()] {
            let case = format!("{case} in pages of {size}");
            let mut served: Vec<Value> = Vec::new();
            let mut next: Option<String> = None;
            loop {
                let mut page_request = extra.clone();
                let members = page_request
                    .as_object_mut()
                    .expect("the members are an object");
                members.insert("MaxResults".to_string(), json!(size));
                if let Some(token) = next.as_deref() {
                    members.insert("NextToken".to_string(), json!(token));
                }
                let reply = report(&router, &job_id, page_request).await;
                let page = reply.list("Celebrities");
                assert!(
                    page.len() <= size,
                    "case {case:?}: a page of {size} serves at most that many, got {}",
                    page.len()
                );
                served.extend(page);
                next = reply.string("NextToken");
                if next.is_none() {
                    break;
                }
                assert!(
                    served.len() <= sorted.len(),
                    "case {case:?}: following the cursors serves each element once, got {} of {}",
                    served.len(),
                    sorted.len()
                );
            }
            assert_eq!(
                served, sorted,
                "case {case:?}: the pages serve exactly what one read serves"
            );
        }
    }
}

/// RULE: media this process cannot decode measured nothing, so its job still reaches SUCCEEDED
/// and recognises nobody, with no property of a video nothing read.
#[tokio::test]
async fn a_job_on_media_this_process_cannot_decode_recognises_nobody() {
    let router = seeded().await;
    let case = "an object that is not a container";
    let job_id = started(&router, case, OPAQUE_KEY, json!({})).await;
    let reply = finished(&router, case, &job_id, json!({})).await;
    assert!(
        reply.field("Celebrities").is_some() && reply.list("Celebrities").is_empty(),
        "case {case:?}: a job that measured nothing reports the empty array, got {:?}",
        reply.body
    );
    for member in ["VideoMetadata", "NextToken", "StatusMessage"] {
        assert!(
            reply.field(member).is_none(),
            "case {case:?}: {member} is not something this job measured, got {:?}",
            reply.field(member)
        );
    }
}

/// RULE: a `ClientRequestToken` makes the start idempotent — the same token with the same
/// request answers with the SAME job, and the same token with a request differing in any other
/// member is refused with the sentence that quotes that token, whichever member differs.
#[tokio::test]
async fn a_reused_token_answers_the_same_job_and_refuses_a_changed_request() {
    let router = seeded().await;
    let token = "celebrity-start-token-1";
    let first = json!({ "ClientRequestToken": token, "JobTag": "celebrity-group-1" });
    let case = "the first start under the token";
    let job_id = started(&router, case, STAGED_KEYS[0], first.clone()).await;

    // "If you use the same token with multiple StartCelebrityRecognition requests, the same
    // JobId is returned."
    for attempt in ["the second", "the third"] {
        let case = format!("{attempt} start of the same request under the token");
        let again = started(&router, &case, STAGED_KEYS[0], first.clone()).await;
        assert_eq!(
            again, job_id,
            "case {case:?}: the same token with the same request answers the same job"
        );
    }

    // One row per member of the request the token committed, each differing in that member
    // alone — the recorded case the issue was filed from is the one that changes the job tag.
    let channel = json!({
        "SNSTopicArn": "arn:aws:sns:us-east-1:123456789012:AmazonRekognitionCelebrities",
        "RoleArn": "arn:aws:iam::123456789012:role/AmazonRekognitionServiceRole",
    });
    let changed: Vec<(&str, &str, Value)> = vec![
        (
            "the job tag changed",
            STAGED_KEYS[0],
            json!({ "ClientRequestToken": token, "JobTag": "celebrity-group-2" }),
        ),
        (
            "the job tag dropped",
            STAGED_KEYS[0],
            json!({ "ClientRequestToken": token }),
        ),
        (
            "a notification channel added",
            STAGED_KEYS[0],
            json!({
                "ClientRequestToken": token,
                "JobTag": "celebrity-group-1",
                "NotificationChannel": channel,
            }),
        ),
        (
            "the video changed",
            STAGED_KEYS[1],
            json!({ "ClientRequestToken": token, "JobTag": "celebrity-group-1" }),
        ),
    ];
    for (case, key, extra) in &changed {
        let reply = start(&router, key, extra.clone()).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "IdempotentParameterMismatchException",
            "case {case:?}: expected __type IdempotentParameterMismatchException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message"),
            Some(idempotent_mismatch_message(token)),
            "case {case:?}: expected the sentence quoting the reused token, got {:?}",
            reply.body
        );
    }

    // A refused start committed nothing: the token still names the job it first started.
    let case = "the token after every refused reuse";
    let again = started(&router, case, STAGED_KEYS[0], first).await;
    assert_eq!(
        again, job_id,
        "case {case:?}: a refused start records nothing, so the token still names its job"
    );
}

/// RULE: a video this service cannot reach is refused with the modelled error for the reason —
/// an object the store does not serve is an unreadable S3 object, and a reference that names no
/// object is an invalid parameter, worded for the half that is missing.
#[tokio::test]
async fn a_video_this_service_cannot_reach_is_refused_for_the_reason() {
    let router = seeded().await;
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a key the bucket does not hold",
            json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": "celebrities/absent.mp4" } } }),
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
        ),
        (
            "a bucket the store does not hold",
            json!({ "Video": { "S3Object": { "Bucket": ABSENT_BUCKET, "Name": CLIP_KEY } } }),
            "InvalidS3ObjectException",
            UNREADABLE_OBJECT_MESSAGE,
        ),
        (
            "a video that names no object at all",
            json!({ "Video": {} }),
            "InvalidParameterException",
            MISSING_VIDEO_LOCATION_MESSAGE,
        ),
        (
            "an object with no bucket",
            json!({ "Video": { "S3Object": { "Name": CLIP_KEY } } }),
            "InvalidParameterException",
            MISSING_BUCKET_MESSAGE,
        ),
        (
            "an object with no key",
            json!({ "Video": { "S3Object": { "Bucket": BUCKET } } }),
            "InvalidParameterException",
            MISSING_KEY_MESSAGE,
        ),
    ];
    for (case, body, code, message) in &cases {
        let reply = call(&router, "StartCelebrityRecognition", body.clone()).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            &reply.error_code(),
            code,
            "case {case:?}: expected __type {code}, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message").as_deref(),
            Some(*message),
            "case {case:?}: expected the sentence {message:?}, got {:?}",
            reply.body
        );
        assert!(
            reply.field("JobId").is_none(),
            "case {case:?}: a refused start mints no job, got {:?}",
            reply.body
        );
    }
}

/// RULE: a `JobId` naming no job of THIS analysis is refused as a resource that cannot be found,
/// and a `NextToken` no page of this analysis minted is refused as an invalid pagination token —
/// each with the one constant sentence of its class.
#[tokio::test]
async fn an_unknown_job_and_an_unminted_cursor_are_each_refused() {
    let router = seeded().await;
    let own = started(&router, "a job of this analysis", STAGED_KEYS[0], json!({})).await;
    let sibling = call(
        &router,
        "StartFaceDetection",
        json!({ "Video": { "S3Object": { "Bucket": BUCKET, "Name": STAGED_KEYS[0] } } }),
    )
    .await
    .string("JobId")
    .expect("the face analysis answers with a JobId");

    for (case, job_id) in [
        (
            "an identifier this service never minted",
            "0123456789abcdef".to_string(),
        ),
        (
            "an identifier another analysis of the family minted",
            sibling,
        ),
    ] {
        let reply = report(&router, &job_id, json!({})).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected __type ResourceNotFoundException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message").as_deref(),
            Some(VIDEO_JOB_NOT_FOUND_MESSAGE),
            "case {case:?}: expected the one constant sentence \
             {VIDEO_JOB_NOT_FOUND_MESSAGE:?}, got {:?}",
            reply.body
        );
    }

    // A cursor is scoped to the analysis that minted it, so a string no page of this one minted
    // names no position at all — however long it is, and whatever else the request asks for.
    for (case, cursor) in [
        ("a cursor no page of this service minted", "not-a-cursor".to_string()),
        ("the longest cursor the length admits", "c".repeat(255)),
    ] {
        let reply = report(&router, &own, json!({ "NextToken": cursor })).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "InvalidPaginationTokenException",
            "case {case:?}: expected __type InvalidPaginationTokenException, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.string("Message").as_deref(),
            Some(INVALID_PAGINATION_TOKEN_MESSAGE),
            "case {case:?}: expected the sentence {INVALID_PAGINATION_TOKEN_MESSAGE:?}, got {:?}",
            reply.body
        );
    }

    // The empty cursor the model admits (`PaginationToken`, `@length 0..255`) asks for the first
    // page rather than naming a position, so it is served.
    let reply = report(&router, &own, json!({ "NextToken": "" })).await;
    assert_eq!(
        reply.status, 200,
        "the empty cursor asks for the first page, got {} with {:?}",
        reply.status, reply.body
    );
}
