// SPDX-License-Identifier: CC0-1.0

//! `DeleteMediaPipeline`, end to end over HTTP.
//!
//! The wire harness is the sibling suite's ([`crate::kinesis_video_stream_pool_lifecycle`]):
//! one `MultiServiceRouter` with this service mounted on one shared engine, so every
//! assertion here is about the emulator's HTTP behaviour rather than an internal helper.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one row:
//!
//! * a delete removes the media pipeline the requested id names, WHATEVER KIND it is, so
//!   every later read of that id — the media-pipeline read, the listing and the kind's own
//!   read — reports it absent, while its neighbours are untouched;
//! * what is addressed UNDER a deleted pipeline goes with it: the tags it carried and, for
//!   a media insights pipeline, the speaker search tasks started on it;
//! * an id no live pipeline of any kind carries is the modelled 404 `NotFoundException`,
//!   which is also what deleting the same pipeline twice answers;
//! * an id outside the modelled `GuidString` constraints never reaches the store, so it
//!   deletes nothing.

use serde_json::{json, Value};

use crate::kinesis_video_stream_pool_lifecycle::{
    encode_label, Emulator, Response, ACCOUNT, REGION,
};
use crate::media_insights_pipeline_status::configuration_arn;

/// The routes this suite drives, from `smithy_query(query="digest")`.
const MEDIA_PIPELINES: &str = "/sdk-media-pipelines";
const CAPTURE_PIPELINES: &str = "/sdk-media-capture-pipelines";
const CONCATENATION_PIPELINES: &str = "/sdk-media-concatenation-pipelines";
const INSIGHTS_PIPELINES: &str = "/media-insights-pipelines";
const TAGS: &str = "/tags";

/// The wire error-shape name restJson1 resolves from `x-amzn-errortype`.
const NOT_FOUND_EXCEPTION: &str = "NotFoundException";

/// The `ErrorCode` value the modelled `NotFoundException` carries in its body `Code`
/// member, from `smithy_query(query="shape",shape="ErrorCode")`.
const ERROR_CODE_NOT_FOUND: &str = "NotFound";

/// A well-formed `MediaPipelineId` (the modelled 36-character `GuidString`) that no create
/// in this suite mints.
const UNMINTED_GUID: &str = "11111111-1111-4111-8111-111111111111";

/// One created media pipeline, as the rows name it.
struct Pipeline {
    id: String,
    arn: String,
    /// The `MediaPipeline` member a read of this id populates.
    member: &'static str,
    /// The kind's OWN read route, for the kinds that model one.
    own_read: Option<String>,
}

/// The pipeline kinds the delete rule is asserted over: every kind this service can mint
/// today, each created through its own create operation and carrying a tag, so what the
/// delete has to take with it is there to begin with.
const KINDS: [&str; 3] = [
    "a media capture pipeline",
    "a media insights pipeline",
    "a media concatenation pipeline",
];

/// Create a media pipeline of `kind`, tagged `tag`, and answer what the rows assert on.
async fn create_kind(emulator: &Emulator, kind: &str, tag: &str) -> Pipeline {
    match kind {
        "a media capture pipeline" => create_capture(emulator, tag).await,
        "a media insights pipeline" => {
            let configuration = configuration_arn(emulator, &format!("conf-{tag}")).await;
            let created = emulator
                .call(
                    "POST",
                    INSIGHTS_PIPELINES,
                    Some(json!({
                        "MediaInsightsPipelineConfigurationArn": configuration,
                        "Tags": [{ "Key": "owner", "Value": tag }],
                    })),
                )
                .await;
            assert_eq!(
                created.status, 201,
                "case {kind:?}: the pipeline must be created, got {} body {:?}",
                created.status, created.body
            );
            Pipeline {
                id: created.str_at("/MediaInsightsPipeline/MediaPipelineId"),
                arn: created.str_at("/MediaInsightsPipeline/MediaPipelineArn"),
                member: "MediaInsightsPipeline",
                own_read: None,
            }
        }
        "a media concatenation pipeline" => {
            // A concatenation reads a capture pipeline's output, so the source is a capture
            // pipeline this account holds.
            let source = create_capture(emulator, &format!("{tag}-source")).await;
            let created = emulator
                .call(
                    "POST",
                    CONCATENATION_PIPELINES,
                    Some(json!({
                        "Sources": [{
                            "Type": "MediaCapturePipeline",
                            "MediaCapturePipelineSourceConfiguration": {
                                "MediaPipelineArn": source.arn,
                                "ChimeSdkMeetingConfiguration": {
                                    "ArtifactsConfiguration": {
                                        "Audio": { "State": "Enabled" },
                                        "Video": { "State": "Enabled" },
                                        "Content": { "State": "Disabled" },
                                        "DataChannel": { "State": "Enabled" },
                                        "TranscriptionMessages": { "State": "Disabled" },
                                        "MeetingEvents": { "State": "Enabled" },
                                        "CompositedVideo": { "State": "Disabled" },
                                    },
                                },
                            },
                        }],
                        "Sinks": [{
                            "Type": "S3Bucket",
                            "S3BucketSinkConfiguration": {
                                "Destination": "arn:aws:s3:::chime-concat-artifacts/out",
                            },
                        }],
                        "Tags": [{ "Key": "owner", "Value": tag }],
                    })),
                )
                .await;
            assert_eq!(
                created.status, 201,
                "case {kind:?}: the pipeline must be created, got {} body {:?}",
                created.status, created.body
            );
            Pipeline {
                id: created.str_at("/MediaConcatenationPipeline/MediaPipelineId"),
                arn: created.str_at("/MediaConcatenationPipeline/MediaPipelineArn"),
                member: "MediaConcatenationPipeline",
                own_read: None,
            }
        }
        other => panic!("no create is wired for {other:?}"),
    }
}

/// Create one media capture pipeline, tagged `tag`.
async fn create_capture(emulator: &Emulator, tag: &str) -> Pipeline {
    let created = emulator
        .call(
            "POST",
            CAPTURE_PIPELINES,
            Some(json!({
                "SourceType": "ChimeSdkMeeting",
                "SourceArn": format!("arn:aws:chime:{REGION}:{ACCOUNT}:meeting/meet-{tag}"),
                "SinkType": "S3Bucket",
                "SinkArn": "arn:aws:s3:::chime-captures/captures",
                "Tags": [{ "Key": "owner", "Value": tag }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "case setup {tag:?}: the capture pipeline must be created, got {} body {:?}",
        created.status, created.body
    );
    let id = created.str_at("/MediaCapturePipeline/MediaPipelineId");
    Pipeline {
        arn: created.str_at("/MediaCapturePipeline/MediaPipelineArn"),
        member: "MediaCapturePipeline",
        own_read: Some(format!("{CAPTURE_PIPELINES}/{id}")),
        id,
    }
}

/// `DELETE /sdk-media-pipelines/{MediaPipelineId}`.
async fn delete_pipeline(emulator: &Emulator, media_pipeline_id: &str) -> Response {
    emulator
        .call(
            "DELETE",
            &format!("{MEDIA_PIPELINES}/{}", encode_label(media_pipeline_id)),
            None,
        )
        .await
}

/// Every `MediaPipelineId` a `ListMediaPipelines` page reports.
async fn listed_ids(emulator: &Emulator) -> Vec<String> {
    let listed = emulator.call("GET", MEDIA_PIPELINES, None).await;
    assert_eq!(
        listed.status, 200,
        "the listing must be served, got {} body {:?}",
        listed.status, listed.body
    );
    listed
        .body
        .pointer("/MediaPipelines")
        .and_then(Value::as_array)
        .map(|pipelines| {
            pipelines
                .iter()
                .map(|pipeline| {
                    pipeline["MediaPipelineId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `GET /tags?arn=…`, the family's shared tag-listing route.
async fn list_tags(emulator: &Emulator, arn: &str) -> Response {
    emulator
        .call("GET", &format!("{TAGS}?arn={}", encode_label(arn)), None)
        .await
}

/// The tag keys the family's tagging route reports for `arn`.
async fn tag_keys(emulator: &Emulator, arn: &str) -> Vec<String> {
    let listed = list_tags(emulator, arn).await;
    assert_eq!(
        listed.status, 200,
        "the tags of {arn} must be served, got {} body {:?}",
        listed.status, listed.body
    );
    listed
        .body
        .pointer("/Tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .map(|tag| tag["Key"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Assert `response` is this service's modelled 404 `NotFoundException`, in the restJson1
/// error framing, echoing no part of the request.
fn assert_not_found(case: &str, response: &Response, requested_id: &str) {
    assert_eq!(
        response.status, 404,
        "case {case:?}: expected the modelled 404, got {} body {:?}",
        response.status, response.body
    );
    assert_eq!(
        response.error_code(),
        NOT_FOUND_EXCEPTION,
        "case {case:?}: expected the modelled error shape, got {:?}",
        response.body
    );
    assert_eq!(
        response.str_at("/Code"),
        ERROR_CODE_NOT_FOUND,
        "case {case:?}: expected the modelled ErrorCode, got {:?}",
        response.body
    );
    let message = response.str_at("/Message");
    assert!(
        !message.is_empty() && !message.contains(requested_id),
        "case {case:?}: the refusal must say what was not found without echoing the \
         requested id, got {message:?}"
    );
    assert!(
        !response.str_at("/RequestId").is_empty(),
        "case {case:?}: every error of this service carries a RequestId: {:?}",
        response.body
    );
}

/// RULE: a delete removes the media pipeline the requested id names, whatever kind it is,
/// so every later read of that id reports it absent and the tags it carried are gone, while
/// its neighbours still serve; deleting it again is the same 404 as deleting an id nothing
/// was ever created under.
#[tokio::test]
async fn a_delete_removes_a_pipeline_of_every_kind_and_every_later_read_reports_it_absent() {
    for kind in KINDS {
        let emulator = Emulator::new();
        let target = create_kind(&emulator, kind, "target").await;
        // A neighbour of another kind, so what the delete removes is one record and not
        // whatever the store happens to hold.
        let neighbour = create_kind(&emulator, "a media insights pipeline", "neighbour").await;

        // Before: the pipeline reads back as its own kind and carries its tag.
        let read = emulator
            .call("GET", &format!("{MEDIA_PIPELINES}/{}", target.id), None)
            .await;
        assert_eq!(
            read.status, 200,
            "case {kind:?}: the created pipeline must be readable, got {} body {:?}",
            read.status, read.body
        );
        assert!(
            read.body
                .pointer(&format!("/MediaPipeline/{}", target.member))
                .is_some(),
            "case {kind:?}: the read must populate {}, got {:?}",
            target.member,
            read.body
        );
        assert_eq!(
            tag_keys(&emulator, &target.arn).await,
            vec!["owner".to_string()],
            "case {kind:?}: the tag the create carried must be the resource's own"
        );
        let listed_before = listed_ids(&emulator).await;
        assert!(
            listed_before.contains(&target.id),
            "case {kind:?}: the listing must report the created pipeline, got {listed_before:?}"
        );

        // The delete: the modelled 204 with an empty body.
        let deleted = delete_pipeline(&emulator, &target.id).await;
        assert_eq!(
            deleted.status, 204,
            "case {kind:?}: expected the modelled 204, got {} body {:?}",
            deleted.status, deleted.body
        );
        assert_eq!(
            deleted.body,
            Value::Null,
            "case {kind:?}: the modelled output shape has no members, got {:?}",
            deleted.body
        );

        // After: every later read of that id reports it absent.
        assert_not_found(
            &format!("{kind} / the media-pipeline read after the delete"),
            &emulator
                .call("GET", &format!("{MEDIA_PIPELINES}/{}", target.id), None)
                .await,
            &target.id,
        );
        if let Some(own_read) = &target.own_read {
            assert_not_found(
                &format!("{kind} / the kind's own read after the delete"),
                &emulator.call("GET", own_read, None).await,
                &target.id,
            );
        }
        let listed_after = listed_ids(&emulator).await;
        assert!(
            !listed_after.contains(&target.id),
            "case {kind:?}: the listing must not report the deleted pipeline, got \
             {listed_after:?}"
        );
        assert_eq!(
            listed_after.len(),
            listed_before.len() - 1,
            "case {kind:?}: exactly one record must have gone, got {listed_after:?} from \
             {listed_before:?}"
        );
        assert!(
            listed_after.contains(&neighbour.id),
            "case {kind:?}: the neighbour must be untouched, got {listed_after:?}"
        );
        assert_eq!(
            emulator
                .call("GET", &format!("{MEDIA_PIPELINES}/{}", neighbour.id), None)
                .await
                .status,
            200,
            "case {kind:?}: the neighbour must still be readable"
        );
        assert_eq!(
            tag_keys(&emulator, &neighbour.arn).await,
            vec!["owner".to_string()],
            "case {kind:?}: the neighbour must keep its own tags"
        );

        // The tags the deleted pipeline carried are gone with it: the resource the tagging
        // route would address no longer exists, so that route reports it absent too.
        assert_not_found(
            &format!("{kind} / the tagging route after the delete"),
            &list_tags(&emulator, &target.arn).await,
            &target.id,
        );

        // Deleting it a second time is the same refusal as deleting an id nothing holds.
        assert_not_found(
            &format!("{kind} / the second delete"),
            &delete_pipeline(&emulator, &target.id).await,
            &target.id,
        );
    }
}

/// RULE: an id no live pipeline of any kind carries is the modelled 404
/// `NotFoundException`, and the refusal changes nothing in the store.
#[tokio::test]
async fn a_delete_of_an_id_no_live_pipeline_carries_is_the_modelled_not_found() {
    let emulator = Emulator::new();
    let live = create_kind(&emulator, "a media capture pipeline", "live").await;
    let gone = create_kind(&emulator, "a media insights pipeline", "gone").await;
    assert_eq!(
        delete_pipeline(&emulator, &gone.id).await.status,
        204,
        "setup: the pipeline to be deleted must be deletable"
    );

    // The rows differ along what the resolution generalises over: a GUID nothing was
    // created under, the GUID of a pipeline since deleted, and a GUID one character from a
    // live pipeline's id.
    let rows = vec![
        (
            "a GUID nothing was created under",
            UNMINTED_GUID.to_string(),
        ),
        ("the GUID of a pipeline since deleted", gone.id.clone()),
        (
            "a GUID one character from a live pipeline's id",
            one_character_off(&live.id),
        ),
    ];
    for (case, media_pipeline_id) in rows {
        assert_not_found(
            case,
            &delete_pipeline(&emulator, &media_pipeline_id).await,
            &media_pipeline_id,
        );
    }

    // An id outside the modelled `GuidString` constraints is refused before the store is
    // reached, so it too deletes nothing.
    for (case, media_pipeline_id) in [
        ("an id shorter than the modelled length", "too-short"),
        (
            "an id of the modelled length that is no GUID",
            "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz",
        ),
        (
            "the pipeline's ARN, which is no GuidString",
            "arn:aws:chime:us-west-2:000000000000:media-pipeline/x",
        ),
    ] {
        let refused = delete_pipeline(&emulator, media_pipeline_id).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the modelled 400, got {} body {:?}",
            refused.status, refused.body
        );
    }

    // Through every one of those refusals the live pipeline is untouched.
    assert_eq!(
        listed_ids(&emulator).await,
        vec![live.id.clone()],
        "a refused delete must leave the store as it was"
    );
    assert_eq!(
        emulator
            .call("GET", &format!("{MEDIA_PIPELINES}/{}", live.id), None)
            .await
            .status,
        200,
        "a refused delete must leave the live pipeline readable"
    );
}

/// The same 36-character GUID as `id` with its last hexadecimal digit changed, so it is a
/// well-formed id of no stored pipeline.
fn one_character_off(id: &str) -> String {
    let (head, last) = id.split_at(id.len() - 1);
    let moved = if last == "0" { "1" } else { "0" };
    format!("{head}{moved}")
}

/// RULE: what is addressed UNDER a deleted pipeline goes with it — a speaker search task is
/// addressed under the media insights pipeline it was started on, so deleting that pipeline
/// makes the task unreadable and nothing can be started on it any more.
#[tokio::test]
async fn deleting_an_insights_pipeline_takes_the_tasks_addressed_under_it() {
    let emulator = Emulator::new();
    // The enrolment for the biometric feature is made out of band — no modelled operation
    // of this service carries it — so it is written to the store the handlers read.
    emulator.store().lock().set_voice_analytics_enabled(true);

    let pipeline = create_kind(&emulator, "a media insights pipeline", "tasks").await;
    let kept = create_kind(&emulator, "a media insights pipeline", "kept").await;

    let mut started: Vec<(String, String)> = Vec::new();
    for (on, identified) in [(&pipeline, "deleted"), (&kept, "kept")] {
        let task = emulator
            .call(
                "POST",
                &format!(
                    "{INSIGHTS_PIPELINES}/{}/speaker-search-tasks?operation=start",
                    encode_label(&on.id)
                ),
                Some(json!({
                    "VoiceProfileDomainArn":
                        format!("arn:aws:chime:{REGION}:{ACCOUNT}:voice-profile-domain/d-1"),
                })),
            )
            .await;
        assert_eq!(
            task.status, 201,
            "case {identified:?}: a task must start on a stored pipeline, got {} body {:?}",
            task.status, task.body
        );
        started.push((
            on.id.clone(),
            task.str_at("/SpeakerSearchTask/SpeakerSearchTaskId"),
        ));
    }

    // Both tasks read back while both pipelines are live.
    for (pipeline_id, task_id) in &started {
        assert_eq!(
            read_task(&emulator, pipeline_id, task_id).await.status,
            200,
            "a started task must be readable while its pipeline is live"
        );
    }

    assert_eq!(
        delete_pipeline(&emulator, &pipeline.id).await.status,
        204,
        "the pipeline carrying a task must be deletable"
    );

    // The task addressed under the deleted pipeline is unreadable, and nothing can be
    // started on it any more; the other pipeline's task is untouched.
    let (deleted_pipeline, deleted_task) = &started[0];
    assert_not_found(
        "the task of a deleted pipeline",
        &read_task(&emulator, deleted_pipeline, deleted_task).await,
        deleted_task,
    );
    assert_not_found(
        "a start on a deleted pipeline",
        &emulator
            .call(
                "POST",
                &format!(
                    "{INSIGHTS_PIPELINES}/{}/speaker-search-tasks?operation=start",
                    encode_label(deleted_pipeline)
                ),
                Some(json!({
                    "VoiceProfileDomainArn":
                        format!("arn:aws:chime:{REGION}:{ACCOUNT}:voice-profile-domain/d-1"),
                })),
            )
            .await,
        deleted_pipeline,
    );
    let (kept_pipeline, kept_task) = &started[1];
    assert_eq!(
        read_task(&emulator, kept_pipeline, kept_task).await.status,
        200,
        "the task of a pipeline that was not deleted must still be readable"
    );
}

/// Read the speaker search task `task_id` names on the pipeline `pipeline_id` names.
async fn read_task(emulator: &Emulator, pipeline_id: &str, task_id: &str) -> Response {
    emulator
        .call(
            "GET",
            &format!(
                "{INSIGHTS_PIPELINES}/{}/speaker-search-tasks/{task_id}",
                encode_label(pipeline_id)
            ),
            None,
        )
        .await
}
