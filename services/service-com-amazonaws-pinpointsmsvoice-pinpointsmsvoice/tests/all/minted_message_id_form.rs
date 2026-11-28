// SPDX-License-Identifier: CC0-1.0

//! The form of the `MessageId` `SendVoiceMessage` hands back.
//!
//! RULE: a server-minted message identifier is OPAQUE — every character of it is drawn
//! from the service's own randomness, so no part of it restates anything the caller sent
//! and no part of it restates anything about the store that minted it: not the instant of
//! the mint, not the order the mints happened in and not how many messages the service has
//! accepted. Holding one identifier therefore says nothing about the one minted before or
//! after it, while every identifier stays unique and is recorded under exactly the value
//! the caller was told
//! (`smithy_query(query="operation",operation="SendVoiceMessage",model_path="services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/smithy-model/com-amazonaws-pinpointsmsvoice-pinpointsmsvoice.json")`
//! types `SendVoiceMessageResponse$MessageId` as a plain `String` and documents it as "A
//! unique identifier for the voice message", so what the form has to be is opaque and
//! unique, and nothing more).
//!
//! The suite drives the real `restJson1` router, so the requests here are the bytes an AWS
//! SDK `pinpoint-sms-voice` client sends. The rows differ along what the rule generalises
//! over: which of the three message bodies the request carries, which optional members it
//! binds, which number it addresses, how many times the identical request is repeated, and
//! which store the mint happens in.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pinpointsmsvoice_pinpointsmsvoice::{
    ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState, EmulatedService,
};

/// How many characters a minted `MessageId` is written in.
const ID_CHARACTERS: usize = 32;

/// The longest leading run two minted identifiers may have in common.
///
/// Characters drawn from randomness agree on a 12-character prefix with probability
/// 16^-12 (about 3e-15 per pair, so never over the pairs a suite can send), while an
/// identifier whose leading half is DERIVED from something the mints share — the
/// wall-clock instant, a fixed prefix, a counter's padding — agrees on far more than that.
const MAX_SHARED_PREFIX: usize = 12;

/// The longest run of `0` characters a minted identifier may carry.
///
/// A counter written into an identifier is zero-padded to the width it is written in, so a
/// long run of zeroes is how such a counter shows up whatever its width; random characters
/// produce a run this long with probability about 2e-13 per identifier.
const MAX_ZERO_RUN: usize = 12;

/// How many identical sends the opacity rows make. Far below
/// `MAX_RECORDED_VOICE_MESSAGES`, so no record is evicted while the suite reads them back.
const REPEATED_SENDS: usize = 48;

/// One HTTP answer: the status and the parsed JSON body (`Value::Null` when empty).
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The `MessageId` the answer reports, or the empty string when it reports none.
    fn message_id(&self) -> String {
        self.body
            .get("MessageId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

/// The emulator under test, over the one shared engine the test also reads state from (the
/// record of a sent message is observable only there).
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite drives unsigned requests; signature verification is the framework's
        // own concern and is covered where it lives.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // The account holds the entitlement this API's resource-scoped actions need, so a
        // send reaches the mint rather than the authorization refusal
        // (`legacy_surface_authorization.rs` owns that half).
        engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .legacy_surface_entitled = true;
        Self { router, engine }
    }

    /// `SendVoiceMessage` with `body`.
    async fn send_voice(&self, body: Value) -> Answer {
        let request = http::Request::builder()
            .method("POST")
            .uri("https://sms-voice.us-east-1.amazonaws.com/v1/sms-voice/voice/message")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/sms-voice/aws4_request, \
                 SignedHeaders=host, Signature=00",
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request must build");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        Answer { status, body }
    }

    /// The `MessageId` of every message the store holds, oldest first.
    fn recorded_ids(&self) -> Vec<String> {
        self.engine
            .state::<ComAmazonawsPinpointsmsvoicePinpointsmsvoiceState>()
            .lock()
            .sent_messages
            .iter()
            .map(|message| message.message_id.clone())
            .collect()
    }
}

/// Requests spanning the shapes a served send can take: each of the three message bodies
/// `VoiceMessageContent` declares, a body carrying only its text and one carrying every
/// member, a request binding nothing optional and one binding all of it, and a body with
/// no member bound at all (still one body, so still a served send).
fn served_requests() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a plain text body carrying only its text",
            json!({
                "DestinationPhoneNumber": "+12065550100",
                "Content": { "PlainTextMessage": { "Text": "one" } },
            }),
        ),
        (
            "a plain text body carrying every member",
            json!({
                "DestinationPhoneNumber": "+12065550101",
                "Content": {
                    "PlainTextMessage": {
                        "Text": "two",
                        "LanguageCode": "en-US",
                        "VoiceId": "Matthew",
                    },
                },
            }),
        ),
        (
            "an SSML body",
            json!({
                "DestinationPhoneNumber": "+12065550102",
                "Content": { "SSMLMessage": { "Text": "<speak>three</speak>" } },
            }),
        ),
        (
            "a call instructions body",
            json!({
                "DestinationPhoneNumber": "+12065550103",
                "Content": { "CallInstructionsMessage": { "Text": "four" } },
            }),
        ),
        (
            "every optional member of the send bound",
            json!({
                "ConfigurationSetName": "voice.events_2026-config",
                "CallerId": "+12065550111",
                "OriginationPhoneNumber": "+12065550122",
                "DestinationPhoneNumber": "+12065550104",
                "Content": { "PlainTextMessage": { "Text": "five" } },
            }),
        ),
        (
            "a body with no member bound",
            json!({
                "DestinationPhoneNumber": "+12065550105",
                "Content": { "PlainTextMessage": {} },
            }),
        ),
    ]
}

/// How many leading characters `left` and `right` have in common.
fn shared_prefix(left: &str, right: &str) -> usize {
    left.chars()
        .zip(right.chars())
        .take_while(|(left, right)| left == right)
        .count()
}

/// The longest run of `0` characters in `id`.
fn longest_zero_run(id: &str) -> usize {
    id.split(|character| character != '0')
        .map(str::len)
        .max()
        .unwrap_or_default()
}

/// Assert `id` has the form every minted identifier has, naming `case` on failure.
fn assert_identifier_form(case: &str, id: &str) {
    assert_eq!(
        id.chars().count(),
        ID_CHARACTERS,
        "case {case:?}: a minted MessageId is {ID_CHARACTERS} characters, got {id:?}"
    );
    assert!(
        id.chars()
            .all(|character| matches!(character, '0'..='9' | 'a'..='f')),
        "case {case:?}: a minted MessageId is written in lowercase hexadecimal, got {id:?}"
    );
    let zeroes = longest_zero_run(id);
    assert!(
        zeroes < MAX_ZERO_RUN,
        "case {case:?}: a minted MessageId carries no zero-padded counter, got a run of \
         {zeroes} zeroes in {id:?}"
    );
}

/// RULE: whatever a served request carries, the identifier it earns has the one minted
/// form, is unique among every identifier the store has minted, and is recorded under
/// exactly the value the caller was told.
#[tokio::test]
async fn every_served_send_mints_one_opaque_identifier_and_records_it() {
    let harness = Harness::new();
    let mut minted: Vec<(String, String)> = Vec::new();

    // Each row twice: an identical request repeated earns a new identifier, because the
    // mint reads nothing of the request.
    for attempt in 1..=2 {
        for (case, body) in served_requests() {
            let case = format!("{case} (attempt {attempt})");
            let sent = harness.send_voice(body).await;
            assert_eq!(
                sent.status, 200,
                "case {case:?}: a served send answers 200, got {} {}",
                sent.status, sent.body
            );
            let id = sent.message_id();
            assert_identifier_form(&case, &id);
            minted.push((case, id));
        }
    }

    let distinct: BTreeSet<&String> = minted.iter().map(|(_, id)| id).collect();
    assert_eq!(
        distinct.len(),
        minted.len(),
        "every mint is its own identifier, got {} distinct out of {}: {:?}",
        distinct.len(),
        minted.len(),
        minted
    );

    assert_eq!(
        harness.recorded_ids(),
        minted.iter().map(|(_, id)| id.clone()).collect::<Vec<_>>(),
        "every accepted send is recorded under the identifier its caller was told, got {:?} \
         for {minted:?}",
        harness.recorded_ids()
    );
}

/// RULE: no part of a minted identifier restates the store it came from — neither the
/// number of sends the store has accepted, written out in a width an identifier of this
/// length could carry it in, nor the instant or the order of the mint, which a derived
/// leading half would make readable.
#[tokio::test]
async fn no_part_of_a_minted_identifier_reports_the_store_it_came_from() {
    let harness = Harness::new();
    let body = json!({
        "DestinationPhoneNumber": "+12065550100",
        "Content": { "PlainTextMessage": { "Text": "one" } },
    });

    let mut minted: Vec<String> = Vec::new();
    for ordinal in 1..=REPEATED_SENDS {
        let sent = harness.send_voice(body.clone()).await;
        assert_eq!(
            sent.status, 200,
            "send {ordinal}: a served send answers 200, got {} {}",
            sent.status, sent.body
        );
        let id = sent.message_id();
        assert_identifier_form(&format!("send {ordinal}"), &id);
        minted.push(id);
    }

    // The count of accepted sends appears in no identifier, in either width an identifier
    // of this length could carry a whole counter in (its half and its whole). A narrower
    // padding is covered by the zero-run bound `assert_identifier_form` applies, which a
    // counter of any width trips and random characters do not.
    for (index, id) in minted.iter().enumerate() {
        let ordinal = index + 1;
        for width in [ID_CHARACTERS / 2, ID_CHARACTERS] {
            let written = format!("{ordinal:0width$x}");
            assert!(
                !id.contains(&written),
                "send {ordinal}: the identifier reports no count of accepted sends, got \
                 {written:?} inside {id:?}"
            );
        }
    }

    // Two identifiers minted from the same store agree on no long leading run, so nothing
    // the mints share — a clock, a prefix, a counter's padding — is readable off them.
    for (left_index, left) in minted.iter().enumerate() {
        for right in minted.iter().skip(left_index + 1) {
            let shared = shared_prefix(left, right);
            assert!(
                shared < MAX_SHARED_PREFIX,
                "two minted identifiers share at most {MAX_SHARED_PREFIX} leading \
                 characters, got {shared} shared by {left:?} and {right:?}"
            );
        }
    }

    // The mint order is not readable off the identifiers either: ordering them as text
    // does not reproduce the order they were minted in.
    let mut sorted = minted.clone();
    sorted.sort();
    assert_ne!(
        sorted, minted,
        "the order {REPEATED_SENDS} identifiers were minted in must not be their text \
         order, got {minted:?}"
    );
}

/// RULE: the mint reads nothing of the store, so two independent stores answering their
/// very first send mint unrelated identifiers — where an identifier carrying a per-store
/// counter would hand both callers the same part.
#[tokio::test]
async fn independent_stores_mint_unrelated_first_identifiers() {
    let body = json!({
        "DestinationPhoneNumber": "+12065550100",
        "Content": { "PlainTextMessage": { "Text": "one" } },
    });

    let mut first_ids: Vec<String> = Vec::new();
    for store in 1..=4 {
        let harness = Harness::new();
        let sent = harness.send_voice(body.clone()).await;
        assert_eq!(
            sent.status, 200,
            "store {store}: a served send answers 200, got {} {}",
            sent.status, sent.body
        );
        let id = sent.message_id();
        assert_identifier_form(&format!("store {store}"), &id);
        first_ids.push(id);
    }

    for (left_index, left) in first_ids.iter().enumerate() {
        for (right_index, right) in first_ids.iter().enumerate().skip(left_index + 1) {
            assert_ne!(
                left,
                right,
                "stores {} and {}: each store's first send mints its own identifier, got \
                 {left:?} twice",
                left_index + 1,
                right_index + 1
            );
            let shared = shared_prefix(left, right);
            assert!(
                shared < MAX_SHARED_PREFIX,
                "stores {} and {}: two stores' first identifiers share at most \
                 {MAX_SHARED_PREFIX} leading characters, got {shared} shared by {left:?} \
                 and {right:?}",
                left_index + 1,
                right_index + 1
            );
        }
    }
}
