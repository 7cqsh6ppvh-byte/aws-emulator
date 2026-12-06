// SPDX-License-Identifier: CC0-1.0

//! A stored harvest job references its origin endpoint's manifests BY NAME, so a write
//! that replaces the endpoint's manifest set is judged against the jobs that reference it,
//! driven over HTTP through the same router the emulator boots.
//!
//! `CreateHarvestJob` refuses a job that names a manifest the endpoint does not publish
//! (400 `ValidationException` / `HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT`) and one that
//! names a published manifest whose own `FilterConfiguration` fixes the window it serves
//! (`HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`), so the rule asserted here is
//! the same reference read from the other side: an `UpdateOriginEndpoint` whose replacement
//! manifest set would leave a manifest a harvest job that has NOT finished is harvesting
//! unharvestable — by no longer publishing it, or by publishing it with a window of its own
//! — is refused 409 `ConflictException` / `RESOURCE_IN_USE` (`ConflictExceptionType` from
//! `smithy_query(query="shape", shape="ConflictExceptionType")`) and stores nothing, while
//! an update that leaves those manifests harvestable is accepted. A job in a status it can
//! no longer leave (`CANCELLED`, `FAILED` — `HarvestJobStatus`) is a record of work that is
//! over and pins nothing.
//!
//! Each rule is asserted over a TABLE rather than over one request: the rows differ in
//! which manifest family the job harvests (and in the container type that serves it), in
//! HOW the replacement set treats the harvested manifest (renamed, dropped, the family
//! emptied, kept, kept beside new ones, published with each member of the model's
//! `FilterConfiguration`), in WHICH manifest of the set the filter lands on, and in the
//! status the job is in when the update arrives.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_mediapackagev2_mediapackagev2::state::harvested_manifest_in_use;

// The crate's shared test harness: the control-plane client with the error-envelope
// reader (`channel_lifecycle`) and the schedule clock every harvest-job suite dates its
// windows from (`rejection_rule_and_negative_paths`).
use crate::channel_lifecycle::{error_type, Emulator};
use crate::rejection_rule_and_negative_paths::epoch_seconds_from_now;

/// The hierarchy every row builds, all matching the model's `ResourceName` pattern
/// `^[a-zA-Z0-9_-]+$`.
const GROUP: &str = "hjr-group";
const CHANNEL: &str = "hjr-channel";
const ENDPOINT: &str = "hjr-endpoint";
const JOB: &str = "hjr-job";

/// The manifest the job harvests, and one the endpoint publishes beside it that no job
/// harvests — so a row can drop one without dropping the other.
const HARVESTED: &str = "index";
const SPARE: &str = "spare";

/// The statuses of the model's `HarvestJobStatus` this suite drives a job into.
const QUEUED: &str = "QUEUED";
const IN_PROGRESS: &str = "IN_PROGRESS";
const CANCELLED: &str = "CANCELLED";
const FAILED: &str = "FAILED";

/// How long a row waits for a transition the clock owes a job, and how often it looks.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const POLL_LIMIT: u32 = 1_200;

/// One harvestable manifest family: the member a harvest job names it under, the member
/// the origin endpoint publishes it under, a container type that serves it, and another
/// family of that same container — for the row that empties the harvested family and still
/// has to leave the endpoint publishing a manifest.
///
/// The harvestable families are the members of the model's `HarvestedManifests`
/// (`HlsManifests`, `LowLatencyHlsManifests`, `DashManifests`, from
/// `smithy_query(query="shape", shape="HarvestedManifests")`); which container type serves
/// which family is the model's own matrix (`TS_CONTAINER_TYPE_WITH_DASH_MANIFEST` and the
/// other `ValidationExceptionType` values naming a container/family pair), so a TS
/// endpoint serves the two HLS families and CMAF adds DASH.
#[derive(Debug, Clone, Copy)]
struct Family {
    member: &'static str,
    container: &'static str,
    other_member: &'static str,
}

/// The rows the manifest-set table below is run for, differing in the family the job
/// harvests and in the container type publishing it. `MssManifests` is absent on purpose:
/// `HarvestedManifests` carries no MSS family, so no harvest job can reference one.
const FAMILIES: &[Family] = &[
    Family {
        member: "HlsManifests",
        container: "TS",
        other_member: "LowLatencyHlsManifests",
    },
    Family {
        member: "HlsManifests",
        container: "CMAF",
        other_member: "DashManifests",
    },
    Family {
        member: "LowLatencyHlsManifests",
        container: "CMAF",
        other_member: "HlsManifests",
    },
    Family {
        member: "DashManifests",
        container: "CMAF",
        other_member: "HlsManifests",
    },
];

/// A list of manifest configurations carrying just the names — everything else an origin
/// endpoint's manifest needs the service materialises.
fn manifests(names: &[&str]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|name| json!({"ManifestName": name}))
            .collect(),
    )
}

/// A `CreateOriginEndpoint` / `UpdateOriginEndpoint` body publishing `names` in `family`,
/// plus one manifest in the family's sibling when `with_other_family` is set.
fn endpoint_body(family: Family, names: &[&str], with_other_family: bool) -> Value {
    let mut body = json!({"ContainerType": family.container});
    if !names.is_empty() {
        body[family.member] = manifests(names);
    }
    if with_other_family {
        body[family.other_member] = manifests(&["sibling"]);
    }
    body
}

/// A `CreateHarvestJob` body harvesting `names` of `family` over the window
/// `[start, end)` (epoch seconds).
fn job_body(family: Family, names: &[&str], start: f64, end: f64) -> Value {
    let mut harvested = json!({});
    harvested[family.member] = manifests(names);
    json!({
        "HarvestedManifests": harvested,
        "ScheduleConfiguration": {"StartTime": start, "EndTime": end},
        "Destination": {
            "S3Destination": {"BucketName": "harvest-bucket", "DestinationPath": "out/"},
        },
    })
}

/// The harvest-job collection of this suite's endpoint.
fn jobs_path() -> String {
    format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{ENDPOINT}/harvestJob")
}

/// A fresh emulator whose endpoint publishes [`HARVESTED`] and [`SPARE`] in `family`, and
/// which holds one harvest job over `[start, end)` harvesting [`HARVESTED`] alone.
async fn emulator_with_job(case: &str, family: Family, start: f64, end: f64) -> Emulator {
    let emulator = Emulator::new();
    let (status, body) = emulator.create_group(GROUP, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {status} {body}"
    );
    let (status, body) = emulator.create_channel(GROUP, CHANNEL, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannel expected 200, got {status} {body}"
    );
    let (status, body) = emulator
        .create_endpoint(
            GROUP,
            CHANNEL,
            ENDPOINT,
            endpoint_body(family, &[HARVESTED, SPARE], false),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateOriginEndpoint expected 200, got {status} {body}"
    );
    let mut job = job_body(family, &[HARVESTED], start, end);
    job["HarvestJobName"] = json!(JOB);
    let (status, body) = emulator.call("POST", &jobs_path(), Some(job)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateHarvestJob expected 200, got {status} {body}"
    );
    assert_eq!(
        body["Status"], json!(QUEUED),
        "case {case:?}: a created job is QUEUED, got {body}"
    );
    emulator
}

/// `GetOriginEndpoint` on this suite's endpoint.
async fn read_endpoint(emulator: &Emulator, case: &str) -> Value {
    let (status, body) = emulator.get_endpoint(GROUP, CHANNEL, ENDPOINT).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetOriginEndpoint expected 200, got {status} {body}"
    );
    body
}

/// `GetHarvestJob` on this suite's job.
async fn read_job(emulator: &Emulator, case: &str) -> Value {
    let (status, body) = emulator
        .call("GET", &format!("{}/{JOB}", jobs_path()), None)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetHarvestJob expected 200, got {status} {body}"
    );
    body
}

/// The manifest names a response reports for one family, in the order it lists them.
fn published(body: &Value, member: &str) -> Vec<String> {
    body[member].as_array().map_or_else(Vec::new, |list| {
        list.iter()
            .map(|manifest| {
                manifest["ManifestName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    })
}

/// One replacement manifest set an update can carry for the harvested family.
#[derive(Debug, Clone, Copy)]
struct Replacement {
    label: &'static str,
    /// The names the update leaves the harvested family publishing.
    names: &'static [&'static str],
    /// Whether the update also publishes a manifest in the family's sibling — what lets a
    /// row empty the harvested family and still satisfy `NUM_MANIFESTS_LOW`.
    with_other_family: bool,
    /// The status the update must answer with: 409 when the replacement would stop
    /// publishing [`HARVESTED`], 200 when it keeps publishing it.
    expected_status: u16,
}

/// The replacement sets, differing in whether the harvested manifest survives and in how
/// the rest of the set changes around it.
const REPLACEMENTS: &[Replacement] = &[
    Replacement {
        label: "the harvested manifest is renamed",
        names: &["renamed", SPARE],
        with_other_family: false,
        expected_status: 409,
    },
    Replacement {
        label: "the harvested manifest is dropped and the one no job harvests is kept",
        names: &[SPARE],
        with_other_family: false,
        expected_status: 409,
    },
    Replacement {
        label: "the family the job harvests is emptied, another family taking its place",
        names: &[],
        with_other_family: true,
        expected_status: 409,
    },
    Replacement {
        label: "the harvested manifest is the only one left",
        names: &[HARVESTED],
        with_other_family: false,
        expected_status: 200,
    },
    Replacement {
        label: "the harvested manifest is kept and two more are added beside it",
        names: &[HARVESTED, SPARE, "extra"],
        with_other_family: false,
        expected_status: 200,
    },
    Replacement {
        label: "the harvested manifest is kept and another family is added",
        names: &[HARVESTED],
        with_other_family: true,
        expected_status: 200,
    },
];

/// RULE — a live harvest job's manifests have to stay published: an update that would
/// unpublish one is refused 409 `RESOURCE_IN_USE` and writes nothing; one that keeps them
/// is accepted.
#[tokio::test]
async fn an_update_may_not_unpublish_a_manifest_a_live_harvest_job_harvests() {
    let refusal = harvested_manifest_in_use();
    let expected_message = refusal.message.clone().unwrap_or_default();
    let expected_discriminator = refusal
        .conflict_exception_type
        .clone()
        .unwrap_or_default();
    for family in FAMILIES {
        for row in REPLACEMENTS {
            let case = format!(
                "{} on a {} endpoint publishing {}",
                row.label, family.container, family.member
            );
            let case = case.as_str();
            // A window that opens an hour from now: the job stays QUEUED — a live job —
            // for as long as the row runs, without the row waiting on any clock.
            let now = epoch_seconds_from_now(0.0).floor();
            let emulator = emulator_with_job(case, *family, now + 3600.0, now + 7200.0).await;
            let before = read_endpoint(&emulator, case).await;

            let (status, body) = emulator
                .update_endpoint(
                    GROUP,
                    CHANNEL,
                    ENDPOINT,
                    endpoint_body(*family, row.names, row.with_other_family),
                    &[],
                )
                .await;
            assert_eq!(
                status, row.expected_status,
                "case {case:?}: UpdateOriginEndpoint expected {}, got {status} {body}",
                row.expected_status
            );

            let after = read_endpoint(&emulator, case).await;
            if row.expected_status == 409 {
                assert!(
                    error_type(&body).contains("ConflictException"),
                    "case {case:?}: expected a ConflictException, got {body}"
                );
                assert_eq!(
                    body["ConflictExceptionType"],
                    json!(expected_discriminator),
                    "case {case:?}: expected {expected_discriminator}, got {body}"
                );
                assert_eq!(
                    body["Message"],
                    json!(expected_message),
                    "case {case:?}: expected the service's refusal sentence, got {body}"
                );
                // A refused update writes nothing: the whole endpoint reads back exactly
                // as it was, ETag and ModifiedAt included.
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused update must leave the endpoint alone, got \
                     {after} where {before} was stored"
                );
            } else {
                assert_eq!(
                    published(&after, family.member),
                    row.names
                        .iter()
                        .map(|name| (*name).to_string())
                        .collect::<Vec<_>>(),
                    "case {case:?}: the endpoint must publish what the update stored, got \
                     {after}"
                );
                assert_eq!(
                    after["ETag"], body["ETag"],
                    "case {case:?}: the read must report the tag the update answered with, \
                     got {after}"
                );
            }

            // Either way the invariant the create enforces holds again: the job still
            // reports the manifests it harvests, the endpoint still publishes them, and so
            // a second job harvesting exactly the same manifests is accepted rather than
            // refused as naming a manifest that is not published.
            let job = read_job(&emulator, case).await;
            assert_eq!(
                published(&job["HarvestedManifests"], family.member),
                vec![HARVESTED.to_string()],
                "case {case:?}: the job must still report the manifests it harvests, got \
                 {job}"
            );
            assert_eq!(
                job["Status"], json!(QUEUED),
                "case {case:?}: the job's own status is not moved by an update, got {job}"
            );
            let mut second = job_body(*family, &[HARVESTED], now + 3600.0, now + 7200.0);
            second["HarvestJobName"] = json!("hjr-job-again");
            let (status, created) = emulator.call("POST", &jobs_path(), Some(second)).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the manifests the stored job harvests must still resolve on \
                 the endpoint, so a second job naming them expected 200, got {status} \
                 {created}"
            );
        }
    }
}

/// One status a harvest job can be in when the update arrives, and how it is reached.
#[derive(Debug, Clone, Copy)]
struct JobStatus {
    label: &'static str,
    /// The scheduled window, as offsets in seconds from the instant the row runs.
    start_offset: f64,
    end_offset: f64,
    /// Whether the row cancels the job once it is created.
    cancel: bool,
    /// The status the job is in when the update is sent.
    status: &'static str,
    /// The status an update that unpublishes the harvested manifest must answer with: a
    /// job that can still harvest pins the manifest, a finished one does not.
    expected_status: u16,
}

/// The statuses, reached through the job's own schedule and through `CancelHarvestJob`.
const JOB_STATUSES: &[JobStatus] = &[
    JobStatus {
        label: "a job whose window has not opened",
        start_offset: 3600.0,
        end_offset: 7200.0,
        cancel: false,
        status: QUEUED,
        expected_status: 409,
    },
    JobStatus {
        label: "a job whose window is open",
        start_offset: -10.0,
        end_offset: 3600.0,
        cancel: false,
        status: IN_PROGRESS,
        expected_status: 409,
    },
    JobStatus {
        label: "a job cancelled before its window opened",
        start_offset: 3600.0,
        end_offset: 7200.0,
        cancel: true,
        status: CANCELLED,
        expected_status: 200,
    },
    JobStatus {
        label: "a job whose window closed before it was created",
        start_offset: -7200.0,
        end_offset: -3600.0,
        cancel: false,
        status: FAILED,
        expected_status: 200,
    },
];

/// RULE, the other half — only a job that can still harvest holds the reference: once the
/// job has reached a status it cannot leave, the same update is accepted.
#[tokio::test]
async fn only_a_harvest_job_that_can_still_harvest_pins_the_endpoints_manifests() {
    // One family is enough here: the test above already varies the family, and what this
    // one varies is the job's status.
    let family = FAMILIES[0];
    for row in JOB_STATUSES {
        let case = row.label;
        let now = epoch_seconds_from_now(0.0).floor();
        let emulator = emulator_with_job(
            case,
            family,
            now + row.start_offset,
            now + row.end_offset,
        )
        .await;
        if row.cancel {
            let (status, cancelled) = emulator
                .call("PUT", &format!("{}/{JOB}", jobs_path()), None)
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CancelHarvestJob expected 200, got {status} {cancelled}"
            );
        }
        // Nobody moves the status but the clock: the row waits for the one its schedule
        // owes the job rather than assuming it has already fallen due.
        await_status(&emulator, case, row.status).await;

        // The update that drops the harvested manifest, the same one every row sends.
        let (status, body) = emulator
            .update_endpoint(
                GROUP,
                CHANNEL,
                ENDPOINT,
                endpoint_body(family, &[SPARE], false),
                &[],
            )
            .await;
        assert_eq!(
            status, row.expected_status,
            "case {case:?}: an update dropping the harvested manifest expected {}, got \
             {status} {body}",
            row.expected_status
        );

        let after = read_endpoint(&emulator, case).await;
        let expected_names = match row.expected_status {
            200 => vec![SPARE.to_string()],
            _ => vec![HARVESTED.to_string(), SPARE.to_string()],
        };
        assert_eq!(
            published(&after, family.member),
            expected_names,
            "case {case:?}: expected the endpoint to publish {expected_names:?}, got {after}"
        );
    }
}

/// One `FilterConfiguration` an update can leave a published manifest carrying, and
/// whether that block FIXES the window the manifest serves.
///
/// The members are the model's own (`smithy_query(query="shape",
/// shape="FilterConfiguration")`: `ManifestFilter`, `DrmSettings`, `Start`, `End`,
/// `TimeDelaySeconds`, `ClipStartTime`, `Multiview`), of which only `Start` and `End` fix
/// the window — the same reading `CreateHarvestJob` is judged by.
#[derive(Debug, Clone, Copy)]
struct Filter {
    label: &'static str,
    /// The block the update publishes the manifest with, as a function of a base instant so
    /// each row's instants are its own. `Value::Null` carries no block at all.
    block: fn(f64) -> Value,
    /// Whether the window the manifest serves ends up pinned.
    pins: bool,
}

/// The blocks the tables below run, differing in WHICH member the block carries, in the
/// instants it pins and in how many members travel with them. `Multiview` is absent: that
/// member is valid only under a channel whose input type composites other channels, which
/// is an input type no harvest job can be created under.
const FILTERS: &[Filter] = &[
    Filter {
        label: "no filter configuration at all",
        block: |_| Value::Null,
        pins: false,
    },
    Filter {
        label: "a filter configuration carrying only a manifest filter",
        block: |_| json!({"ManifestFilter": "audio_sample_rate:0-44100"}),
        pins: false,
    },
    Filter {
        label: "a filter configuration carrying only DRM settings",
        block: |_| json!({"DrmSettings": "widevine"}),
        pins: false,
    },
    Filter {
        // Smaller than the startover window the update materialises, which is what
        // `TimeDelaySeconds` requires of itself.
        label: "a filter configuration carrying only a time delay",
        block: |_| json!({"TimeDelaySeconds": 60}),
        pins: false,
    },
    Filter {
        label: "a filter configuration carrying only a clip start time",
        block: |base| json!({"ClipStartTime": base}),
        pins: false,
    },
    Filter {
        label: "a start time in the future",
        block: |base| json!({"Start": base + 86_400.0}),
        pins: true,
    },
    Filter {
        label: "a start time in the past",
        block: |_| json!({"Start": 1_704_067_200.0}),
        pins: true,
    },
    Filter {
        label: "an end time in the future",
        block: |base| json!({"End": base + 3600.0}),
        pins: true,
    },
    Filter {
        label: "both instants, an hour apart",
        block: |base| json!({"Start": base, "End": base + 3600.0}),
        pins: true,
    },
    Filter {
        label: "both instants days apart, beside the members that pin nothing",
        block: |base| {
            json!({
                "ManifestFilter": "video_height:100-800",
                "TimeDelaySeconds": 60,
                "Start": base - 172_800.0,
                "End": base + 172_800.0,
            })
        },
        pins: true,
    },
];

/// An `UpdateOriginEndpoint` body publishing `names` in `family`, with `block` carried by
/// the manifest named `carrier` — a replacement set that keeps every name and differs only
/// in the filter configuration one of them is published with.
fn endpoint_body_filtering(
    family: Family,
    names: &[&str],
    carrier: &str,
    block: &Value,
) -> Value {
    let mut body = endpoint_body(family, names, false);
    if !block.is_null() {
        if let Some(list) = body[family.member].as_array_mut() {
            for manifest in list.iter_mut() {
                if manifest["ManifestName"] == json!(carrier) {
                    manifest["FilterConfiguration"] = block.clone();
                }
            }
        }
    }
    body
}

/// The `FilterConfiguration` a response reports for the manifest `name` of one family.
fn filter_of(body: &Value, member: &str, name: &str) -> Value {
    body[member]
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|manifest| manifest["ManifestName"] == json!(name))
        })
        .map_or(Value::Null, |manifest| {
            manifest["FilterConfiguration"].clone()
        })
}

/// Assert that the endpoint stored `block` for `name`: every member the update sent is
/// reported back, and no member it did not send appears.
fn assert_stored_filter(case: &str, stored: &Value, block: &Value) {
    match block.as_object() {
        None => assert!(
            stored.is_null(),
            "case {case:?}: the manifest must carry no filter configuration, got {stored}"
        ),
        Some(sent) => {
            for key in sent.keys() {
                assert!(
                    !stored[key].is_null(),
                    "case {case:?}: expected the stored filter configuration to report \
                     {key:?}, got {stored}"
                );
            }
            for absent in ["Start", "End"] {
                if !sent.contains_key(absent) {
                    assert!(
                        stored[absent].is_null(),
                        "case {case:?}: expected no {absent} on the stored filter \
                         configuration, got {stored}"
                    );
                }
            }
        }
    }
}

/// A `CreateHarvestJob` naming `names` of `family`, under the job name `job`.
async fn create_job(
    emulator: &Emulator,
    family: Family,
    names: &[&str],
    job: &str,
    start: f64,
    end: f64,
) -> (u16, Value) {
    let mut body = job_body(family, names, start, end);
    body["HarvestJobName"] = json!(job);
    emulator.call("POST", &jobs_path(), Some(body)).await
}

/// RULE — a live harvest job's manifests have to stay HARVESTABLE, not merely published: an
/// update that would leave one of them pinning the window it serves (`FilterConfiguration`
/// `Start` or `End`) is refused 409 `RESOURCE_IN_USE` and writes nothing, exactly as one
/// that would stop publishing it is; a replacement block that pins no window is accepted
/// and stored.
#[tokio::test]
async fn an_update_may_not_pin_the_window_of_a_manifest_a_live_harvest_job_harvests() {
    let refusal = harvested_manifest_in_use();
    let expected_message = refusal.message.clone().unwrap_or_default();
    let expected_discriminator = refusal.conflict_exception_type.clone().unwrap_or_default();
    for family in FAMILIES {
        for row in FILTERS {
            let case = format!(
                "{} on the harvested manifest of a {} endpoint publishing {}",
                row.label, family.container, family.member
            );
            let case = case.as_str();
            // A window that opens an hour from now: the job stays QUEUED — a live job —
            // for as long as the row runs, without the row waiting on any clock.
            let now = epoch_seconds_from_now(0.0).floor();
            let block = (row.block)(now);
            let emulator = emulator_with_job(case, *family, now + 3600.0, now + 7200.0).await;
            let before = read_endpoint(&emulator, case).await;

            let (status, body) = emulator
                .update_endpoint(
                    GROUP,
                    CHANNEL,
                    ENDPOINT,
                    endpoint_body_filtering(*family, &[HARVESTED, SPARE], HARVESTED, &block),
                    &[],
                )
                .await;
            let expected_status = if row.pins { 409 } else { 200 };
            assert_eq!(
                status, expected_status,
                "case {case:?}: UpdateOriginEndpoint expected {expected_status}, got \
                 {status} {body}"
            );

            let after = read_endpoint(&emulator, case).await;
            if row.pins {
                assert!(
                    error_type(&body).contains("ConflictException"),
                    "case {case:?}: expected a ConflictException, got {body}"
                );
                assert_eq!(
                    body["ConflictExceptionType"],
                    json!(expected_discriminator),
                    "case {case:?}: expected {expected_discriminator}, got {body}"
                );
                assert_eq!(
                    body["Message"],
                    json!(expected_message),
                    "case {case:?}: expected the service's refusal sentence, got {body}"
                );
                // A refused update writes nothing: the whole endpoint reads back exactly
                // as it was, ETag and ModifiedAt included.
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused update must leave the endpoint alone, got \
                     {after} where {before} was stored"
                );
            } else {
                assert_stored_filter(
                    case,
                    &filter_of(&after, family.member, HARVESTED),
                    &block,
                );
            }

            // Either way the invariant the create enforces holds again: the manifests the
            // stored job harvests are still ones a harvest job may name, so a second job
            // harvesting exactly the same manifests is accepted rather than refused as
            // naming one that is not published or that fixes its own window.
            let job = read_job(&emulator, case).await;
            assert_eq!(
                published(&job["HarvestedManifests"], family.member),
                vec![HARVESTED.to_string()],
                "case {case:?}: the job must still report the manifests it harvests, got \
                 {job}"
            );
            let (status, created) = create_job(
                &emulator,
                *family,
                &[HARVESTED],
                "hjr-job-again",
                now + 3600.0,
                now + 7200.0,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the manifests the stored job harvests must still be \
                 harvestable, so a second job naming them expected 200, got {status} \
                 {created}"
            );
        }
    }
}

/// RULE, read from the other side — only the manifests a live job actually harvests are
/// pinned by it: an update may pin the window of a manifest no job harvests, and the create
/// then refuses a job that names THAT manifest, so the write side and the read side of the
/// reference agree on the state the store is left in.
#[tokio::test]
async fn an_update_may_pin_the_window_of_a_manifest_no_harvest_job_harvests() {
    for family in FAMILIES {
        for row in FILTERS.iter().filter(|row| row.pins) {
            let case = format!(
                "{} on the manifest no job harvests of a {} endpoint publishing {}",
                row.label, family.container, family.member
            );
            let case = case.as_str();
            let now = epoch_seconds_from_now(0.0).floor();
            let block = (row.block)(now);
            let emulator = emulator_with_job(case, *family, now + 3600.0, now + 7200.0).await;

            let (status, body) = emulator
                .update_endpoint(
                    GROUP,
                    CHANNEL,
                    ENDPOINT,
                    endpoint_body_filtering(*family, &[HARVESTED, SPARE], SPARE, &block),
                    &[],
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: UpdateOriginEndpoint expected 200, got {status} {body}"
            );
            let after = read_endpoint(&emulator, case).await;
            assert_stored_filter(case, &filter_of(&after, family.member, SPARE), &block);
            assert!(
                filter_of(&after, family.member, HARVESTED).is_null(),
                "case {case:?}: the harvested manifest must keep the block it had, got \
                 {after}"
            );

            // What the update stored is exactly what the create judges: a job naming the
            // manifest whose window is now pinned is refused, and one naming the manifest
            // left unpinned is served.
            let (status, refused) = create_job(
                &emulator,
                *family,
                &[SPARE],
                "hjr-job-pinned",
                now + 3600.0,
                now + 7200.0,
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: a job naming the pinned manifest expected 400, got \
                 {status} {refused}"
            );
            assert_eq!(
                refused["ValidationExceptionType"],
                json!("HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION"),
                "case {case:?}: expected the model's pinned-window discriminator, got \
                 {refused}"
            );
            let (status, created) = create_job(
                &emulator,
                *family,
                &[HARVESTED],
                "hjr-job-free",
                now + 3600.0,
                now + 7200.0,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a job naming the manifest left unpinned expected 200, got \
                 {status} {created}"
            );
        }
    }
}

/// RULE, the status half — only a job that can still harvest pins its manifests, whichever
/// way the update would break the reference: once the job has reached a status it cannot
/// leave, the same window-pinning update is accepted.
#[tokio::test]
async fn only_a_harvest_job_that_can_still_harvest_pins_its_manifests_windows() {
    // One family is enough here: the table above already varies the family, and what this
    // one varies is the job's status.
    let family = FAMILIES[0];
    for row in JOB_STATUSES {
        let case = row.label;
        let now = epoch_seconds_from_now(0.0).floor();
        let emulator =
            emulator_with_job(case, family, now + row.start_offset, now + row.end_offset).await;
        if row.cancel {
            let (status, cancelled) = emulator
                .call("PUT", &format!("{}/{JOB}", jobs_path()), None)
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CancelHarvestJob expected 200, got {status} {cancelled}"
            );
        }
        // Nobody moves the status but the clock: the row waits for the one its schedule
        // owes the job rather than assuming it has already fallen due.
        await_status(&emulator, case, row.status).await;

        // The update that pins the harvested manifest's own window, the same one every row
        // sends.
        let block = json!({"Start": now + 60.0, "End": now + 120.0});
        let (status, body) = emulator
            .update_endpoint(
                GROUP,
                CHANNEL,
                ENDPOINT,
                endpoint_body_filtering(family, &[HARVESTED, SPARE], HARVESTED, &block),
                &[],
            )
            .await;
        assert_eq!(
            status, row.expected_status,
            "case {case:?}: an update pinning the harvested manifest's window expected {}, \
             got {status} {body}",
            row.expected_status
        );

        let after = read_endpoint(&emulator, case).await;
        let stored = filter_of(&after, family.member, HARVESTED);
        if row.expected_status == 200 {
            assert_stored_filter(case, &stored, &block);
        } else {
            assert!(
                stored.is_null(),
                "case {case:?}: a refused update must leave the manifest unpinned, got \
                 {after}"
            );
        }
    }
}

/// Read the job until it reports `target`, so a row judges the status the clock owes
/// rather than racing it.
async fn await_status(emulator: &Emulator, case: &str, target: &str) {
    for _ in 0..POLL_LIMIT {
        let job = read_job(emulator, case).await;
        if job["Status"] == json!(target) {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the job never reached {target}");
}
