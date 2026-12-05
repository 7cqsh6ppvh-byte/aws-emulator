// SPDX-License-Identifier: CC0-1.0

//! What this service does with each member of `MedicalScribeOutputStream`, over the whole
//! membership the refreshed model declares for that union.
//!
//! Declared as a child module of the suite that drives this operation end to end, because
//! `tests/all.rs` is this crate's declaration list and the merge gate refuses a fix that
//! edits it; migrating the crate to the `automod` layout removes that file and is a change
//! of its own rather than part of this one. The frame writers, the response-frame decoder
//! and the scope fixture are that suite's — one way of driving this operation, not two.
//!
//! The rules under test, each over a TABLE taken from the MODEL's own member list rather
//! than from names written out here, so a member a later model refresh adds extends every
//! table below with no edit:
//!
//! 1. Every member the model declares on the union is PLACED by this service: either an
//!    in-band ERROR, which reports this service's own answer about the call
//!    ([`IN_BAND_ERROR_MEMBERS`]), or an event whose content is RECOGNISED from the
//!    streamed audio ([`RECOGNISER_DERIVED_MEMBERS`]). The two groups are what the
//!    operation's own module documents, and the union of them has to be the model's whole
//!    membership — a member the model adds and neither group names fails here, which is the
//!    point: it is a member nobody decided what to do with.
//! 2. No member of the recognised group is ever framed into a response stream, whatever a
//!    stream configured and whatever it carried. This emulator runs no speech recogniser,
//!    so there is nothing it could put in one that the audio did not say: a stream that
//!    carried audio is answered with the modelled in-band failure and nothing else, and one
//!    that carried none with no frame at all.
//! 3. The two unions are different sets: a member of the OUTPUT union sent as an INPUT
//!    event is the modelled `ValidationException`, names the input union, and stores
//!    nothing.
//!
//! Both unions' members, and the note-template values the rows configure a session with,
//! are the model's own
//! (`smithy_query(query="shape",shape="MedicalScribeOutputStream,MedicalScribeInputStream,ManagedNoteTemplate,CustomTemplateBase",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use service_com_amazonaws_connecthealth_connecthealth::ops::start_medical_scribe_listening_session::{
    IN_BAND_ERROR_MEMBERS, MEMBER_INTERNAL_FAILURE_EXCEPTION, RECOGNISER_DERIVED_MEMBERS,
};

use super::{
    audio_event, binary_audio_event, configuration_event, decode_frames, end_of_session,
    event_frame, read_session, refusal_body, refusal_code, scope, session_id, start_headers,
    LANGUAGE_CODES, MEDIA_ENCODINGS, MODELED_PATH, NO_RECOGNISER,
};
use crate::domain_subscription_lifecycle::Emulator;

/// This service's Smithy model, so every table below is the model's own membership rather
/// than a copy of it that can drift.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-connecthealth-connecthealth.json"
));

/// The Region every request of this suite is signed for.
const REGION: &str = "us-east-1";

/// The sample rate every row negotiates: inside the modelled `@range` 8000..48000, which
/// the parent suite walks at each bound.
const SAMPLE_RATE: &str = "16000";

/// Every member the union `shape` declares, read off the model document.
fn union_members(shape: &str) -> BTreeSet<String> {
    let model: Value = serde_json::from_str(MODEL).expect("this service's Smithy model parses");
    let declared = &model["shapes"][format!("com.amazonaws.connecthealth#{shape}")];
    assert_eq!(
        declared["type"].as_str(),
        Some("union"),
        "the model must declare {shape} as a union, got {:?}",
        declared["type"]
    );
    declared["members"]
        .as_object()
        .unwrap_or_else(|| panic!("the model declares the members of {shape}"))
        .keys()
        .cloned()
        .collect()
}

/// The two groups this service places the output union's members in, as one set.
fn placed_members() -> BTreeSet<String> {
    IN_BAND_ERROR_MEMBERS
        .iter()
        .chain(RECOGNISER_DERIVED_MEMBERS)
        .map(|member| (*member).to_string())
        .collect()
}

/// A note template the rows configure a session with: the managed one, and the custom one
/// whose sections the caller itself names — the two shapes `NoteTemplateSettings` takes, so
/// no row's answer can depend on which kind of checklist a real recogniser would report.
fn managed_template() -> Value {
    json!({ "managedTemplate": { "templateType": "GIRPP" } })
}

/// See [`managed_template`]. `CustomTemplateBase` admits a different value set from
/// `ManagedNoteTemplate`, and the instructions sit inside the modelled `@length 1..20` list.
fn custom_template() -> Value {
    json!({
        "customTemplate": {
            "templateType": "BIRP",
            "templateInstructions": [
                { "sectionHeader": "Behavior", "sectionInstruction": "Summarise the behaviour" },
                { "sectionHeader": "Plan", "sectionInstruction": "List the next steps" },
            ],
        }
    })
}

/// RULE 1: every member the model declares on `MedicalScribeOutputStream` is placed in one
/// of the two groups this service states for that union, the groups do not overlap, and
/// neither names anything the model does not declare.
#[test]
fn every_output_stream_member_the_model_declares_is_placed() {
    let declared = union_members("MedicalScribeOutputStream");
    assert_eq!(
        declared,
        placed_members(),
        "case \"MedicalScribeOutputStream\": every member the model declares must be \
         placed in exactly one group — the in-band errors {IN_BAND_ERROR_MEMBERS:?} or the \
         recognised events {RECOGNISER_DERIVED_MEMBERS:?} — got the model's {declared:?}"
    );

    let in_band: BTreeSet<&str> = IN_BAND_ERROR_MEMBERS.iter().copied().collect();
    let recognised: BTreeSet<&str> = RECOGNISER_DERIVED_MEMBERS.iter().copied().collect();
    let both: Vec<&&str> = in_band.intersection(&recognised).collect();
    assert!(
        both.is_empty(),
        "case \"the two groups\": no member is both an in-band error and a recognised \
         event, got {both:?}"
    );
    assert!(
        in_band.contains(MEMBER_INTERNAL_FAILURE_EXCEPTION),
        "case \"the framed member\": the member this service frames is an in-band error, \
         got {in_band:?}"
    );

    // The INPUT union is a different set, which is why rule 3's table can be built from the
    // output union's members at all.
    let input = union_members("MedicalScribeInputStream");
    let shared: Vec<&String> = input.intersection(&declared).collect();
    assert!(
        shared.is_empty(),
        "case \"the two unions\": no member belongs to both the input and the output \
         stream, got {shared:?}"
    );
}

/// One row of the stream table: the events it frames into the request body, and whether it
/// carried audio, which is the only thing a response frame can follow from.
struct StreamRow {
    case: &'static str,
    events: Vec<Vec<u8>>,
    audio: bool,
}

/// RULE 2: a response stream carries no member whose content a recogniser produces — only
/// the modelled in-band failure, and only for a stream that carried audio.
///
/// The rows differ along what the rule generalises over: whether a configuration event
/// arrived at all, which note template it asked for (managed and custom, the two shapes the
/// settings take), which spelling of audio event carried the chunk (the JSON blob member and
/// the raw `@eventPayload`), how much audio arrived, and whether the client ended the
/// session.
#[tokio::test]
async fn no_recognised_event_is_ever_framed_into_a_response_stream() {
    let emulator = Emulator::new(REGION);
    let (domain_id, subscription_id) = scope(&emulator, "clinic").await;
    let recognised = union_members("MedicalScribeOutputStream")
        .into_iter()
        .filter(|member| RECOGNISER_DERIVED_MEMBERS.contains(&member.as_str()))
        .collect::<Vec<String>>();
    assert_eq!(
        recognised.len(),
        RECOGNISER_DERIVED_MEMBERS.len(),
        "the model must declare every recognised member this service places, got \
         {recognised:?}"
    );

    let rows = [
        StreamRow {
            case: "a stream that carries no event at all",
            events: Vec::new(),
            audio: false,
        },
        StreamRow {
            case: "a managed-template configuration and no audio",
            events: vec![configuration_event(
                &managed_template(),
                true,
                Some("Annual visit"),
            )],
            audio: false,
        },
        StreamRow {
            case: "a custom-template configuration and no audio",
            events: vec![configuration_event(&custom_template(), false, None)],
            audio: false,
        },
        StreamRow {
            case: "a managed-template configuration and one JSON audio chunk",
            events: vec![configuration_event(&managed_template(), false, None), audio_event()],
            audio: true,
        },
        StreamRow {
            case: "a custom-template configuration, raw audio and an end of session",
            events: vec![
                configuration_event(&custom_template(), true, Some("Follow-up")),
                binary_audio_event(&[7, 7, 7, 7]),
                end_of_session(),
            ],
            audio: true,
        },
        StreamRow {
            case: "nothing configured, both spellings of audio, ended by the client",
            events: vec![
                audio_event(),
                binary_audio_event(&[1, 2, 3]),
                end_of_session(),
            ],
            audio: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let session = session_id(7_000 + index as u64);
        let headers = start_headers(
            &session,
            &domain_id,
            &subscription_id,
            LANGUAGE_CODES[index % LANGUAGE_CODES.len()],
            SAMPLE_RATE,
            MEDIA_ENCODINGS[index % MEDIA_ENCODINGS.len()],
        );
        let body: Vec<u8> = row.events.iter().flatten().copied().collect();
        let response = emulator
            .send_bytes("POST", MODELED_PATH, &headers, body)
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: a start on a live scope is served, got {} {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );

        let frames = decode_frames(case, response.body());
        for member in &recognised {
            assert!(
                frames.iter().all(|frame| frame.event_type != *member),
                "case {case:?}: no {member} is invented for audio nothing recognised, got \
                 {frames:?}"
            );
        }
        match row.audio {
            true => {
                let framed: Vec<(&str, &str)> = frames
                    .iter()
                    .map(|frame| (frame.message_type.as_str(), frame.event_type.as_str()))
                    .collect();
                assert_eq!(
                    framed,
                    vec![("exception", MEMBER_INTERNAL_FAILURE_EXCEPTION)],
                    "case {case:?}: a stream that carried audio is answered with the \
                     modelled in-band failure and nothing else, got {frames:?}"
                );
                let reported: Value = serde_json::from_slice(&frames[0].payload)
                    .unwrap_or_else(|error| {
                        panic!("case {case:?}: the in-band payload must be JSON ({error})")
                    });
                assert_eq!(
                    reported.get("message").and_then(Value::as_str),
                    Some(NO_RECOGNISER),
                    "case {case:?}: the in-band failure says what was not produced, got \
                     {reported:?}"
                );
            }
            false => assert!(
                frames.is_empty(),
                "case {case:?}: a stream that carried no audio has nothing to be told, got \
                 {frames:?}"
            ),
        }

        // The session itself is real either way, and nothing is reported about artifacts no
        // post-stream action produced.
        let (status, read) = read_session(&emulator, &domain_id, &subscription_id, &session).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the started session is readable, got {read:?}"
        );
        let details = read
            .get("medicalScribeListeningSessionDetails")
            .unwrap_or_else(|| panic!("case {case:?}: the reader reports details, got {read:?}"));
        assert!(
            details.get("postStreamActionResult").is_none(),
            "case {case:?}: no post-stream result is invented, got {details:?}"
        );
    }
}

/// RULE 3: a member of the OUTPUT union sent as an INPUT event is the modelled
/// `ValidationException` naming the input union, and stores nothing.
///
/// One row per member the model declares on the output union, so the class is covered whole
/// rather than at the one member a hand-written row would pick.
#[tokio::test]
async fn an_output_stream_member_sent_as_an_input_event_is_refused() {
    let emulator = Emulator::new(REGION);
    let (domain_id, subscription_id) = scope(&emulator, "clinic").await;

    for (index, member) in union_members("MedicalScribeOutputStream")
        .into_iter()
        .enumerate()
    {
        let case = format!("an input frame naming {member}");
        let session = session_id(8_000 + index as u64);
        let headers = start_headers(
            &session,
            &domain_id,
            &subscription_id,
            LANGUAGE_CODES[0],
            SAMPLE_RATE,
            MEDIA_ENCODINGS[0],
        );
        let response = emulator
            .send_bytes(
                "POST",
                MODELED_PATH,
                &headers,
                event_frame(&member, &json!({})),
            )
            .await;
        assert_eq!(
            response.status().as_u16(),
            400,
            "case {case:?}: a frame naming no member of the input union is refused, got {} \
             {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let body = refusal_body(&case, &response);
        assert_eq!(
            refusal_code(&body),
            "ValidationException",
            "case {case:?}: the modelled refusal is ValidationException, got {body:?}"
        );
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(
            message.contains(&member) && message.contains("MedicalScribeInputStream"),
            "case {case:?}: the refusal names the frame's event type and the union it is no \
             member of, got {message:?}"
        );

        let (status, read) = read_session(&emulator, &domain_id, &subscription_id, &session).await;
        assert_eq!(
            status, 404,
            "case {case:?}: a refused stream persists no session, got {read:?}"
        );
    }
}
