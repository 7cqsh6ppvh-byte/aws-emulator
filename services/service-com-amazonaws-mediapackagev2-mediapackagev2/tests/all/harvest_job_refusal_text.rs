// SPDX-License-Identifier: CC0-1.0

//! ONE rule, over every refusal the harvest-job surface makes and over the tag refusal
//! the creates share: a `ValidationException` this service raises is worded in the
//! crate's single form — `Validation error encountered at request.<member>: <the rule the
//! member failed>` — where `<member>` is the member the request carried the refused value
//! in, and the detail after it states the RULE, so it holds none of the caller's own
//! values.
//!
//! The rule is asserted over a SET of inputs per refusal class: the schedule window is
//! refused at several distances and at several instants, an unharvestable manifest is
//! named in each manifest family the model declares and mixed with published ones — both
//! the manifest the endpoint does not publish at all and the one it publishes with a
//! `FilterConfiguration` that PINS the window it serves, which the model names separately
//! (`HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`) — a job
//! whose work the clock has ENDED is refused for cancellation over several closed windows
//! (while a job this operation has already cancelled is answered the same success again,
//! as `@idempotent` requires), a pagination token the
//! service never issued is sent in several forms, and the tag ceiling is crossed on two
//! operations whose wire member name differs. The accepted rows are asserted too: a
//! refusal rule is only a rule if the requests it does NOT cover are still served.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::channel_lifecycle::error_type;
use crate::rejection_rule_and_negative_paths::{
    epoch_seconds_from_now, harvest_body, Answer, Emulator,
};
// The crate's ONE budget for waiting on the clock to END a harvest job, beside the waiter
// that owns it: this suite drives the data-plane-capable client, whose type that waiter
// cannot take, so it shares the budget rather than inventing a second one.
use crate::shared_entity_tag_precondition::{END_POLL_INTERVAL, END_POLL_LIMIT};

/// The fixed envelope every refused request is reported in
/// (`state::validation_message`).
const ENVELOPE: &str = "Validation error encountered at request";

/// The hierarchy every harvest-job row in this suite hangs off. The endpoint's container
/// type is `CMAF`, the one that serves all three harvestable manifest families (`TS`
/// serves no DASH manifest, per the model's `TS_CONTAINER_TYPE_WITH_DASH_MANIFEST`).
const GROUP: &str = "harvest-form-grp";
const CHANNEL: &str = "harvest-form-chan";
const ENDPOINT: &str = "harvest-form-ep";

/// The manifests the endpoint PUBLISHES, one per harvestable family — the set a harvest
/// job's requested manifests are resolved against.
const PUBLISHED_HLS: &str = "pub-hls";
const PUBLISHED_LOW_LATENCY: &str = "pub-llhls";
const PUBLISHED_DASH: &str = "pub-dash";

/// The `Message` member of an error envelope.
fn message(answer: &Answer) -> &str {
    answer
        .json
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The `ValidationExceptionType` discriminator of an error envelope.
fn validation_type(answer: &Answer) -> &str {
    answer
        .json
        .get("ValidationExceptionType")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Assert the rule on one refusal: 400, the modeled code, the expected discriminator (a
/// class the model's `ValidationExceptionType` enum does not name carries none), the
/// crate's envelope at `member_path`, a detail after it, and none of `sent` in the text.
fn assert_refusal_form(
    case: &str,
    answer: &Answer,
    member_path: &str,
    expected_type: Option<&str>,
    sent: &[&str],
) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {}",
        answer.status, answer.body
    );
    assert_eq!(
        error_type(&answer.json),
        "ValidationException",
        "case {case:?}: expected a ValidationException envelope, got {}",
        answer.body
    );
    assert_eq!(
        validation_type(answer),
        expected_type.unwrap_or(""),
        "case {case:?}: expected ValidationExceptionType {:?}, got {}",
        expected_type,
        answer.body
    );
    let prefix = format!("{ENVELOPE}.{member_path}: ");
    assert!(
        message(answer).starts_with(&prefix),
        "case {case:?}: expected a message starting {prefix:?}, got {:?}",
        message(answer)
    );
    assert!(
        message(answer).len() > prefix.len(),
        "case {case:?}: the message must state the rule after the member path, got {:?}",
        message(answer)
    );
    for value in sent {
        assert!(
            !message(answer).contains(value),
            "case {case:?}: the message must not echo the request's {value:?}, got {:?}",
            message(answer)
        );
    }
}

/// Build the group, channel and origin endpoint every harvest-job row addresses.
async fn hierarchy() -> Emulator {
    let emulator = Emulator::new();
    let created = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        created.status, 200,
        "the fixture channel group must be created, got {} with body {}",
        created.status, created.body
    );
    let created = emulator
        .create_channel(GROUP, CHANNEL, json!({}))
        .await;
    assert_eq!(
        created.status, 200,
        "the fixture channel must be created, got {} with body {}",
        created.status, created.body
    );
    let created = emulator
        .create_endpoint(
            GROUP,
            CHANNEL,
            ENDPOINT,
            json!({
                "ContainerType": "CMAF",
                "HlsManifests": [{"ManifestName": PUBLISHED_HLS}],
                "LowLatencyHlsManifests": [{"ManifestName": PUBLISHED_LOW_LATENCY}],
                "DashManifests": [{"ManifestName": PUBLISHED_DASH}],
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "the fixture origin endpoint must be created, got {} with body {}",
        created.status, created.body
    );
    emulator
}

/// `POST .../harvestJob` under the fixture endpoint.
async fn create_job(emulator: &Emulator, body: Value) -> Answer {
    emulator
        .call(
            "POST",
            &format!(
                "/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}/harvestJob"
            ),
            Some(body),
        )
        .await
}

/// The crate's shared `CreateHarvestJob` body ([`harvest_body`]) with its manifest set
/// REPLACED by `harvested`: this suite drives families the shared builder's HLS-only
/// argument cannot name, and takes its schedule and destination from the shared one so
/// there is no second body builder in the crate.
fn job_body(start: f64, end: f64, harvested: Value) -> Value {
    let mut body = harvest_body(start, end, &[]);
    body["HarvestedManifests"] = harvested;
    body
}

#[tokio::test]
async fn a_refused_harvest_window_is_reported_at_the_member_in_the_crates_form() {
    let emulator = hierarchy().await;
    let start = epoch_seconds_from_now(600.0);
    // (label, start, end, the discriminator the model names for that end of the rule).
    // The rows differ in HOW far the window is wrong and in WHERE on the clock it sits —
    // the rule generalises over the distance and the instant, not over one recorded pair.
    let cases: &[(&str, f64, f64, &str)] = &[
        (
            "the end is one second before the start",
            start,
            start - 1.0,
            "END_TIME_EARLIER_THAN_START_TIME",
        ),
        (
            "the end is an hour before the start",
            start,
            start - 3600.0,
            "END_TIME_EARLIER_THAN_START_TIME",
        ),
        (
            "the end is a day before the start",
            start,
            start - 86_400.0,
            "END_TIME_EARLIER_THAN_START_TIME",
        ),
        (
            "a window of zero length in the future",
            start,
            start,
            "INVALID_HARVEST_JOB_DURATION",
        ),
        (
            "a window of zero length in the past",
            1_600_000_000.0,
            1_600_000_000.0,
            "INVALID_HARVEST_JOB_DURATION",
        ),
    ];

    for (label, from, to, expected_type) in cases {
        let mut body = job_body(
            *from,
            *to,
            json!({"HlsManifests": [{"ManifestName": PUBLISHED_HLS}]}),
        );
        body["HarvestJobName"] = json!("window-row");
        let answer = create_job(&emulator, body).await;
        // Neither instant, nor the names the request addressed, may appear in the text.
        let start_seconds = format!("{}", *from as i64);
        let end_seconds = format!("{}", *to as i64);
        assert_refusal_form(
            label,
            &answer,
            // A rule about the RELATIONSHIP between the two instants
            // `ScheduleConfiguration` carries is stated at the member that holds both.
            "scheduleConfiguration",
            Some(expected_type),
            &[
                start_seconds.as_str(),
                end_seconds.as_str(),
                "window-row",
                GROUP,
                CHANNEL,
                ENDPOINT,
            ],
        );
    }

    // Nothing was stored: a refused create leaves the endpoint with no harvest job.
    let listed = emulator
        .call("GET", &format!("/channelGroup/{GROUP}/harvestJob"), None)
        .await;
    assert_eq!(
        listed.status, 200,
        "ListHarvestJobs must answer, got {} with body {}",
        listed.status, listed.body
    );
    assert_eq!(
        listed.json["Items"].as_array().map(Vec::len),
        Some(0),
        "a refused create must store nothing, got {}",
        listed.body
    );
}

#[tokio::test]
async fn an_unharvestable_manifest_is_reported_at_the_manifest_member() {
    let emulator = hierarchy().await;
    let start = epoch_seconds_from_now(600.0);
    // (label, the HarvestedManifests the request carries, the names it sent). One row per
    // harvestable family the model declares on `HarvestedManifests` (`HlsManifests`,
    // `LowLatencyHlsManifests`, `DashManifests`), plus a mixture with a published
    // manifest and a row whose only difference from a published name is its case.
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "an HLS manifest the endpoint does not publish",
            json!({"HlsManifests": [{"ManifestName": "ghost-hls"}]}),
            vec!["ghost-hls"],
        ),
        (
            "a low-latency HLS manifest the endpoint does not publish",
            json!({"LowLatencyHlsManifests": [{"ManifestName": "ghost-llhls"}]}),
            vec!["ghost-llhls"],
        ),
        (
            "a DASH manifest the endpoint does not publish",
            json!({"DashManifests": [{"ManifestName": "ghost-dash"}]}),
            vec!["ghost-dash"],
        ),
        (
            "a published manifest together with one the endpoint does not publish",
            json!({
                "HlsManifests": [{"ManifestName": PUBLISHED_HLS}],
                "DashManifests": [{"ManifestName": "ghost-dash-2"}],
            }),
            vec!["ghost-dash-2"],
        ),
        (
            "a name differing from a published one only in case",
            json!({"HlsManifests": [{"ManifestName": "PUB-HLS"}]}),
            vec!["PUB-HLS"],
        ),
        (
            "two manifests in one family, the second unpublished",
            json!({
                "HlsManifests": [
                    {"ManifestName": PUBLISHED_HLS},
                    {"ManifestName": "ghost-hls-3"},
                ],
            }),
            vec!["ghost-hls-3"],
        ),
    ];

    for (label, harvested, sent) in cases {
        let mut body = job_body(start, start + 600.0, harvested);
        body["HarvestJobName"] = json!("manifest-row");
        let answer = create_job(&emulator, body).await;
        let mut forbidden = sent.clone();
        forbidden.extend_from_slice(&["manifest-row", GROUP, CHANNEL, ENDPOINT]);
        assert_refusal_form(
            label,
            &answer,
            "harvestedManifests",
            Some("HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT"),
            &forbidden,
        );
    }

    // The rule's other side: a request naming only published manifests is SERVED, in
    // every family and in combination, and what it created reads back.
    let accepted: Vec<(&str, Value, &str)> = vec![
        (
            "the published HLS manifest alone",
            json!({"HlsManifests": [{"ManifestName": PUBLISHED_HLS}]}),
            "accepted-hls",
        ),
        (
            "the published low-latency HLS manifest alone",
            json!({"LowLatencyHlsManifests": [{"ManifestName": PUBLISHED_LOW_LATENCY}]}),
            "accepted-llhls",
        ),
        (
            "the published DASH manifest alone",
            json!({"DashManifests": [{"ManifestName": PUBLISHED_DASH}]}),
            "accepted-dash",
        ),
        (
            "all three published families at once",
            json!({
                "HlsManifests": [{"ManifestName": PUBLISHED_HLS}],
                "LowLatencyHlsManifests": [{"ManifestName": PUBLISHED_LOW_LATENCY}],
                "DashManifests": [{"ManifestName": PUBLISHED_DASH}],
            }),
            "accepted-all",
        ),
    ];

    for (label, harvested, name) in accepted {
        let mut body = job_body(start, start + 600.0, harvested);
        body["HarvestJobName"] = json!(name);
        let answer = create_job(&emulator, body).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected HTTP 200, got {} with body {}",
            answer.status, answer.body
        );
        let read = emulator
            .call(
                "GET",
                &format!(
                    "/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}\
                     /harvestJob/{name}"
                ),
                None,
            )
            .await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: GetHarvestJob must find the job, got {} with body {}",
            read.status, read.body
        );
        assert_eq!(
            read.string("Arn"),
            answer.string("Arn"),
            "case {label:?}: the stored job must be the one the create reported"
        );
    }
}

#[tokio::test]
async fn cancelling_a_cancelled_job_again_is_the_same_request_and_the_same_answer() {
    let emulator = hierarchy().await;
    let start = epoch_seconds_from_now(600.0);
    // The job names differ in shape (dashes, underscores, digits, length), which is what
    // an answer keyed on the caller's value would differ on.
    for name in ["cancel-a", "Cancel_B-2", "c3", "a-very-long-harvest-job-name-0001"] {
        let mut body = job_body(
            start,
            start + 600.0,
            json!({"HlsManifests": [{"ManifestName": PUBLISHED_HLS}]}),
        );
        body["HarvestJobName"] = json!(name);
        let created = create_job(&emulator, body).await;
        assert_eq!(
            created.status, 200,
            "case {name:?}: the job must be created, got {} with body {}",
            created.status, created.body
        );
        let path = format!(
            "/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}\
             /harvestJob/{name}"
        );
        let cancelled = emulator.call("PUT", &path, None).await;
        assert_eq!(
            cancelled.status, 200,
            "case {name:?}: the first cancellation must succeed, got {} with body {}",
            cancelled.status, cancelled.body
        );
        let read = emulator.call("GET", &path, None).await;
        assert_eq!(
            read.string("Status"),
            "CANCELLED",
            "case {name:?}: the cancelled job must report CANCELLED, got {}",
            read.body
        );
        // `@idempotent`: the repeat is the same request, so it is answered the same
        // success and commits nothing — the job's entity tag and modification instant
        // are the ones the first cancellation left.
        for repeat in 1..=2 {
            let again = emulator.call("PUT", &path, None).await;
            assert_eq!(
                again.status, 200,
                "case {name:?}: repeat {repeat} of the cancellation must be accepted, got \
                 {} with body {}",
                again.status, again.body
            );
            let read_again = emulator.call("GET", &path, None).await;
            for member in ["Status", "ETag", "ModifiedAt"] {
                assert_eq!(
                    read_again.json[member], read.json[member],
                    "case {name:?}: repeat {repeat} must not move {member}: expected {}, \
                     got {}",
                    read.json[member], read_again.json[member]
                );
            }
        }
    }
}

#[tokio::test]
async fn cancelling_a_job_whose_work_has_ended_is_reported_at_the_job_member() {
    let emulator = hierarchy().await;
    // Windows that had already CLOSED when the job was created, so the clock ends the job
    // of its own accord. The rows differ in how long ago the window closed and how long
    // it was — what a rule keyed on one recorded pair of instants would differ on.
    let cases: &[(&str, f64, f64)] = &[
        ("a window that closed an hour before the job", -7200.0, -3600.0),
        ("a one-second window that closed a day before the job", -86_401.0, -86_400.0),
        ("a window that closed a minute before the job", -3660.0, -60.0),
    ];
    for (index, (label, start_offset, end_offset)) in cases.iter().enumerate() {
        let name = format!("ended-{index}");
        let base = epoch_seconds_from_now(0.0);
        let mut body = job_body(
            base + start_offset,
            base + end_offset,
            json!({"HlsManifests": [{"ManifestName": PUBLISHED_HLS}]}),
        );
        body["HarvestJobName"] = json!(name);
        let created = create_job(&emulator, body).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: the job must be created, got {} with body {}",
            created.status, created.body
        );
        let path = format!(
            "/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}\
             /harvestJob/{name}"
        );
        // Nobody touches the job: the clock alone ends it, which is what makes the
        // refusal below a property of the status rather than of this request.
        let mut ended = String::new();
        for _ in 0..END_POLL_LIMIT {
            let read = emulator.call("GET", &path, None).await;
            ended = read.string("Status").to_string();
            if ended == "FAILED" {
                break;
            }
            tokio::time::sleep(END_POLL_INTERVAL).await;
        }
        assert_eq!(
            ended, "FAILED",
            "case {label:?}: the clock must end a job whose window had closed, got {ended:?}"
        );
        let refused = emulator.call("PUT", &path, None).await;
        assert_refusal_form(
            label,
            &refused,
            "harvestJobName",
            Some("HARVEST_JOB_INELIGIBLE_FOR_CANCELLATION"),
            &[name.as_str(), GROUP, CHANNEL, ENDPOINT, "FAILED"],
        );
    }
}

#[tokio::test]
async fn a_pagination_token_listharvestjobs_never_issued_is_reported_at_next_token() {
    let emulator = hierarchy().await;
    // Tokens the service did not issue, differing in form: a word, hex, a digit run, and
    // something that looks like one of this service's composite keys.
    for token in ["not-a-token", "deadbeef", "0123456789", "chan-ep-job"] {
        let answer = emulator
            .call(
                "GET",
                &format!("/channelGroup/{GROUP}/harvestJob?nextToken={token}"),
                None,
            )
            .await;
        assert_refusal_form(
            token,
            &answer,
            "nextToken",
            Some("INVALID_PAGINATION_TOKEN"),
            &[token, GROUP],
        );
    }
}

#[tokio::test]
async fn a_tag_map_past_the_ceiling_is_reported_at_the_member_the_request_named_it_in() {
    use service_com_amazonaws_mediapackagev2_mediapackagev2::state::MAX_TAGS_PER_RESOURCE;

    let emulator = hierarchy().await;
    let start = epoch_seconds_from_now(600.0);
    let mut tags: BTreeMap<String, String> = BTreeMap::new();
    for index in 0..=MAX_TAGS_PER_RESOURCE {
        tags.insert(format!("key-{index}"), format!("value-{index}"));
    }
    let tags = serde_json::to_value(&tags).expect("a JSON-representable tag map");

    // The member path follows the WIRE name of the member the tags arrived in, which
    // differs per operation: `Tags` on `CreateHarvestJob` (no `@jsonName`), `tags` on
    // `CreateChannelGroup` (`@jsonName("tags")`).
    let mut body = job_body(
        start,
        start + 600.0,
        json!({"HlsManifests": [{"ManifestName": PUBLISHED_HLS}]}),
    );
    body["HarvestJobName"] = json!("tagged-job");
    body["Tags"] = tags.clone();
    let answer = create_job(&emulator, body).await;
    assert_refusal_form(
        "CreateHarvestJob one tag past the ceiling",
        &answer,
        "Tags",
        None,
        &["key-0", "value-0", "tagged-job", ENDPOINT],
    );

    let answer = emulator
        .create_group("tag-ceiling-grp", json!({"tags": tags}))
        .await;
    assert_refusal_form(
        "CreateChannelGroup one tag past the ceiling",
        &answer,
        "tags",
        None,
        &["key-0", "value-0", "tag-ceiling-grp"],
    );
}

// ---------------------------------------------------------------------------
// The second failure the model declares for the same member: a manifest that
// already PINS the window it serves cannot be harvested at all.
// ---------------------------------------------------------------------------

/// The hierarchy the pinned-window rows build, kept apart from the fixture above because
/// each row publishes a DIFFERENT manifest set and so needs its own endpoint.
const PIN_GROUP: &str = "harvest-pin-grp";
const PIN_CHANNEL: &str = "harvest-pin-chan";
const PIN_ENDPOINT: &str = "harvest-pin-ep";

/// The manifest a row harvests, and one published beside it that pins nothing.
const PIN_SUBJECT: &str = "subject";
const PIN_FREE: &str = "unpinned";

/// One harvestable manifest family: the member the harvest job and the origin endpoint
/// both name it under, and a container type that serves it.
///
/// The harvestable families are the members of the model's `HarvestedManifests`
/// (`HlsManifests`, `LowLatencyHlsManifests`, `DashManifests`); which container serves
/// which family is the model's own matrix (`TS_CONTAINER_TYPE_WITH_DASH_MANIFEST` and the
/// other `ValidationExceptionType` values naming a container/family pair), so TS serves
/// the two HLS families and CMAF adds DASH. `MssManifests` is absent on purpose:
/// `HarvestedManifests` carries no MSS family, so no harvest job can name one.
#[derive(Debug, Clone, Copy)]
struct PinFamily {
    member: &'static str,
    container: &'static str,
}

/// The families the pinned-window table runs for.
const PIN_FAMILIES: &[PinFamily] = &[
    PinFamily {
        member: "HlsManifests",
        container: "TS",
    },
    PinFamily {
        member: "HlsManifests",
        container: "CMAF",
    },
    PinFamily {
        member: "LowLatencyHlsManifests",
        container: "CMAF",
    },
    PinFamily {
        member: "DashManifests",
        container: "CMAF",
    },
];

/// One `FilterConfiguration` a published manifest can carry, and whether a harvest job
/// naming that manifest has to be refused.
#[derive(Debug, Clone, Copy)]
struct Pin {
    label: &'static str,
    /// The block the endpoint's manifest is created with, as a function of a base instant
    /// so each row's instants are its own. `Value::Null` publishes no block at all.
    filter: fn(f64) -> Value,
    refused: bool,
}

/// The blocks the table runs, differing in WHICH member pins the window and in the
/// instants pinned — and, on the accepted side, in which of the members that pin NO window
/// the block carries. The members are the model's own
/// (`smithy_query(query="shape", shape="FilterConfiguration")`: `ManifestFilter`,
/// `DrmSettings`, `Start`, `End`, `TimeDelaySeconds`, `ClipStartTime`, `Multiview`), of
/// which only `Start` and `End` fix the window the manifest serves.
const PINS: &[Pin] = &[
    Pin {
        label: "no filter configuration at all",
        filter: |_| Value::Null,
        refused: false,
    },
    Pin {
        label: "a filter configuration carrying only a manifest filter",
        filter: |_| json!({"ManifestFilter": "audio_sample_rate:0-44100"}),
        refused: false,
    },
    Pin {
        label: "a filter configuration carrying only a time delay",
        filter: |_| json!({"TimeDelaySeconds": 30}),
        refused: false,
    },
    Pin {
        label: "a filter configuration carrying only DRM settings",
        filter: |_| json!({"DrmSettings": "widevine"}),
        refused: false,
    },
    Pin {
        label: "a filter configuration carrying only a clip start time",
        filter: |base| json!({"ClipStartTime": base}),
        refused: false,
    },
    Pin {
        label: "a start time in the past",
        filter: |_| json!({"Start": 1_704_067_200.0}),
        refused: true,
    },
    Pin {
        label: "a start time in the future",
        filter: |base| json!({"Start": base + 86_400.0}),
        refused: true,
    },
    Pin {
        label: "an end time in the future",
        filter: |base| json!({"End": base + 3600.0}),
        refused: true,
    },
    Pin {
        label: "an end time in the past",
        filter: |_| json!({"End": 1_704_070_800.0}),
        refused: true,
    },
    Pin {
        label: "both instants, an hour apart",
        filter: |base| json!({"Start": base, "End": base + 3600.0}),
        refused: true,
    },
    Pin {
        label: "both instants, five seconds apart",
        filter: |base| json!({"Start": base, "End": base + 5.0}),
        refused: true,
    },
    Pin {
        label: "both instants days apart, beside the members that pin nothing",
        filter: |base| {
            json!({
                "ManifestFilter": "video_height:100-800",
                "TimeDelaySeconds": 60,
                "Start": base - 172_800.0,
                "End": base + 172_800.0,
            })
        },
        refused: true,
    },
];

/// The harvest-job collection of the pinned-window endpoint.
fn pin_jobs_path() -> String {
    format!(
        "/channelGroup/{PIN_GROUP}/channel/{PIN_CHANNEL}/originEndpoint/{PIN_ENDPOINT}\
         /harvestJob"
    )
}

/// A fresh emulator whose endpoint publishes `PIN_SUBJECT` with `filter` in `family` and,
/// when `with_free` is set, `PIN_FREE` with no block beside it.
///
/// The endpoint is READ back before any job is submitted, so what the rule below is judged
/// on is the block the endpoint PERSISTED rather than the one this request carried.
async fn endpoint_publishing(
    case: &str,
    family: PinFamily,
    filter: &Value,
    with_free: bool,
) -> Emulator {
    let emulator = Emulator::new();
    let created = emulator.create_group(PIN_GROUP, json!({})).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {} with body {}",
        created.status, created.body
    );
    let created = emulator
        .create_channel(PIN_GROUP, PIN_CHANNEL, json!({}))
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateChannel expected 200, got {} with body {}",
        created.status, created.body
    );
    let mut subject = json!({"ManifestName": PIN_SUBJECT});
    if !filter.is_null() {
        subject["FilterConfiguration"] = filter.clone();
    }
    let mut manifests = vec![subject];
    if with_free {
        manifests.push(json!({"ManifestName": PIN_FREE}));
    }
    let mut body = json!({"ContainerType": family.container, "StartoverWindowSeconds": 3600});
    body[family.member] = Value::Array(manifests);
    let created = emulator
        .create_endpoint(PIN_GROUP, PIN_CHANNEL, PIN_ENDPOINT, body)
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateOriginEndpoint expected 200, got {} with body {}",
        created.status, created.body
    );
    let read = emulator
        .call(
            "GET",
            &format!(
                "/channelGroup/{PIN_GROUP}/channel/{PIN_CHANNEL}/originEndpoint/{PIN_ENDPOINT}"
            ),
            None,
        )
        .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: GetOriginEndpoint expected 200, got {} with body {}",
        read.status, read.body
    );
    let stored = read.json[family.member][0]["FilterConfiguration"].clone();
    for member in ["Start", "End"] {
        assert_eq!(
            stored[member].is_null(),
            filter[member].is_null(),
            "case {case:?}: the endpoint must store the manifest's {member} exactly as \
             submitted, got {}",
            read.body
        );
    }
    emulator
}

/// The harvest jobs the pinned-window channel group holds, through `ListHarvestJobs`.
async fn pin_listed_jobs(emulator: &Emulator, case: &str) -> usize {
    let listed = emulator
        .call("GET", &format!("/channelGroup/{PIN_GROUP}/harvestJob"), None)
        .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListHarvestJobs expected 200, got {} with body {}",
        listed.status, listed.body
    );
    listed.json["Items"].as_array().map_or(0, Vec::len)
}

/// RULE — a harvest job can export only a manifest that does not already fix the window it
/// serves: a published manifest whose `FilterConfiguration` carries `Start` or `End` is
/// refused with the model's `HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`, while
/// a manifest pinning neither is harvested and the job reads back.
#[tokio::test]
async fn a_manifest_pinning_its_own_egress_window_may_not_be_harvested() {
    for family in PIN_FAMILIES {
        for pin in PINS {
            // Two shapes per row: the manifest alone, and the same manifest named together
            // with one that pins nothing — so the verdict follows the manifest the request
            // names rather than how many it names.
            for with_free in [false, true] {
                let base = epoch_seconds_from_now(0.0).floor();
                let filter = (pin.filter)(base);
                let case = format!(
                    "{} on a {} endpoint publishing {}{}",
                    pin.label,
                    family.container,
                    family.member,
                    if with_free {
                        ", harvested beside an unpinned manifest"
                    } else {
                        ""
                    }
                );
                let case = case.as_str();
                let emulator = endpoint_publishing(case, *family, &filter, with_free).await;

                let mut harvested = json!({});
                harvested[family.member] = if with_free {
                    json!([{"ManifestName": PIN_SUBJECT}, {"ManifestName": PIN_FREE}])
                } else {
                    json!([{"ManifestName": PIN_SUBJECT}])
                };
                let mut body = job_body(base + 1200.0, base + 1800.0, harvested);
                body["HarvestJobName"] = json!("pin-job");
                let answer = emulator
                    .call("POST", &pin_jobs_path(), Some(body))
                    .await;

                if pin.refused {
                    assert_refusal_form(
                        case,
                        &answer,
                        "harvestedManifests",
                        Some("HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION"),
                        &[
                            PIN_SUBJECT,
                            PIN_FREE,
                            "pin-job",
                            PIN_GROUP,
                            PIN_CHANNEL,
                            PIN_ENDPOINT,
                        ],
                    );
                    assert_eq!(
                        pin_listed_jobs(&emulator, case).await,
                        0,
                        "case {case:?}: a refused create must store no harvest job"
                    );
                } else {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: expected HTTP 200, got {} with body {}",
                        answer.status, answer.body
                    );
                    // Round trip: the accepted job is persisted and reads back as created.
                    let read = emulator
                        .call("GET", &format!("{}/pin-job", pin_jobs_path()), None)
                        .await;
                    assert_eq!(
                        read.status, 200,
                        "case {case:?}: GetHarvestJob expected 200, got {} with body {}",
                        read.status, read.body
                    );
                    assert_eq!(
                        read.string("Arn"),
                        answer.string("Arn"),
                        "case {case:?}: the stored job must be the one the create reported, \
                         got {}",
                        read.body
                    );
                    assert_eq!(
                        read.json["HarvestedManifests"], answer.json["HarvestedManifests"],
                        "case {case:?}: the stored job must report the manifests it \
                         harvests, got {}",
                        read.body
                    );
                    assert_eq!(
                        pin_listed_jobs(&emulator, case).await,
                        1,
                        "case {case:?}: the accepted create must store exactly one job"
                    );
                }
            }
        }
    }
}

/// RULE, the ordering half — a name that resolves to nothing is reported as the unresolved
/// NAME whatever the manifests that do resolve carry, because a caller that named a
/// manifest the endpoint does not publish has no manifest-level rule to act on yet.
#[tokio::test]
async fn an_unpublished_manifest_name_is_reported_ahead_of_a_pinned_manifest() {
    for family in PIN_FAMILIES {
        let base = epoch_seconds_from_now(0.0).floor();
        let filter = json!({"Start": base, "End": base + 3600.0});
        let case = format!(
            "an unpublished name beside a pinned one on a {} endpoint publishing {}",
            family.container, family.member
        );
        let case = case.as_str();
        let emulator = endpoint_publishing(case, *family, &filter, false).await;
        let mut harvested = json!({});
        harvested[family.member] =
            json!([{"ManifestName": PIN_SUBJECT}, {"ManifestName": "ghost"}]);
        let mut body = job_body(base + 1200.0, base + 1800.0, harvested);
        body["HarvestJobName"] = json!("pin-order-job");
        let answer = emulator
            .call("POST", &pin_jobs_path(), Some(body))
            .await;
        assert_refusal_form(
            case,
            &answer,
            "harvestedManifests",
            Some("HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT"),
            &["ghost", PIN_SUBJECT, "pin-order-job", PIN_GROUP, PIN_ENDPOINT],
        );
        assert_eq!(
            pin_listed_jobs(&emulator, case).await,
            0,
            "case {case:?}: a refused create must store no harvest job"
        );
    }
}
