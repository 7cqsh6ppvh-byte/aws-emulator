// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of a settings graph whose output names a PRESET the account
//! does not hold.
//!
//! The rule under test: a request member that REFERENCES a resource which does not resolve
//! addresses a missing resource, so it is refused with the modelled `NotFoundException`
//! (404) carrying this service's one not-found sentence, naming the member by the wire path
//! the request wrote the reference at — the model's own member names
//! (`JobSettings$OutputGroups` -> `outputGroups`, `OutputGroup$Outputs` -> `outputs`,
//! `Output$Preset` -> `preset`, from
//! `smithy_query(query="shape",shape="JobSettings,OutputGroup,Output",model_path="services/service-com-amazonaws-mediaconvert-mediaconvert/smithy-model/com-amazonaws-mediaconvert-mediaconvert.json")`)
//! with the request's own list indices. It holds wherever such a reference is made: an
//! output of the graph a job submits, and an output of the graph it inherits from a job
//! template.
//!
//! What is wrong with the GRAPH itself — no input, no output, a reference stated but blank,
//! encoder settings stated twice — is a different refusal (the modelled
//! `BadRequestException`, 400) and belongs to `tests/all/output_preset_reference.rs`, which
//! drives this rule through all three doors handed such a graph using the expectation this
//! suite exports.
//!
//! Each case drives the real restJson1 wire path through the router (the harness is the one
//! `job_lifecycle` builds), so what is asserted is the bytes a client would see.

use serde_json::{json, Value};

use service_com_amazonaws_mediaconvert_mediaconvert::state::{
    not_found_message, output_preset_path,
};

use super::job_lifecycle::{Emulator, Reply, ROLE};

/// A preset the fixtures create and some rows then delete.
const PRESET: &str = "unresolved-reference-preset";

/// One output: either the preset it names, or the container it is written in —
/// `Output$Preset` is "You can specify either Preset or Container settings, but not both".
fn output(index: usize, preset: Option<&str>) -> Value {
    match preset {
        Some(preset) => json!({
            "nameModifier": format!("_p{index}"),
            "preset": preset
        }),
        None => json!({
            "nameModifier": format!("_c{index}"),
            "containerSettings": { "container": "MP4" }
        }),
    }
}

/// `groups` output groups of `outputs` outputs each, where the output at `at` names
/// `preset` and every other output states its own container.
fn output_groups(groups: usize, outputs: usize, at: (usize, usize), preset: &str) -> Value {
    let groups: Vec<Value> = (0..groups)
        .map(|group| {
            let outputs: Vec<Value> = (0..outputs)
                .map(|output_index| {
                    let names_preset = (group, output_index) == at;
                    output(output_index, names_preset.then_some(preset))
                })
                .collect();
            json!({
                "name": format!("File Group {group}"),
                "outputs": outputs,
                "outputGroupSettings": {
                    "type": "FILE_GROUP_SETTINGS",
                    "fileGroupSettings": {
                        "destination": format!("s3://example-bucket/out{group}/")
                    }
                }
            })
        })
        .collect();
    json!(groups)
}

/// A `JobSettings` carrying one input file and the output groups above.
fn job_settings(groups: usize, outputs: usize, at: (usize, usize), preset: &str) -> Value {
    json!({
        "inputs": [{ "fileInput": "s3://example-bucket/in/a.mp4" }],
        "outputGroups": output_groups(groups, outputs, at, preset)
    })
}

/// A `JobTemplateSettings` carrying one input template — which holds no file input, the
/// file being the job's — and the output groups above.
fn template_settings(groups: usize, outputs: usize, at: (usize, usize), preset: &str) -> Value {
    json!({
        "inputs": [{ "timecodeSource": "ZEROBASED" }],
        "outputGroups": output_groups(groups, outputs, at, preset)
    })
}

/// Create the preset every row references.
async fn create_fixture_preset(emulator: &Emulator) {
    let created = emulator
        .create_preset(json!({
            "name": PRESET,
            "settings": { "containerSettings": { "container": "MP4" } }
        }))
        .await;
    assert_eq!(
        created.status, 201,
        "the fixture preset must be created, got {} with body {}",
        created.status, created.body
    );
}

/// Assert `reply` is the missing-resource refusal for the `Preset` of the output at `at`:
/// HTTP 404, code `NotFoundException`, and the crate's one not-found sentence naming that
/// member's wire path and nothing else.
///
/// `pub(crate)` because the suite that drives the whole output rule through all three doors
/// handed a settings graph (`tests/all/output_preset_reference.rs`) states the same
/// expectation, and one expectation beats a second copy of it.
pub(crate) fn assert_unresolved(case: &str, at: (usize, usize), reply: &Reply) {
    let expected = not_found_message(&output_preset_path(at.0, at.1));
    assert_eq!(
        reply.status, 404,
        "case {case:?}: expected HTTP 404, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some("NotFoundException"),
        "case {case:?}: expected NotFoundException, got {:?} with body {}",
        reply.error_type,
        reply.body
    );
    assert_eq!(
        reply.string("/message"),
        expected,
        "case {case:?}: expected {expected:?}, got {}",
        reply.body
    );
}

/// How a row's reference comes to resolve to nothing, and where the graph that carries it
/// reaches `CreateJob` from.
#[derive(Clone, Copy, Debug)]
enum Row {
    /// The job's own `Settings` names a preset that was never created.
    NeverCreated,
    /// The job's own `Settings` names a preset that was created and then deleted.
    Deleted,
    /// The job names a job template whose output named a preset that has since been
    /// deleted, so the dangling reference arrives in the graph the job INHERITS.
    DeletedAfterTemplate,
}

/// `CreateJob` naming a preset that does not resolve is the missing-resource 404, naming
/// the wire path of the output's `Preset` that failed to resolve.
///
/// The rows span what the rule generalises over: where in the graph the reference sits
/// (which output of which group), how many groups and outputs the graph carries, whether
/// the preset was never created or was deleted after being referenced, and whether the
/// graph is the request's own or the one it inherits from a job template.
#[tokio::test]
async fn create_job_naming_a_preset_that_does_not_resolve_is_the_missing_resource_404() {
    // The sentence itself, anchored once here so this suite is a regression test for the
    // WORDING and not only for the status: it names the member by the wire path the request
    // wrote the reference at, and carries nothing of the preset the caller named.
    assert_eq!(
        not_found_message(&output_preset_path(0, 0)),
        "The resource you specified in settings.outputGroups[0].outputs[0].preset was not \
         found.",
        "case the sentence itself: got {:?}",
        not_found_message(&output_preset_path(0, 0))
    );

    for (case, row, groups, outputs, at) in [
        (
            "the only output of the only group, never created",
            Row::NeverCreated,
            1usize,
            1usize,
            (0usize, 0usize),
        ),
        (
            "the second output of the first group, deleted after it was created",
            Row::Deleted,
            2,
            2,
            (0, 1),
        ),
        (
            "the first output of the second group, never created",
            Row::NeverCreated,
            2,
            3,
            (1, 0),
        ),
        (
            "the third output of the third group, deleted after it was created",
            Row::Deleted,
            3,
            3,
            (2, 2),
        ),
        (
            "inherited from a job template whose preset was then deleted",
            Row::DeletedAfterTemplate,
            1,
            1,
            (0, 0),
        ),
        (
            "inherited from a job template, at the second output of the second group",
            Row::DeletedAfterTemplate,
            2,
            2,
            (1, 1),
        ),
    ] {
        // One account per row, so what the row's own reference resolves to is all that
        // decides the answer.
        let emulator = Emulator::new();
        let request = match row {
            Row::NeverCreated => json!({
                "role": ROLE,
                "settings": job_settings(groups, outputs, at, PRESET)
            }),
            Row::Deleted => {
                create_fixture_preset(&emulator).await;
                // The identical submission succeeds while the preset is there, so the row
                // pins the DELETE as what changed the answer.
                let before = emulator
                    .create_job(json!({
                        "role": ROLE,
                        "settings": job_settings(groups, outputs, at, PRESET)
                    }))
                    .await;
                assert_eq!(
                    before.status, 201,
                    "case {case:?}: the control job must be created while the preset is \
                     there, got {} with body {}",
                    before.status, before.body
                );
                let deleted = emulator.delete_preset(PRESET).await;
                assert_eq!(
                    deleted.status, 202,
                    "case {case:?}: the fixture preset must be deleted, got {} with body {}",
                    deleted.status, deleted.body
                );
                json!({
                    "role": ROLE,
                    "settings": job_settings(groups, outputs, at, PRESET)
                })
            }
            Row::DeletedAfterTemplate => {
                create_fixture_preset(&emulator).await;
                let template = emulator
                    .create_job_template(json!({
                        "name": "inherited-template",
                        "settings": template_settings(groups, outputs, at, PRESET)
                    }))
                    .await;
                assert_eq!(
                    template.status, 201,
                    "case {case:?}: the fixture template must be created, got {} with body {}",
                    template.status, template.body
                );
                // The job states only its input and takes its outputs from the template, so
                // the dangling reference is one the graph it INHERITS carries.
                let from_template = json!({
                    "role": ROLE,
                    "jobTemplate": "inherited-template",
                    "settings": { "inputs": [{ "fileInput": "s3://example-bucket/in/a.mp4" }] }
                });
                let before = emulator.create_job(from_template.clone()).await;
                assert_eq!(
                    before.status, 201,
                    "case {case:?}: the control job must be created while the preset is \
                     there, got {} with body {}",
                    before.status, before.body
                );
                let deleted = emulator.delete_preset(PRESET).await;
                assert_eq!(
                    deleted.status, 202,
                    "case {case:?}: the fixture preset must be deleted, got {} with body {}",
                    deleted.status, deleted.body
                );
                from_template
            }
        };

        let refused = emulator.create_job(request).await;
        assert_unresolved(case, at, &refused);
    }
}
