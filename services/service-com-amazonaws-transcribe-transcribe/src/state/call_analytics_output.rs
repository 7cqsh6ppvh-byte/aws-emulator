// SPDX-License-Identifier: CC0-1.0

//! The output document a finished CALL ANALYTICS job serves at the location it reports.
//!
//! Each job family's reported location serves the document of ITS OWN family, in the
//! schema that family's consumers read: a Call Analytics consumer reads a Call Analytics
//! output document, and the batch-transcription envelope ([`super::transcript_document`])
//! is not one. The Smithy model describes only the LOCATION — `OutputLocation` on the
//! start and `Transcript$TranscriptFileUri` on the finished job
//! (`smithy_query(query="operation", operation="StartCallAnalyticsJob")`,
//! `smithy_query(query="doc", shape="Transcript", member="TranscriptFileUri")`) — so the
//! document's own members are this family's published output schema rather than a
//! modelled shape: a PascalCase document whose top level names the job it is the output
//! of (`JobName`), the status that job finished in (`JobStatus`), the account that ran
//! it, the language the service identified for the call, the `ChannelDefinitions` the job
//! was started with, and the per-turn `Transcript` with the `ConversationCharacteristics`
//! and `Categories` an analysis of the call fills in.
//!
//! WHAT IS IN IT: nothing of the call itself. No call is transcribed, no call
//! characteristic or sentiment is derived and no category is matched (see the module
//! header of [`crate::state`]), so every member an analysis would have filled is PRESENT
//! and EMPTY rather than absent — the true document of an analysis that heard no words,
//! never an invented turn, sentiment or category match. That is what lets a consumer of
//! this family read the document it fetched: it finds the job the document belongs to
//! under the member it looks that up in, and walks each per-turn and per-participant
//! structure to its end instead of failing on one that is not there.

use super::*;

/// The Call Analytics output document of `record`, the JSON a client that follows the
/// `Transcript.TranscriptFileUri` (or `RedactedTranscriptFileUri`) of a finished Call
/// Analytics job fetches.
///
/// Every member is read off the stored record — the job's own name and terminal status,
/// the language it identified ([`identified_language`]) and the channel definitions its
/// start named — so the document a location serves names the job that produced it and
/// says exactly what that job reports, and two reads of it are the same bytes.
///
/// `LanguageCode` is written only once the service has identified one, which is when the
/// job completes: a document is owed only by a job that FINISHED, so it carries the
/// language that job reports.
pub fn call_analytics_document(record: &CallAnalyticsJobRecord) -> String {
    let mut document = ::serde_json::Map::new();
    document.insert("JobName".to_string(), record.name.clone().into());
    document.insert("JobStatus".to_string(), record.status.clone().into());
    document.insert(
        "AccountId".to_string(),
        ::engine::emulator_account_id().into(),
    );
    if let Some(language_code) = record.language_code.as_deref() {
        document.insert("LanguageCode".to_string(), language_code.into());
    }
    // The per-turn transcript of the call: one entry per turn a speaker took, which is
    // what nothing here produced, so the list is EMPTY and a consumer walks it to its
    // end rather than finding no member at all.
    document.insert("Transcript".to_string(), ::serde_json::json!([]));
    document.insert(
        "ChannelDefinitions".to_string(),
        channel_definitions(record.channel_definitions.as_deref()),
    );
    document.insert(
        "ConversationCharacteristics".to_string(),
        conversation_characteristics(),
    );
    // The categories the analysis matched, which is none: a category's rules are held in
    // this service's own state and nothing evaluates one against a call
    // ([`CallAnalyticsCategoryRecord`]). Both members a consumer reads the match through
    // are present — the list of matched category names, and the per-category detail of
    // where in the call each matched.
    document.insert(
        "Categories".to_string(),
        ::serde_json::json!({"MatchedCategories": [], "MatchedDetails": {}}),
    );
    ::serde_json::Value::Object(document).to_string()
}

/// The `ChannelDefinitions` the document reports: which speaker the job was told is on
/// which channel, exactly as the start named them.
///
/// "Makes it possible to specify which speaker is on which channel"
/// (`smithy_query(query="shape", shape="ChannelDefinition")`) — a `ChannelId` with the
/// `ParticipantRole` on it, and "Omitting this parameter is equivalent to specifying both
/// participants", so a definition that named no role is reported with none rather than
/// with a role the request did not state. A job started with no definitions at all
/// reports an empty list, for the reason the module header gives: the member is there to
/// be walked.
fn channel_definitions(definitions: Option<&[ChannelDefinition]>) -> ::serde_json::Value {
    ::serde_json::Value::Array(
        definitions
            .unwrap_or_default()
            .iter()
            .map(|definition| {
                let mut reported = ::serde_json::Map::new();
                reported.insert("ChannelId".to_string(), definition.channel_id.into());
                if let Some(role) = definition.participant_role.as_deref() {
                    reported.insert("ParticipantRole".to_string(), role.into());
                }
                ::serde_json::Value::Object(reported)
            })
            .collect(),
    )
}

/// The `ConversationCharacteristics` of the call: what the analysis measured ACROSS the
/// whole conversation — the time nobody talked, the interruptions, how long the call ran,
/// the sentiment, and the talk speed and talk time per participant.
///
/// Nothing listened to the call, so every one of them is the characteristic of a
/// conversation with no turn in it: no instance, no interrupter, no participant detail
/// and nothing timed. Each structure is PRESENT — a consumer reads an interruption count
/// and a per-participant map it can iterate — and no sentiment or speaking rate is
/// invented for a call nothing heard.
fn conversation_characteristics() -> ::serde_json::Value {
    ::serde_json::json!({
        "NonTalkTime": {"Instances": [], "TotalTimeMillis": 0},
        "Interruptions": {
            "InterruptionsByInterrupter": {},
            "TotalCount": 0,
            "TotalTimeMillis": 0,
        },
        "TotalConversationDurationMillis": 0,
        "Sentiment": {"OverallSentiment": {}, "SentimentByPeriod": {}},
        "TalkSpeed": {"DetailsByParticipant": {}},
        "TalkTime": {"DetailsByParticipant": {}, "TotalTimeMillis": 0},
    })
}

/// The object a reported Call Analytics output location serves: the document of `record`
/// at the address `uri` names, or `None` when that URI addresses no object of this
/// emulator's object store ([`super::output_object`]).
pub(super) fn call_analytics_object(
    uri: &str,
    record: &CallAnalyticsJobRecord,
) -> Option<OutputObject> {
    output_object(uri, call_analytics_document(record))
}
