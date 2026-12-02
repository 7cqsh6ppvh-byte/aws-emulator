// SPDX-License-Identifier: CC0-1.0

//! The document a SYNCHRONOUS transcription's reported output location serves.
//!
//! It lives beside the job families' own output documents ([`super::jobs`]) because it is
//! the same rule for the same reason: a location this service REPORTS serves what the
//! answer would have carried, and what a transcription that produced no words carries is
//! an empty result with every member present — never invented speech (see
//! [`super::transcript_document`]).
//!
//! Everything else about the synchronous path — what the audio declares about itself, what
//! that refuses, and which address the transcript is written at — belongs to the one
//! operation that makes those determinations and lives with its handler
//! (`crate::ops::transcribe_audio`).

use crate::ops::types::{TranscribeAudioMetadata, TranscribeAudioResults};

/// The transcript document written at the location a request directed its output to: the
/// very `TranscriptResponse` the caller would have been handed had it asked for none, so
/// the location serves what the answer would have carried.
///
/// JSON, as `SyncOutputConfiguration$OutputMediaFileUri`'s own examples name a `.json`
/// file. Every member the call DETERMINED is written under the name the model gives it,
/// and nothing is written for one it determined nothing for.
pub fn sync_transcript_document(
    metadata: &TranscribeAudioMetadata,
    results: &TranscribeAudioResults,
) -> String {
    let mut reported = ::serde_json::Map::new();
    if let Some(codes) = metadata.language_codes.as_deref() {
        reported.insert(
            "LanguageCodes".to_string(),
            ::serde_json::Value::Array(
                codes
                    .iter()
                    .map(|item| {
                        ::serde_json::json!({
                            "LanguageCode": item.language_code,
                            "DurationInSeconds": item.duration_in_seconds,
                        })
                    })
                    .collect(),
            ),
        );
    }
    for (member, value) in [
        ("LanguageCode", ::serde_json::json!(metadata.language_code)),
        ("MediaFormat", ::serde_json::json!(metadata.media_format)),
        (
            "MediaSampleRateHertz",
            ::serde_json::json!(metadata.media_sample_rate_hertz),
        ),
        (
            "SpeakersCount",
            ::serde_json::json!(metadata.speakers_count),
        ),
        (
            "NumberOfChannels",
            ::serde_json::json!(metadata.number_of_channels),
        ),
    ] {
        if !value.is_null() {
            reported.insert(member.to_string(), value);
        }
    }
    let items = results.items.as_deref().unwrap_or_default();
    ::serde_json::json!({
        "Metadata": ::serde_json::Value::Object(reported),
        "Results": {
            "Transcript": results.transcript.clone().unwrap_or_default(),
            "Items": items
                .iter()
                .map(|item| ::serde_json::json!({"Id": item.id, "Content": item.content}))
                .collect::<Vec<_>>(),
        },
    })
    .to_string()
}
