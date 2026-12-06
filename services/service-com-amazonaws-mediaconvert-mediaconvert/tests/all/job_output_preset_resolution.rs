// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of what a submitted output's `Preset` reference RESOLVES TO in
//! the job the service stores and reports.
//!
//! The one rule every case below is a row of: an output that names a preset is encoded with
//! that preset's settings, so the job the service stores carries those settings materialised
//! into the output — read off the preset record as it stands when the job is created — and
//! every reader of the job reports them.
//!
//! The members come from the model: `Output$Preset` is "Use Preset to specify a preset for
//! your transcoding settings. Provide the system or custom preset name. You can specify
//! either Preset or Container settings, but not both", and `Preset$Settings` is a
//! `PresetSettings` carrying exactly the four encoder members an output states inline —
//! `ContainerSettings`, `VideoDescription`, `AudioDescriptions` and `CaptionDescriptions`
//! (`smithy_query(query="shape",shape="PresetSettings,Output",model_path="services/service-com-amazonaws-mediaconvert-mediaconvert/smithy-model/com-amazonaws-mediaconvert-mediaconvert.json")`).
//! A preset's caption description is a `CaptionDescriptionPreset`, which is an output's
//! `CaptionDescription` without the members only an output can state (`CaptionSelectorName`,
//! `AudioSourceNames`, `Source`), so those stay absent.
//!
//! Every expectation about what a preset supplies is read back from the preset itself
//! through `GetPreset`, never hand-written, and every case drives the real restJson1 wire
//! path through the crate's one test harness — so what is asserted is the bytes a client
//! would see, never an internal call.
//!
//! Which `Preset` references are ACCEPTED at all (a name nothing holds, both halves stated
//! at once, neither) is `tests/all/output_preset_reference.rs`; the codec a jobs query reads
//! off a resolved output is `tests/all/jobs_query_output_codecs.rs`. The ceiling that bounds
//! the resolution — how many outputs one settings graph may carry — is the last case here,
//! because it is what keeps this resolution's cost independent of what one request asks for.

use serde_json::{json, Value};
use service_com_amazonaws_mediaconvert_mediaconvert::state::{
    JobTemplateSettingsProblem, SettingsProblem, MAX_OUTPUTS_PER_JOB,
};

use super::job_lifecycle::{Emulator, ROLE};
use super::job_search::job_ids;
use super::output_preset_reference::{
    a_published_preset, job_settings, stored_jobs, template_settings,
};

/// The four `PresetSettings` members an output is encoded from, as they are spelled on the
/// wire — the set this suite asserts over, so a row states only which of them its preset
/// holds.
const ENCODER_MEMBERS: [&str; 4] = [
    "containerSettings",
    "videoDescription",
    "audioDescriptions",
    "captionDescriptions",
];

/// The input every job here reads, so no row differs in its source.
const INPUT_URI: &str = "s3://example-bucket/in/clip.mp4";

/// An output that states its encoder settings by NAMING a preset.
fn preset_output(preset: &str, name_modifier: &str) -> Value {
    json!({ "nameModifier": name_modifier, "preset": preset })
}

/// An output that states its encoder settings INLINE, so no row's expectation about a
/// resolved output can be satisfied by one that was never resolved.
fn inline_output(name_modifier: &str) -> Value {
    json!({
        "nameModifier": name_modifier,
        "containerSettings": { "container": "M3U8" },
        "videoDescription": { "width": 1920, "height": 1080 }
    })
}

/// Create the preset `name` with `settings`.
async fn create_preset(emulator: &Emulator, name: &str, settings: Value) {
    let created = emulator
        .create_preset(json!({ "name": name, "settings": settings }))
        .await;
    assert_eq!(
        created.status, 201,
        "the fixture preset {name:?} must be created: got {} with body {}",
        created.status, created.body
    );
}

/// The `Settings` the preset `name` holds, as `GetPreset` reports them.
///
/// `pub(crate)` because the suite about which `Preset` references are ACCEPTED asserts what
/// an accepted one resolved to as well, and one reader of a preset's own settings beats a
/// second copy of it.
pub(crate) async fn preset_settings(emulator: &Emulator, name: &str) -> Value {
    let fetched = emulator
        .send("GET", &format!("/2017-08-29/presets/{name}"), None)
        .await;
    assert_eq!(
        fetched.status, 200,
        "GetPreset {name:?} must answer HTTP 200, got {} with body {}",
        fetched.status, fetched.body
    );
    fetched.at("/preset/settings").clone()
}

/// Assert ONE output reports the effective settings of the preset it named: every encoder
/// member the preset holds, with the value the preset holds for it, and no encoder member
/// the preset does not hold.
///
/// `stated` is the output the submission sent, so the members it stated of its own are
/// asserted as sent and the reference itself is asserted to survive.
fn assert_output_resolved(
    case: &str,
    reader: &str,
    stated: &Value,
    settings: &Value,
    read: &Value,
) {
    assert_eq!(
        read.get("preset"),
        stated.get("preset"),
        "case {case:?} via {reader}: the output must still name the preset it was created \
         from, got {read}"
    );
    assert_eq!(
        read.get("nameModifier"),
        stated.get("nameModifier"),
        "case {case:?} via {reader}: the output must keep the member the submission stated, \
         got {read}"
    );
    for member in ENCODER_MEMBERS {
        let expected = stated.get(member).or_else(|| settings.get(member));
        let actual = read.get(member);
        assert_eq!(
            actual, expected,
            "case {case:?} via {reader}: expected {member} {expected:?} resolved from the \
             preset, got {actual:?} in {read}"
        );
    }
}

/// Assert every output of `groups` reports its effective settings, through the job body
/// `job` reports under `reader`.
async fn assert_job_resolved(
    emulator: &Emulator,
    case: &str,
    reader: &str,
    groups: &[Vec<Value>],
    job: &Value,
) {
    for (group, outputs) in groups.iter().enumerate() {
        for (index, stated) in outputs.iter().enumerate() {
            let pointer = format!("/settings/outputGroups/{group}/outputs/{index}");
            let read = job.pointer(&pointer).cloned().unwrap_or(Value::Null);
            let settings = match stated.get("preset").and_then(Value::as_str) {
                Some(preset) => preset_settings(emulator, preset).await,
                None => Value::Null,
            };
            let case = format!("{case} at {pointer}");
            assert_output_resolved(&case, reader, stated, &settings, &read);
        }
    }
}

/// Every reader of a job reports the one resolved graph: the body `CreateJob` answered, and
/// the job as `GetJob`, `ListJobs` and `SearchJobs` report it.
async fn assert_every_reader_resolved(
    emulator: &Emulator,
    case: &str,
    groups: &[Vec<Value>],
    created: &Value,
    id: &str,
) {
    assert_job_resolved(emulator, case, "CreateJob", groups, created).await;

    let fetched = emulator.get_job(id).await;
    assert_eq!(
        fetched.status, 200,
        "case {case:?}: GetJob must answer HTTP 200, got {} with body {}",
        fetched.status, fetched.body
    );
    assert_job_resolved(emulator, case, "GetJob", groups, fetched.at("/job")).await;

    for (reader, path) in [
        ("ListJobs", "/2017-08-29/jobs"),
        ("SearchJobs", "/2017-08-29/search"),
    ] {
        let listed = emulator.send("GET", path, None).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: {reader} must answer HTTP 200, got {} with body {}",
            listed.status, listed.body
        );
        let position = job_ids(&listed)
            .into_iter()
            .position(|listed_id| listed_id == id)
            .unwrap_or_else(|| {
                panic!("case {case:?}: {reader} must list the job {id:?}, got {}", listed.body)
            });
        let entry = listed
            .at(&format!("/jobs/{position}"))
            .clone();
        assert_job_resolved(emulator, case, reader, groups, &entry).await;
    }
}

/// One row of the table: how a failing assertion names it, the preset it creates (and the
/// settings that preset holds), and the outputs of each output group the submission states.
struct Row {
    case: &'static str,
    preset: &'static str,
    settings: Option<Value>,
    groups: Vec<Vec<Value>>,
}

/// The table, spanning what the rule generalises over: WHICH encoder members the preset
/// holds (a container alone; a container and a video description; those plus audio
/// descriptions; a container and caption descriptions), the KIND of preset (one the account
/// created, one the service published), and WHERE the preset-backed output sits (the only
/// output, the second output of a group beside an inline one, the output of a second group).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a preset holding a container alone",
            preset: "container-only",
            settings: Some(json!({ "containerSettings": { "container": "MP4" } })),
            groups: vec![vec![preset_output("container-only", "-only")]],
        },
        Row {
            case: "a preset holding a container and a video description",
            preset: "video-640",
            settings: Some(json!({
                "containerSettings": { "container": "MP4" },
                "videoDescription": {
                    "width": 640,
                    "height": 360,
                    "codecSettings": {
                        "codec": "H_264",
                        "h264Settings": {
                            "rateControlMode": "QVBR",
                            "qvbrSettings": { "qvbrQualityLevel": 5 },
                            "maxBitrate": 1_500_000
                        }
                    }
                }
            })),
            groups: vec![vec![preset_output("video-640", "-small")]],
        },
        Row {
            case: "a preset holding audio descriptions too",
            preset: "audio-and-video",
            settings: Some(json!({
                "containerSettings": { "container": "MP4" },
                "videoDescription": {
                    "width": 1280,
                    "height": 720,
                    "codecSettings": { "codec": "H_265" }
                },
                "audioDescriptions": [{
                    "audioSourceName": "Audio Selector 1",
                    "codecSettings": { "codec": "AAC" }
                }]
            })),
            groups: vec![vec![preset_output("audio-and-video", "-hd")]],
        },
        Row {
            case: "a preset holding caption descriptions",
            preset: "with-captions",
            settings: Some(json!({
                "containerSettings": { "container": "MP4" },
                "captionDescriptions": [{
                    "languageCode": "ENG",
                    "languageDescription": "English",
                    "destinationSettings": { "destinationType": "SRT" }
                }]
            })),
            groups: vec![vec![preset_output("with-captions", "-cc")]],
        },
        Row {
            case: "the SECOND output of a group, beside one stating its settings inline",
            preset: "second-output",
            settings: Some(json!({
                "containerSettings": { "container": "MP4" },
                "videoDescription": { "width": 426, "height": 240 }
            })),
            groups: vec![vec![
                inline_output("-inline"),
                preset_output("second-output", "-tiny"),
            ]],
        },
        Row {
            case: "the output of a SECOND output group",
            preset: "second-group",
            settings: Some(json!({
                "containerSettings": { "container": "MP4" },
                "videoDescription": { "width": 854, "height": 480 }
            })),
            groups: vec![
                vec![inline_output("-inline")],
                vec![preset_output("second-group", "-sd")],
            ],
        },
    ]
}

/// A job's output that names a preset is stored and reported with that preset's encoder
/// settings — whichever of them the preset holds, wherever the output sits, and whether the
/// job stated the output itself or inherited it from a job template.
#[tokio::test]
async fn an_output_naming_a_preset_reports_that_preset_s_settings() {
    let emulator = Emulator::new();

    // Rows the account created, plus one on a preset the service publishes, so the rule is
    // driven over a preset no case here wrote the settings of.
    let mut rows = rows();
    let published = a_published_preset(&emulator).await;
    let published_output = json!({ "nameModifier": "-built-in", "preset": published });
    rows.push(Row {
        case: "a preset the service published",
        preset: "",
        settings: None,
        groups: vec![vec![published_output]],
    });

    for (index, row) in rows.iter().enumerate() {
        if let Some(settings) = row.settings.clone() {
            create_preset(&emulator, row.preset, settings).await;
        }

        // The submission that states the outputs itself.
        let created = emulator
            .create_job(json!({ "role": ROLE, "settings": job_settings(&row.groups) }))
            .await;
        assert_eq!(
            created.status, 201,
            "case {:?} via CreateJob: expected HTTP 201, got {} with body {}",
            row.case, created.status, created.body
        );
        let case = format!("{} stated by the job", row.case);
        assert_every_reader_resolved(
            &emulator,
            &case,
            &row.groups,
            created.at("/job"),
            &created.string("/job/id"),
        )
        .await;

        // The same outputs INHERITED from a job template: the graph a job is stored from is
        // the merged one, so the reference it inherits is resolved exactly as one it stated.
        let template = format!("template-for-row-{index}");
        let stored_template = emulator
            .create_job_template(json!({
                "name": &template,
                "settings": template_settings(&row.groups)
            }))
            .await;
        assert_eq!(
            stored_template.status, 201,
            "case {:?}: the job template must be created, got {} with body {}",
            row.case, stored_template.status, stored_template.body
        );
        let from_template = emulator
            .create_job(json!({
                "role": ROLE,
                "jobTemplate": &template,
                "settings": { "inputs": [{ "fileInput": INPUT_URI }] }
            }))
            .await;
        assert_eq!(
            from_template.status, 201,
            "case {:?} via a job template: expected HTTP 201, got {} with body {}",
            row.case, from_template.status, from_template.body
        );
        let case = format!("{} inherited from a job template", row.case);
        assert_every_reader_resolved(
            &emulator,
            &case,
            &row.groups,
            from_template.at("/job"),
            &from_template.string("/job/id"),
        )
        .await;

        // The TEMPLATE itself keeps the reference unresolved: it is not a job, and the job
        // created from it is where the preset is resolved.
        let read_back = emulator.get_job_template(&template).await;
        for (group, outputs) in row.groups.iter().enumerate() {
            for (index, stated) in outputs.iter().enumerate() {
                let pointer =
                    format!("/jobTemplate/settings/outputGroups/{group}/outputs/{index}");
                assert_eq!(
                    read_back.at(&pointer),
                    stated,
                    "case {:?}: the template must store the output as it was written, got {}",
                    row.case,
                    read_back.body
                );
            }
        }
    }
}

/// The ceiling that bounds the resolution: one settings graph carries at most
/// `MAX_OUTPUTS_PER_JOB` outputs, counted over every output group, at every door handed
/// such a graph — so neither the graph a record stores nor the per-output resolution above
/// grows with what one request asks for.
///
/// The table spans the published bound: one output, the bound itself, one past it, and the
/// bound and one past it reached across two output groups (the count is the graph's, not one
/// group's).
#[tokio::test]
async fn a_settings_graph_carries_at_most_the_bounded_number_of_outputs() {
    let emulator = Emulator::new();
    let preset = "bounded-outputs";
    create_preset(
        &emulator,
        preset,
        json!({ "containerSettings": { "container": "MP4" } }),
    )
    .await;

    // `count` outputs, all naming the same preset, laid out over `groups` output groups.
    let spread = |count: usize, groups: usize| -> Vec<Vec<Value>> {
        let mut laid_out: Vec<Vec<Value>> = vec![Vec::new(); groups];
        for index in 0..count {
            let output = preset_output(preset, &format!("-{index}"));
            if let Some(group) = laid_out.get_mut(index % groups) {
                group.push(output);
            }
        }
        laid_out
    };

    let cases: Vec<(String, Vec<Vec<Value>>, bool)> = vec![
        ("one output".to_string(), spread(1, 1), true),
        (
            format!("{MAX_OUTPUTS_PER_JOB} outputs, the bound itself"),
            spread(MAX_OUTPUTS_PER_JOB, 1),
            true,
        ),
        (
            format!("{} outputs, one past the bound", MAX_OUTPUTS_PER_JOB + 1),
            spread(MAX_OUTPUTS_PER_JOB + 1, 1),
            false,
        ),
        (
            format!("{MAX_OUTPUTS_PER_JOB} outputs across two groups"),
            spread(MAX_OUTPUTS_PER_JOB, 2),
            true,
        ),
        (
            format!(
                "{} outputs across two groups, one past the bound",
                MAX_OUTPUTS_PER_JOB + 1
            ),
            spread(MAX_OUTPUTS_PER_JOB + 1, 2),
            false,
        ),
    ];

    for (index, (case, groups, accepted)) in cases.iter().enumerate() {
        let counted: usize = groups.iter().map(Vec::len).sum();
        let before = stored_jobs(&emulator).await;
        let job = emulator
            .create_job(json!({ "role": ROLE, "settings": job_settings(groups) }))
            .await;
        let template = emulator
            .create_job_template(json!({
                "name": format!("bounded-outputs-{index}"),
                "settings": template_settings(groups)
            }))
            .await;

        if *accepted {
            assert_eq!(
                job.status, 201,
                "case {case:?}: CreateJob must accept the graph, got {} with body {}",
                job.status, job.body
            );
            assert_eq!(
                template.status, 201,
                "case {case:?}: CreateJobTemplate must accept the graph, got {} with body {}",
                template.status, template.body
            );
            // Every output of an accepted graph is resolved, the last one included.
            let last = counted - 1;
            let pointer = format!(
                "/job/settings/outputGroups/{}/outputs/{}",
                last % groups.len(),
                last / groups.len()
            );
            let read = job.at(&pointer);
            assert_eq!(
                read.pointer("/containerSettings/container")
                    .and_then(Value::as_str),
                Some("MP4"),
                "case {case:?}: the output at {pointer} must carry the preset's container, \
                 got {read}"
            );
        } else {
            for (door, reply, expected) in [
                (
                    "CreateJob",
                    &job,
                    SettingsProblem::TooManyOutputs { count: counted }.message(),
                ),
                (
                    "CreateJobTemplate",
                    &template,
                    // A template's door states the same problem under its own
                    // invalid-settings sentence, which is that door's wording rule.
                    JobTemplateSettingsProblem::Outputs(SettingsProblem::TooManyOutputs {
                        count: counted,
                    })
                    .message(),
                ),
            ] {
                assert_eq!(
                    reply.status, 400,
                    "case {case:?} via {door}: a graph past the bound must be refused, got {} \
                     with body {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    reply.error_type.as_deref(),
                    Some("BadRequestException"),
                    "case {case:?} via {door}: expected BadRequestException, got {:?} with \
                     body {}",
                    reply.error_type,
                    reply.body
                );
                assert_eq!(
                    reply.string("/message"),
                    expected,
                    "case {case:?} via {door}: expected the ceiling's own sentence, got {}",
                    reply.body
                );
            }
            let after = stored_jobs(&emulator).await;
            assert_eq!(
                after, before,
                "case {case:?}: a refused submission must store no job, got {after} after \
                 {before}"
            );
        }
    }
}

/// The resolution happens ONCE, when the job is created: a preset edited or deleted
/// afterwards cannot change what an already submitted job reports, while a job submitted
/// after the edit carries the new settings.
#[tokio::test]
async fn a_job_keeps_the_settings_its_preset_held_when_it_was_created() {
    let emulator = Emulator::new();
    let preset = "edited-after-use";
    create_preset(
        &emulator,
        preset,
        json!({
            "containerSettings": { "container": "MP4" },
            "videoDescription": { "width": 640, "height": 360 }
        }),
    )
    .await;

    let groups = vec![vec![preset_output(preset, "-before")]];
    let before = emulator
        .create_job(json!({ "role": ROLE, "settings": job_settings(&groups) }))
        .await;
    assert_eq!(
        before.status, 201,
        "the job submitted before the edit must be created: got {} with body {}",
        before.status, before.body
    );
    let before_id = before.string("/job/id");
    let as_created = before
        .at("/job/settings/outputGroups/0/outputs/0")
        .clone();

    // The preset is re-stated with a different frame size, which is what a later job is
    // encoded with.
    let updated = emulator
        .send(
            "PUT",
            &format!("/2017-08-29/presets/{preset}"),
            Some(json!({
                "settings": {
                    "containerSettings": { "container": "MP4" },
                    "videoDescription": { "width": 1920, "height": 1080 }
                }
            })),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "UpdatePreset must answer HTTP 200, got {} with body {}",
        updated.status, updated.body
    );

    let after = emulator
        .create_job(json!({ "role": ROLE, "settings": job_settings(&groups) }))
        .await;
    assert_eq!(
        after.status, 201,
        "the job submitted after the edit must be created: got {} with body {}",
        after.status, after.body
    );
    let after_id = after.string("/job/id");

    for (case, id, width, height) in [
        ("submitted before the edit", &before_id, 640, 360),
        ("submitted after the edit", &after_id, 1920, 1080),
    ] {
        let fetched = emulator.get_job(id).await;
        let output = fetched.at("/job/settings/outputGroups/0/outputs/0");
        assert_eq!(
            output.pointer("/videoDescription/width").and_then(Value::as_i64),
            Some(width),
            "case {case:?}: expected the width the preset held at submit time, got {output}"
        );
        assert_eq!(
            output.pointer("/videoDescription/height").and_then(Value::as_i64),
            Some(height),
            "case {case:?}: expected the height the preset held at submit time, got {output}"
        );
    }

    // Deleting the preset changes neither job: the settings are the job's own now.
    let deleted = emulator.delete_preset(preset).await;
    assert_eq!(
        deleted.status, 202,
        "DeletePreset must answer HTTP 202, got {} with body {}",
        deleted.status, deleted.body
    );
    let fetched = emulator.get_job(&before_id).await;
    assert_eq!(
        fetched.at("/job/settings/outputGroups/0/outputs/0"),
        &as_created,
        "the job must report the output it was created with after its preset was deleted, \
         got {}",
        fetched.body
    );
}
