// SPDX-License-Identifier: CC0-1.0

//! What a submitted output's `Preset` reference RESOLVES TO: the encoder settings the
//! named preset holds, materialised into the output the job is stored and reported with.
//!
//! `Output$Preset` is "Use Preset to specify a preset for your transcoding settings.
//! Provide the system or custom preset name", and a preset's own `Settings`
//! (`PresetSettings`) carry the very members an output states inline — its
//! `ContainerSettings`, its `VideoDescription` and its audio and caption descriptions. So
//! a job whose output names a preset is a job whose output IS those settings: the
//! reference is resolved once, when the job is submitted, against the preset record as it
//! then stands, and every reader of the job afterwards reports the same effective output.
//! Resolving at submit time is what makes a job's effective settings stable: a later edit
//! or delete of the preset cannot change what an already submitted job will be encoded
//! with.

use super::*;
use crate::ops::types::{CaptionDescription, CaptionDescriptionPreset};

/// `settings` with every output's `Preset` reference resolved against `presets`.
///
/// Applied to the graph a job is stored from — the request's own `Settings` with the
/// referenced template's laid under it — after that graph has been validated, so every
/// `Preset` an output states is a preset this store holds ([`SettingsProblem::PresetNotFound`]
/// is what an output naming anything else gets) and the graph carries at most
/// [`MAX_OUTPUTS_PER_JOB`] outputs ([`SettingsProblem::TooManyOutputs`] is what a larger one
/// gets), which is what bounds the work here: one clone of a stored preset's own settings
/// per output that names one. A name the store does not hold after all resolves to nothing
/// and leaves the output exactly as it was, rather than inventing settings for it.
pub fn settings_with_presets_resolved(
    settings: JobSettings,
    presets: &BTreeMap<String, PresetRecord>,
) -> JobSettings {
    JobSettings {
        output_groups: settings.output_groups.map(|groups| {
            groups
                .into_iter()
                .map(|group| OutputGroup {
                    outputs: group.outputs.map(|outputs| {
                        outputs
                            .into_iter()
                            .map(|output| output_with_preset_resolved(output, presets))
                            .collect()
                    }),
                    ..group
                })
                .collect()
        }),
        ..settings
    }
}

/// ONE output with the settings of the preset it names materialised onto it.
///
/// The output keeps every member the caller stated, the `Preset` name included — the job
/// records which preset it was created from — and gains, from that preset's `Settings`,
/// each member it did not state itself. Nothing is overwritten: an output that states a
/// member of its own has already said what it means by it, and an output that names no
/// preset, or names one this store does not hold, is unchanged.
fn output_with_preset_resolved(
    output: Output,
    presets: &BTreeMap<String, PresetRecord>,
) -> Output {
    let Some(settings) = stated_preset(&output)
        .and_then(|name| presets.get(name))
        .map(|preset| &preset.settings)
    else {
        return output;
    };
    Output {
        audio_descriptions: output
            .audio_descriptions
            .or_else(|| settings.audio_descriptions.clone()),
        caption_descriptions: output.caption_descriptions.or_else(|| {
            settings
                .caption_descriptions
                .as_ref()
                .map(|descriptions| descriptions.iter().map(output_caption).collect())
        }),
        container_settings: output
            .container_settings
            .or_else(|| settings.container_settings.clone()),
        video_description: output
            .video_description
            .or_else(|| settings.video_description.clone()),
        ..output
    }
}

/// A preset's caption description as the OUTPUT's caption description.
///
/// `CaptionDescriptionPreset` is `CaptionDescription` without the two members only an
/// output can state — which input captions the track is generated from
/// (`CaptionSelectorName`, `AudioSourceNames`) and the `Source` that says which of them it
/// is — so those stay absent rather than being invented: a preset states none of them, and
/// an output that wants them states them itself.
fn output_caption(preset: &CaptionDescriptionPreset) -> CaptionDescription {
    CaptionDescription {
        audio_source_names: None,
        caption_selector_name: None,
        custom_language_code: preset.custom_language_code.clone(),
        destination_settings: preset.destination_settings.clone(),
        language_code: preset.language_code.clone(),
        language_description: preset.language_description.clone(),
        source: None,
    }
}
