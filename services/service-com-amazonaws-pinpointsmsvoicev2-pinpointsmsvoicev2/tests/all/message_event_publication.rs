// SPDX-License-Identifier: CC0-1.0

//! What a send PUBLISHES about itself: the message-sending event an accepted
//! `SendTextMessage` reports on its configuration set's event destinations.
//!
//! The rule under test: a send ends in exactly one terminal event, whose event type, message
//! status and status description the destination number decides — AWS's SMS simulator
//! destination numbers end in the outcome AWS publishes for each of them, and every other
//! number in the outcome of a message a carrier took — and that event is reported by each
//! enabled event destination of the configuration set the send named whose
//! `MatchingEventTypes` cover its type (`ALL` covering every event, `<FAMILY>_ALL` every
//! event of one family, as the `EventType` enum spells them), as one JSON record naming the
//! send's `MessageId` and echoing the `Context` the request carried. A `DryRun` send is
//! validated and not sent, so it reports no event at all.
//!
//! The rows span what the rule generalises over: the destination number (each published
//! simulator number, in both E.164 forms the `PhoneNumber` member admits, another number of
//! the same country, and numbers of two further countries), the `MatchingEventTypes` of the
//! destination (`ALL`, the family's own `_ALL`, the exact type, another family's, and an
//! unrelated type), and whether the send was a dry run.
//!
//! WHERE the record lands — the log group of a `CloudWatchLogsDestination`, read back
//! through CloudWatch Logs' own `FilterLogEvents` — is a cross-service question and is
//! pinned in `core/router/tests/all/sms_voice_event_destination_delivery.rs`, because only
//! that suite mounts both services over one engine. What this suite pins is the service's own
//! half: which event a send ends in, which destinations report it, what the record says, and
//! that the send is answered whatever the destination does with it.

use std::collections::HashMap;
use std::time::{Duration, SystemTime};

use service_com_amazonaws_pinpointsmsvoicev2_pinpointsmsvoicev2 as sms_voice;
use sms_voice::ops::types::EVENT_TYPE_VALUES;
use sms_voice::state::{message_body, message_events};
use smithy_server_runtime::MultiServiceRouter;

/// The region these tests sign for.
const REGION: &str = "us-west-2";

/// The account id every emulated ARN carries.
const ACCOUNT_ID: &str = emulator_server::EMULATOR_ACCOUNT_ID;

/// One emulator: the shared engine plus a router with only this service mounted.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: std::sync::Arc<engine::InMemoryEngine> =
            std::sync::Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These tests assert behaviour, not signatures; the emulator verifies signatures
        // itself and a service never checks them.
        router.set_request_authentication(false);
        router.register_service(sms_voice::EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and answer `(http status, parsed JSON body)`.
    async fn call(&self, operation: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("PinpointSMSVoiceV2.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sms-voice/aws4_request, \
                     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null)
        };
        (status, parsed)
    }

    /// Call one operation and require HTTP 200, reporting the body when it is not.
    async fn ok(&self, case: &str, operation: &str, body: serde_json::Value) -> serde_json::Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {parsed}"
        );
        parsed
    }
}

/// A log group ARN of this account, as a `CloudWatchLogsDestination` names one
/// (`arn:aws:logs:<region>:<account>:log-group:<name>`).
fn log_group_arn(name: &str) -> String {
    format!("arn:aws:logs:{REGION}:{ACCOUNT_ID}:log-group:{name}")
}

/// An IAM role ARN of this account, as a `CloudWatchLogsDestination` names one.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT_ID}:role/{name}")
}

// The destination numbers whose outcome AWS publishes: the SMS simulator destination
// numbers, one per outcome. Both forms the `PhoneNumber` member admits
// (`^\+?[1-9][0-9]{1,18}$`) name the same number.
/// See the comment above.
const SUCCESS_SIMULATOR: &str = "+46790645100";
/// See the comment above [`SUCCESS_SIMULATOR`].
const BLOCKED_SIMULATOR: &str = "+46790645102";

/// One row of the destination-number table: the number a send names, and the terminal event
/// it must end in.
struct OutcomeRow {
    case: &'static str,
    destination: &'static str,
    event_type: &'static str,
    message_status: &'static str,
    message_status_description: &'static str,
    iso_country_code: &'static str,
}

/// Every outcome a destination number decides, success, failure and default.
const OUTCOME_ROWS: &[OutcomeRow] = &[
    OutcomeRow {
        case: "the published success simulator number",
        destination: SUCCESS_SIMULATOR,
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "SE",
    },
    OutcomeRow {
        case: "the published success simulator number without its leading +",
        destination: "46790645100",
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "SE",
    },
    OutcomeRow {
        case: "the published blocked simulator number",
        destination: BLOCKED_SIMULATOR,
        event_type: "TEXT_BLOCKED",
        message_status: "BLOCKED",
        message_status_description: "Phone has blocked SMS",
        iso_country_code: "SE",
    },
    OutcomeRow {
        case: "the published blocked simulator number without its leading +",
        destination: "46790645102",
        event_type: "TEXT_BLOCKED",
        message_status: "BLOCKED",
        message_status_description: "Phone has blocked SMS",
        iso_country_code: "SE",
    },
    OutcomeRow {
        case: "another number of the same country as the simulator numbers",
        destination: "+46701234567",
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "SE",
    },
    OutcomeRow {
        case: "a destination number of another country",
        destination: "+447700900123",
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "GB",
    },
    OutcomeRow {
        case: "a destination number of a third country",
        destination: "+12065550100",
        event_type: "TEXT_SUCCESSFUL",
        message_status: "SUCCESSFUL",
        message_status_description: "Message has been accepted by phone carrier",
        iso_country_code: "US",
    },
];

/// The destination number decides the terminal event, and nothing else does.
#[test]
fn the_destination_number_decides_the_event_a_send_ends_in() {
    for row in OUTCOME_ROWS {
        let outcome = message_events::text_outcome(row.destination);
        assert_eq!(
            outcome.event_type, row.event_type,
            "case {:?}: expected eventType {:?}, got {:?}",
            row.case, row.event_type, outcome.event_type
        );
        assert_eq!(
            outcome.message_status, row.message_status,
            "case {:?}: expected messageStatus {:?}, got {:?}",
            row.case, row.message_status, outcome.message_status
        );
        assert_eq!(
            outcome.message_status_description, row.message_status_description,
            "case {:?}: expected messageStatusDescription {:?}, got {:?}",
            row.case, row.message_status_description, outcome.message_status_description
        );
    }
}

/// The country a record reports is the one the DESTINATION number belongs to, read from the
/// number's own digits — so it follows the request, in either E.164 form, and a value whose
/// digits name no country at all reports none.
#[test]
fn the_country_reported_is_the_destination_numbers_own() {
    for row in OUTCOME_ROWS {
        let read = message_events::iso_country_code(row.destination);
        assert_eq!(
            read.as_deref(),
            Some(row.iso_country_code),
            "case {:?}: expected isoCountryCode {:?}, got {read:?}",
            row.case,
            row.iso_country_code
        );
    }
    // A country calling code the published numbering plan assigns to nobody names no
    // country, so the record claims none.
    for unassigned in ["+99912345678", "+21012345678"] {
        assert_eq!(
            message_events::iso_country_code(unassigned),
            None,
            "case {unassigned:?}: a number of no country reports no isoCountryCode"
        );
    }
}

/// One row of the matching table: a destination's `MatchingEventTypes`, an event type, and
/// whether that destination reports that event.
struct MatchingRow {
    case: &'static str,
    matching: &'static [&'static str],
    event_type: &'static str,
    covered: bool,
}

/// Which `MatchingEventTypes` cover which event, over the three ways one is named plus the
/// ones that name another event.
const MATCHING_ROWS: &[MatchingRow] = &[
    MatchingRow {
        case: "ALL covers a text event",
        matching: &["ALL"],
        event_type: "TEXT_SUCCESSFUL",
        covered: true,
    },
    MatchingRow {
        case: "ALL covers an event of another family",
        matching: &["ALL"],
        event_type: "VOICE_COMPLETED",
        covered: true,
    },
    MatchingRow {
        case: "the family's own _ALL covers a text event",
        matching: &["TEXT_ALL"],
        event_type: "TEXT_BLOCKED",
        covered: true,
    },
    MatchingRow {
        case: "the family's own _ALL covers no other family's event",
        matching: &["TEXT_ALL"],
        event_type: "VOICE_COMPLETED",
        covered: false,
    },
    MatchingRow {
        case: "the exact event type",
        matching: &["TEXT_BLOCKED"],
        event_type: "TEXT_BLOCKED",
        covered: true,
    },
    MatchingRow {
        case: "an event type of the same family that is not the event",
        matching: &["TEXT_BLOCKED"],
        event_type: "TEXT_SUCCESSFUL",
        covered: false,
    },
    MatchingRow {
        case: "an event type the issue did not cite",
        matching: &["TEXT_INVALID_MESSAGE"],
        event_type: "TEXT_INVALID_MESSAGE",
        covered: true,
    },
    MatchingRow {
        case: "another family's _ALL values only",
        matching: &["VOICE_ALL", "MEDIA_ALL", "RCS_ALL"],
        event_type: "TEXT_SUCCESSFUL",
        covered: false,
    },
    MatchingRow {
        case: "one of several values naming the event",
        matching: &["VOICE_ALL", "TEXT_SUCCESSFUL"],
        event_type: "TEXT_SUCCESSFUL",
        covered: true,
    },
    MatchingRow {
        case: "no values at all",
        matching: &[],
        event_type: "TEXT_SUCCESSFUL",
        covered: false,
    },
];

/// `MatchingEventTypes` as the stored record holds them.
fn matching(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// A destination reports exactly the events its `MatchingEventTypes` cover.
#[test]
fn matching_event_types_select_the_events_a_destination_reports() {
    for row in MATCHING_ROWS {
        let covered = message_events::covers(&matching(row.matching), row.event_type);
        assert_eq!(
            covered, row.covered,
            "case {:?}: expected MatchingEventTypes {:?} to cover {:?} = {}, got {covered}",
            row.case, row.matching, row.event_type, row.covered
        );
    }
}

/// The same rule over the WHOLE `EventType` enum: `ALL` covers every value, and a family's
/// own `_ALL` covers exactly the values of that family.
#[test]
fn all_covers_every_event_type_and_a_family_covers_its_own() {
    let families = ["TEXT", "VOICE", "MEDIA", "RCS"];
    for event_type in EVENT_TYPE_VALUES {
        assert!(
            message_events::covers(&matching(&["ALL"]), event_type),
            "case {event_type:?}: ALL must cover every event type"
        );
        let family = event_type
            .split_once('_')
            .map(|(family, _)| family)
            .unwrap_or(event_type);
        for candidate in families {
            let covered =
                message_events::covers(&matching(&[&format!("{candidate}_ALL")]), event_type);
            assert_eq!(
                covered,
                candidate == family,
                "case {event_type:?}: expected {candidate}_ALL to cover it = {}, got {covered}",
                candidate == family
            );
        }
    }
}

/// The body every row's send carries: short, and written in the GSM 7-bit default alphabet,
/// so it is one part.
const SHORT_GSM_BODY: &str = "a body";

/// A send whose outcome event carries `context`, built the way the handler builds it.
fn sent(destination: &str, context: &[(&str, &str)]) -> sms_voice::state::SentMessage {
    sms_voice::state::SentMessage {
        message_id: "0123456789abcdef".to_string(),
        destination_phone_number: destination.to_string(),
        origination_identity: "phone-0001".to_string(),
        message_body: Some(SHORT_GSM_BODY.to_string()),
        message_type: Some("TRANSACTIONAL".to_string()),
        configuration_set_name: Some("a-set".to_string()),
        context: context
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect::<HashMap<String, String>>(),
        dry_run: false,
        sent_at: SystemTime::UNIX_EPOCH + Duration::from_millis(1_764_285_333_456),
    }
}

/// One row of the body table: a message body, the alphabet it is sent in, and how many
/// message parts it occupies.
struct BodyRow {
    case: &'static str,
    body: &'static str,
    encoding: &'static str,
    parts: usize,
}

/// The characters of the GSM 7-bit default alphabet and its extension table that a body
/// written in that alphabet may carry beside the ASCII letters.
///
/// Source: the "GSM 7 bit default alphabet" table and its extension table in GSM 03.38 /
/// 3GPP TS 23.038.
const GSM_SPECIALS: &str = "@£$¥èéùìòÇØøÅåΔ_ΦΓΛΩΠΨΣΘΞÆæßÉ¡§¿äöñüà^{}\\[~]|€";

/// The bodies under test: both alphabets, the characters each carries, and the two kinds of
/// character that force UCS-2. The published part CAPACITIES are driven by
/// [`the_body_decides_its_encoding_and_how_many_parts_it_occupies`] over bodies built to
/// each bound.
const BODY_ROWS: &[BodyRow] = &[
    BodyRow {
        case: "a short body of the default alphabet",
        body: SHORT_GSM_BODY,
        encoding: "GSM",
        parts: 1,
    },
    BodyRow {
        case: "a body carrying the alphabet's own special characters",
        body: GSM_SPECIALS,
        encoding: "GSM",
        parts: 1,
    },
    BodyRow {
        case: "a body carrying a character the default alphabet cannot write",
        body: "naïve",
        encoding: "UNICODE",
        parts: 1,
    },
    BodyRow {
        // A character outside the basic multilingual plane is TWO UCS-2 code units, so this
        // body is 6 + 2 = 8 of them.
        case: "a body carrying a character outside the basic multilingual plane",
        body: "hello 😀",
        encoding: "UNICODE",
        parts: 1,
    },
];

/// The per-part capacities a body is split against, one row per alphabet: the units a body
/// of it is measured in, how many of them one WHOLE message carries, and how many one part
/// of a SPLIT message carries.
///
/// Source: 3GPP TS 23.040 — one short message carries 140 octets of user data (160 septets
/// of the 7-bit alphabet, or 70 UCS-2 code units), and a part of a concatenated message
/// spends 6 of those octets on its header (153 septets, or 67 code units).
const CAPACITIES: &[(&str, &str, usize, usize, &str)] = &[
    ("the default alphabet", "0", 160, 153, "GSM"),
    ("UCS-2", "ж", 70, 67, "UNICODE"),
];

/// The body decides the alphabet it is sent in and the number of parts it occupies.
#[test]
fn the_body_decides_its_encoding_and_how_many_parts_it_occupies() {
    for row in BODY_ROWS {
        let encoding = message_body::encoding(row.body);
        assert_eq!(
            encoding, row.encoding,
            "case {:?}: expected messageEncoding {:?}, got {encoding:?}",
            row.case, row.encoding
        );
        let parts = message_body::parts(row.body);
        assert_eq!(
            parts, row.parts,
            "case {:?}: expected totalMessageParts {}, got {parts}",
            row.case, row.parts
        );
    }

    // Each published capacity, one unit past it, two whole concatenated parts, and one unit
    // past those.
    for (alphabet, unit, single, concatenated, encoding) in CAPACITIES {
        for (bound, length, expected) in [
            ("at the single-part capacity", *single, 1),
            ("one past the single-part capacity", single + 1, 2),
            ("at two whole concatenated parts", concatenated * 2, 2),
            ("one past two whole concatenated parts", concatenated * 2 + 1, 3),
        ] {
            let body = unit.repeat(length);
            let parts = message_body::parts(&body);
            assert_eq!(
                parts, expected,
                "case a body of {length} units of {alphabet} ({bound}): expected \
                 totalMessageParts {expected}, got {parts}"
            );
            let read = message_body::encoding(&body);
            assert_eq!(
                read, *encoding,
                "case a body of {length} units of {alphabet} ({bound}): expected \
                 messageEncoding {encoding:?}, got {read:?}"
            );
        }
    }

    // An empty body is still carried by one part, and it carries no character the default
    // alphabet cannot write.
    assert_eq!(
        (message_body::encoding(""), message_body::parts("")),
        ("GSM", 1),
        "case an empty body: expected the default alphabet and one part"
    );
}

/// The record a terminal event is written as: the send's own values, the outcome's
/// vocabulary, and the `isFinal` marker a consumer waits for.
#[test]
fn the_terminal_record_names_the_send_and_its_outcome() {
    for row in OUTCOME_ROWS {
        let message = sent(row.destination, &[("campaign", "spring"), ("tenant", "42")]);
        let event =
            message_events::text_message_outcome(&message, "+15551230001".to_string());
        let record: serde_json::Value = serde_json::from_str(&event.record())
            .unwrap_or_else(|error| panic!("case {:?}: the record is JSON, got {error}", row.case));
        let expected = serde_json::json!({
            "eventType": row.event_type,
            "eventVersion": "1.0",
            "eventTimestamp": 1_764_285_333_456_i64,
            "isFinal": true,
            "messageId": "0123456789abcdef",
            "messageRequestTimestamp": 1_764_285_333_456_i64,
            "destinationPhoneNumber": row.destination,
            "isoCountryCode": row.iso_country_code,
            "originationPhoneNumber": "+15551230001",
            "messageType": "TRANSACTIONAL",
            "messageStatus": row.message_status,
            "messageStatusDescription": row.message_status_description,
            "messageEncoding": "GSM",
            "totalMessageParts": 1,
            "context": { "campaign": "spring", "tenant": "42" },
        });
        assert_eq!(
            record, expected,
            "case {:?}: expected the record {expected}, got {record}",
            row.case
        );
    }
}

/// A send that carried no `Context` names no `context`: a member the send has no value for
/// is left out rather than written as null. The sender is always named, and where the
/// account holds no origination identity of its own it is the shared sender id the message
/// went out from.
#[test]
fn a_record_names_only_the_members_the_send_has_values_for() {
    let mut message = sent(SUCCESS_SIMULATOR, &[]);
    // A send that carried no body has nothing to measure, so the record reports neither
    // its encoding nor a part count.
    message.message_body = None;
    let event = message_events::text_message_outcome(
        &message,
        sms_voice::state::SHARED_SENDER_ID.to_string(),
    );
    let record: serde_json::Value =
        serde_json::from_str(&event.record()).expect("the record is JSON");
    for absent in ["context", "messageEncoding", "totalMessageParts"] {
        assert!(
            record.get(absent).is_none(),
            "case a send with no value for {absent}: expected no such member, got {record}"
        );
    }
    assert_eq!(
        record["originationPhoneNumber"],
        sms_voice::state::SHARED_SENDER_ID,
        "case a send from the shared sender id: the record names the sender, got {record}"
    );
    assert_eq!(
        record["messageId"], "0123456789abcdef",
        "case a send with no context: the record still names the message, got {record}"
    );
}

/// Over the wire: a send to a configuration set that holds a CloudWatch Logs event
/// destination is answered with its own `MessageId`, dry run or not, and a dry run's id is
/// not the real send's — the destination is pointed at a log group nothing here holds, so
/// the publication loses its record and the send is answered all the same.
#[tokio::test]
async fn a_send_is_answered_whatever_its_event_destination_does_with_the_event() {
    let emulator = Emulator::new();
    let case = "a set with an all-events CloudWatch Logs destination";
    emulator
        .ok(
            case,
            "CreateConfigurationSet",
            serde_json::json!({ "ConfigurationSetName": "answered-set" }),
        )
        .await;
    emulator
        .ok(
            case,
            "CreateEventDestination",
            serde_json::json!({
                "ConfigurationSetName": "answered-set",
                "EventDestinationName": "all-to-logs",
                "MatchingEventTypes": ["ALL"],
                "CloudWatchLogsDestination": {
                    "IamRoleArn": role_arn("sms-events"),
                    "LogGroupArn": log_group_arn("/sim2real/sms-events/answered"),
                },
            }),
        )
        .await;

    let mut minted: Vec<String> = Vec::new();
    for row in OUTCOME_ROWS {
        for dry_run in [false, true] {
            let answered = emulator
                .ok(
                    row.case,
                    "SendTextMessage",
                    serde_json::json!({
                        "ConfigurationSetName": "answered-set",
                        "DestinationPhoneNumber": row.destination,
                        "MessageBody": "a body",
                        "MessageType": "TRANSACTIONAL",
                        "DryRun": dry_run,
                        "Context": { "campaign": "spring" },
                    }),
                )
                .await;
            let message_id = answered["MessageId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?} (DryRun={dry_run}): the send answers a MessageId, got \
                         {answered}",
                        row.case
                    )
                })
                .to_string();
            assert!(
                !message_id.is_empty(),
                "case {:?} (DryRun={dry_run}): the MessageId must not be empty",
                row.case
            );
            assert!(
                !minted.contains(&message_id),
                "case {:?} (DryRun={dry_run}): every send mints its own MessageId, got {:?} \
                 twice in {minted:?}",
                row.case,
                message_id
            );
            minted.push(message_id);
        }
    }
}
