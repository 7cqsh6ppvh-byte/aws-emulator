// SPDX-License-Identifier: CC0-1.0

//! How `PutAuditEvents` refuses a call it cannot serve, driven over HTTP through the
//! same `MultiServiceRouter` the emulator serves with.
//!
//! Five rules, each asserted over a TABLE whose rows differ along what the rule
//! generalises over — the form of the channel reference, the account it names, whether
//! the channel it names is registered here, the fault class the request carries, and what
//! else the same request got wrong:
//!
//! 1. A refusal states the message AWS words for its class: the sentence the model
//!    documents, with nothing interpolated where that wording leaves no slot for a
//!    caller value, and the channel the request named where it does.
//! 2. A channel reference outside the modelled `@pattern` of `ChannelArn` is refused by
//!    the SERVICE, under the error its model declares for that fault, rather than by the
//!    generic constraint walk under a code this service's model does not contain.
//! 3. A channel ARN naming an account that is not the caller's is refused by the
//!    authorization layer in FRONT of this service — HTTP 403 `AccessDeniedException`,
//!    naming the action and the resource the request carried — and never by the service
//!    under one of its own modelled shapes, so the answer states no verdict about what this
//!    emulator holds. (The table spanning the accounts, Regions and grants that rule
//!    generalises over is `identity_authorization.rs`, which owns the gate's wording.)
//! 4. Both ways this service can state a refusal found before its handler ran — the
//!    wrapper that serves the operation, and the service's own refusal seam — take ONE
//!    decision about a channel reference, so the same violation set is answered the same
//!    way whichever of them answers it.
//! 5. Every fault this operation's model declares a shape for is answered under THAT
//!    shape — its code, its modelled status and its `message` member — so a generated
//!    client, which has a handler for those shapes and for nothing else, can read it.
//!
//! The client is this crate's one test harness, reached from the suite that owns it.

use std::sync::Arc;

use crate::put_audit_events::{channel_arn, ev, Ev, Harness, Reply, REGION};
use service_com_amazonaws_cloudtraildata_cloudtraildataservice::ops::put_audit_events::CHANNEL_ARN_PATTERN;
use service_com_amazonaws_cloudtraildata_cloudtraildataservice::state::Channel;
use service_com_amazonaws_cloudtraildata_cloudtraildataservice::EmulatedService;
use smithy_server_runtime::{Refusal, Service, Violation, ViolationKind};

/// The sentence `InvalidChannelARN` carries, as the model documents the shape
/// (`smithy_query(query="shape", shape="InvalidChannelARN")`).
const INVALID_CHANNEL_ARN: &str = "The specified channel ARN is not a valid channel ARN.";

/// The sentence `ChannelNotFound` carries: the channel the request asked about, then the
/// fact the model documents for the shape ("The channel could not be found.").
pub fn channel_not_found(reference: &str) -> String {
    format!("The channel {reference} could not be found.")
}

/// The sentence `DuplicatedAuditEventId` carries, from the same place.
const DUPLICATED_AUDIT_EVENT_ID: &str =
    "Two or more entries in the request have the same event ID.";

/// The sentence `ChannelInsufficientPermission` carries for the fault the model documents
/// the shape for (`smithy_query(query="shape",
/// shape="ChannelInsufficientPermission")`) — a channel this service RESOLVED whose
/// registered owner is another account. A channel ARN NAMING another account never reaches
/// that fault, so this suite reads the sentence only to assert such an answer does not
/// state it.
pub const CHANNEL_NOT_OWNED: &str =
    "The caller's account ID must be the same as the channel owner's account ID.";

/// A JSON audit event that passes per-event validation, so nothing but the channel
/// reference decides these calls: the one payload carrying the content CloudTrail's open
/// audit event schema requires, from the suite that owns this crate's test client.
const GOOD_EVENT: &str = crate::put_audit_events::AUDIT_EVENT;

/// The prose member of a refusal: the modelled error shapes of this service spell it
/// `message`, and the authorization layer's `AccessDeniedException` — which is not one of
/// this service's shapes — spells it `Message`.
pub fn message_of(reply: &Reply) -> String {
    for member in ["message", "Message"] {
        if let Some(text) = reply.body.get(member).and_then(serde_json::Value::as_str) {
            return text.to_string();
        }
    }
    String::new()
}

/// One refusal to assert.
struct Case {
    name: &'static str,
    channel: String,
    events: Vec<(&'static str, &'static str)>,
    status: u16,
    code: &'static str,
    /// What AWS words for this refusal, with whatever slots that wording has filled from
    /// THIS request.
    message: String,
    /// Whether that wording has no slot at all: the sentence the model documents for the
    /// shape, which must be stated verbatim with nothing from the request in it.
    fixed_sentence: bool,
}

/// A refusal states what AWS words for its class: the sentence the model documents, with
/// nothing from the request interpolated where that wording has no slot for one, and the
/// channel the request named where it does. The emulator never appends the offending
/// value to a sentence that has no room for it.
#[tokio::test]
async fn a_documented_refusal_states_its_sentence_and_echoes_no_request_value() {
    let harness = Harness::new();
    let registered = channel_arn("9a0b1c2d-3e4f-5061-7283-94a5b6c7d8e9");
    harness.register(Channel::from_arn(&registered, "Custom").expect("a channel ARN"));

    let unheld = channel_arn("0b1c2d3e-4f50-6172-8394-a5b6c7d8e9fa");
    let other_region = engine::emulator_arn(
        "cloudtrail",
        "eu-west-3",
        "channel/9a0b1c2d-3e4f-5061-7283-94a5b6c7d8e9",
    );

    let cases: Vec<Case> = vec![
        Case {
            name: "an arn: value that is not a channel ARN at all",
            channel: "arn:aws:cloudtrail:us-east-1:000000000000:not-a-channel-resource"
                .to_string(),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "InvalidChannelARN",
            message: INVALID_CHANNEL_ARN.to_string(),
            fixed_sentence: true,
        },
        Case {
            name: "another service's ARN",
            channel: "arn:aws:s3:::a-bucket-name".to_string(),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "InvalidChannelARN",
            message: INVALID_CHANNEL_ARN.to_string(),
            fixed_sentence: true,
        },
        Case {
            name: "a channel ARN whose channel id is empty",
            channel: engine::emulator_arn("cloudtrail", REGION, "channel/"),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "InvalidChannelARN",
            message: INVALID_CHANNEL_ARN.to_string(),
            fixed_sentence: true,
        },
        Case {
            name: "a value outside the member's modelled pattern",
            channel: "channel-reference-that-is-no-arn".to_string(),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "InvalidChannelARN",
            message: INVALID_CHANNEL_ARN.to_string(),
            fixed_sentence: true,
        },
        Case {
            name: "a well-formed channel ARN this emulator does not hold",
            channel: unheld.clone(),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "ChannelNotFound",
            message: channel_not_found(&unheld),
            fixed_sentence: false,
        },
        Case {
            name: "a channel ARN in a region this emulator holds no channel in",
            channel: other_region.clone(),
            events: vec![("evt-1", GOOD_EVENT)],
            status: 400,
            code: "ChannelNotFound",
            message: channel_not_found(&other_region),
            fixed_sentence: false,
        },
        Case {
            name: "two entries of a batch sharing one event id",
            channel: registered.clone(),
            events: vec![
                ("repeated-event-id", GOOD_EVENT),
                ("repeated-event-id", GOOD_EVENT),
            ],
            status: 400,
            code: "DuplicatedAuditEventId",
            message: DUPLICATED_AUDIT_EVENT_ID.to_string(),
            fixed_sentence: true,
        },
        Case {
            name: "a longer batch repeating its first event id last",
            channel: registered.clone(),
            events: vec![
                ("first-event", GOOD_EVENT),
                ("second-event", GOOD_EVENT),
                ("first-event", GOOD_EVENT),
            ],
            status: 400,
            code: "DuplicatedAuditEventId",
            message: DUPLICATED_AUDIT_EVENT_ID.to_string(),
            fixed_sentence: true,
        },
    ];

    for case in &cases {
        let events: Vec<_> = case
            .events
            .iter()
            .map(|(id, data)| ev(*id, *data))
            .collect();
        let reply = harness.put(&case.channel, None, &events).await;
        let name = case.name;
        assert_eq!(
            reply.status, case.status,
            "case {name:?}: expected HTTP {}, got {} with body {}",
            case.status, reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            case.code,
            "case {name:?}: expected error code {:?}, got body {}",
            case.code,
            reply.body
        );
        let stated = message_of(&reply);
        assert_eq!(
            stated, case.message,
            "case {name:?}: expected the message AWS words for this refusal ({:?}), got \
             {stated:?}",
            case.message
        );
        if case.fixed_sentence {
            // The point of a held-constant sentence: no value the caller sent reaches
            // it, neither the channel reference nor an event id.
            assert!(
                !stated.contains(&case.channel),
                "case {name:?}: the message must not echo the channel reference, got \
                 {stated:?}"
            );
            for (id, _) in &case.events {
                assert!(
                    !stated.contains(id),
                    "case {name:?}: the message must not echo the event id {id:?}, got \
                     {stated:?}"
                );
            }
        }
    }

    assert_eq!(
        harness.ingest_log(&registered).len(),
        0,
        "every call above was refused, so the registered channel must hold nothing: got \
         {:?}",
        harness.ingest_log(&registered)
    );
}

/// A channel reference the member's modelled `@pattern ^arn:.*$` rejects is refused by
/// the service under its own `InvalidChannelARN` — never under an error code this
/// service's model does not declare. Spans the forms such a value takes: a word, a
/// mis-cased ARN prefix, a bare channel id, a URL, an empty value and an oversized one.
#[tokio::test]
async fn a_channel_reference_outside_the_modelled_pattern_is_the_services_own_refusal() {
    let harness = Harness::new();
    let long = "c".repeat(400);

    // (case name, the channelArn value)
    let rows: Vec<(&str, String)> = vec![
        ("a bare word", "probe-value".to_string()),
        (
            "an upper-case ARN prefix",
            "ARN:aws:cloudtrail:us-east-1:000000000000:channel/abc".to_string(),
        ),
        ("the prefix without its colon", "arn".to_string()),
        (
            "a bare channel id (the ARN suffix the doc also names)",
            "1a2b3c4d-5e6f-7081-92a3-b4c5d6e7f809".to_string(),
        ),
        (
            "a URL",
            "https://cloudtrail.us-east-1.amazonaws.com/channel".to_string(),
        ),
        ("an empty value", String::new()),
        ("a value far longer than any ARN", long),
    ];

    for (case, value) in &rows {
        let reply = harness.put(value, None, &[ev("evt-1", GOOD_EVENT)]).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.error_code(),
            "InvalidChannelARN",
            "case {case:?}: a channel reference this service cannot read is its own \
             modelled refusal, got body {}",
            reply.body
        );
        let stated = message_of(&reply);
        assert_eq!(
            stated, INVALID_CHANNEL_ARN,
            "case {case:?}: expected the documented sentence {INVALID_CHANNEL_ARN:?}, \
             got {stated:?}"
        );
    }
}

/// One channel of another account, named by a request this service must refuse.
struct ForeignChannel {
    case: &'static str,
    /// The account the ARN's own account segment names.
    account: &'static str,
    region: &'static str,
    channel_id: &'static str,
    /// Whether a channel is registered under that ARN before the call.
    registered: bool,
    external_id: Option<&'static str>,
}

/// A channel ARN naming an account that is not the caller's is refused by the authorization
/// layer in front of this service — HTTP 403 `AccessDeniedException`, naming the action
/// asked for and the resource it was asked on — and never by the service under one of its
/// own modelled shapes: a resource of another account is reachable from no document of this
/// one, and whether such a channel exists here is not this caller's to observe.
///
/// The rows span what could make the service answer instead: which foreign account the ARN
/// names (one far from the caller's, one differing by a single digit), the Region it names,
/// whether a channel is registered under that very ARN, and whether the request also carries
/// an `externalId` a resolved channel's resource policy would be held against. The caller's
/// own account is the control. The identity-policy grants the rule holds under, and the
/// gate's exact sentence, are tabled in `identity_authorization.rs`, which owns that
/// wording; this suite asserts only that the answer is not one of this service's modelled
/// refusals.
#[tokio::test]
async fn a_channel_arn_of_another_account_is_not_one_of_the_services_modelled_refusals() {
    let harness = Harness::new();

    let rows: Vec<ForeignChannel> = vec![
        ForeignChannel {
            case: "another account, nothing registered",
            account: "111122223333",
            region: REGION,
            channel_id: "11111111-2222-3333-4444-555555555555",
            registered: false,
            external_id: None,
        },
        ForeignChannel {
            case: "another account, a channel registered under that ARN",
            account: "111122223333",
            region: REGION,
            channel_id: "22222222-3333-4444-5555-666666666666",
            registered: true,
            external_id: None,
        },
        ForeignChannel {
            case: "another account in another region",
            account: "444455556666",
            region: "ap-southeast-2",
            channel_id: "33333333-4444-5555-6666-777777777777",
            registered: false,
            external_id: None,
        },
        ForeignChannel {
            case: "an account whose id differs from the caller's by one digit",
            account: "000000000001",
            region: REGION,
            channel_id: "44444444-5555-6666-7777-888888888888",
            registered: false,
            external_id: None,
        },
        ForeignChannel {
            case: "another account, the request carrying an external id",
            account: "111122223333",
            region: REGION,
            channel_id: "55555555-6666-7777-8888-99999999999a",
            registered: true,
            external_id: Some("a-passphrase"),
        },
    ];

    for row in &rows {
        let case = row.case;
        let arn = format!(
            "arn:aws:cloudtrail:{}:{}:channel/{}",
            row.region, row.account, row.channel_id
        );
        if row.registered {
            harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));
        }
        let reply = harness
            .put(&arn, row.external_id, &[ev("evt-1", GOOD_EVENT)])
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected the authorization denial, got {} with body {}",
            reply.status,
            reply.body
        );
        let stated = message_of(&reply);
        // The denial names the action asked for and the resource it was asked on.
        for named in ["cloudtrail-data:PutAuditEvents", arn.as_str()] {
            assert!(
                stated.contains(named),
                "case {case:?}: the denial must name {named:?}, got {stated:?}"
            );
        }
        // And states neither of the verdicts the SERVICE states about a channel it
        // resolved, neither of which this caller may observe.
        for withheld in ["could not be found", CHANNEL_NOT_OWNED] {
            assert!(
                !stated.contains(withheld),
                "case {case:?}: the denial must not state {withheld:?}, got {stated:?}"
            );
        }
        // The modelled shapes of this service spell their prose member `message`; the
        // authorization layer's `AccessDeniedException` — which is not one of them — spells
        // it `Message`, so the member's spelling is part of the answer not being a modelled
        // refusal.
        assert!(
            reply.body.get("message").is_none(),
            "case {case:?}: the denial is not one of this service's shapes, got body {}",
            reply.body
        );
        assert!(
            reply.body.get("successful").is_none() && reply.body.get("failed").is_none(),
            "case {case:?}: a denied call reports no per-event outcome, got {}",
            reply.body
        );
        assert!(
            harness.ingest_log(&arn).is_empty(),
            "case {case:?}: a refused call must persist nothing, got {:?}",
            harness.ingest_log(&arn)
        );
    }

    // The control: the SAME call in the caller's own account reaches the registry, which
    // does report that it holds no such channel — so the refusal above is keyed on the
    // account the ARN names.
    let own = channel_arn("55555555-6666-7777-8888-999999999999");
    let reply = harness.put(&own, None, &[ev("evt-1", GOOD_EVENT)]).await;
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "ChannelNotFound".to_string()),
        "case \"the caller's own account\": the refusal is keyed on the account the ARN \
         names, got {} with body {}",
        reply.status,
        reply.body
    );

    // And a channel the caller's account DOES own, registered here, is served: the
    // ownership refusal covers only an account that is not the caller's.
    let held = channel_arn("66666666-7777-8888-9999-aaaaaaaaaaaa");
    harness.register(Channel::from_arn(&held, "Custom").expect("a channel ARN"));
    let reply = harness.put(&held, None, &[ev("evt-1", GOOD_EVENT)]).await;
    assert_eq!(
        reply.status, 200,
        "case \"a channel the caller's account owns\": expected HTTP 200, got {} with \
         body {}",
        reply.status, reply.body
    );
}

/// The code the framework's own default names a constraint refusal with on this service's
/// JSON protocol, which is what a pre-handler refusal about anything BUT a channel
/// reference is answered under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// What one call of the wrapper path answered with.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WireAnswer {
    status: u16,
    code: String,
    message: String,
}

/// One row of the refusal seam's table: the refusal it is handed, and the answer it has
/// to take for it.
struct SeamRow {
    case: &'static str,
    refusal: Refusal,
    /// The code and the sentence the seam must answer with, or `None` when stating this
    /// refusal is not its decision to take.
    answer: Option<(String, String)>,
}

/// One violation as the framework's validating walk hands it to a refusal renderer: the
/// member it was found at, what the value failed, and the value it held.
fn violation(path: &str, kind: ViolationKind, value: &str) -> Violation {
    Violation {
        path: path.to_string(),
        kind,
        value: Some(value.to_string()),
        sensitive: false,
    }
}

/// A pre-handler refusal of this service can be stated on either of two paths — the
/// wrapper that serves the operation (which re-reads the request) and the service's own
/// refusal seam (which is handed the violations alone) — and both take the SAME decision
/// about a channel reference: a violation set carrying a `ChannelArn` `@pattern` fault is
/// answered under this service's own `InvalidChannelARN` with the sentence its model
/// documents, and a set carrying none is left to the constraint envelope.
///
/// Driven through the operation on one path and through the seam on the other, over a
/// table whose rows differ along what ELSE the violation set carries and in which order,
/// so a decision taken in only one of the two places shows up as the two paths answering
/// one fault differently.
#[tokio::test]
async fn one_decision_answers_a_channel_reference_fault_on_both_refusal_paths() {
    let harness = Harness::new();
    let registered = channel_arn("3c4d5e6f-7081-4293-a4b5-c6d7e8f9a0b1");
    harness.register(Channel::from_arn(&registered, "Custom").expect("a channel ARN"));

    // Path one: the wrapper that serves this operation. (case, channelArn, externalId,
    // the batch) — every row carries a reference outside `ChannelArn`'s expression, and
    // the rows differ along what else the same request broke.
    let through_the_operation: Vec<(&str, &str, Option<&str>, Vec<Ev>)> = vec![
        (
            "a reference outside the expression, nothing else wrong",
            "probe-value",
            None,
            vec![ev("evt-1", GOOD_EVENT)],
        ),
        (
            "and a batch under the member's length minimum",
            "not-an-arn",
            None,
            Vec::new(),
        ),
        (
            // `ExternalId` is `len 2..1224`
            // (`smithy_query(query="shape", shape="ExternalId")`).
            "and an external id under its length minimum",
            "channel-reference-that-is-no-arn",
            Some("x"),
            vec![ev("evt-1", GOOD_EVENT)],
        ),
        (
            // `ExternalId`'s own expression is `^[\w+=,.@:\/-]*$`, from the same shape.
            "and an external id outside its own expression",
            "",
            Some("bad~id"),
            vec![ev("evt-1", GOOD_EVENT)],
        ),
        (
            // `AuditEvent$id` is `pattern ^[-_A-Za-z0-9]+$`
            // (`smithy_query(query="shape", shape="AuditEvent")`).
            "and an event id outside its own expression",
            "3c4d5e6f-7081-4293-a4b5-c6d7e8f9a0b1",
            None,
            vec![ev("bad id!", GOOD_EVENT)],
        ),
        (
            // `AuditEvents` is `len 1..100`, from the same model.
            "and a batch past the member's length maximum",
            "https://cloudtrail.us-east-1.amazonaws.com/channel",
            None,
            (0..101)
                .map(|i| ev(format!("evt-{i}"), GOOD_EVENT))
                .collect(),
        ),
    ];

    let mut on_the_wire: Vec<(&str, WireAnswer)> = Vec::new();
    for (case, channel, external_id, events) in &through_the_operation {
        let reply = harness.put(channel, *external_id, events).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "InvalidChannelARN"),
            "case {case:?}: a channel reference fault is answered under this service's \
             own error, got {} with body {}",
            reply.status,
            reply.body
        );
        let stated = message_of(&reply);
        assert_eq!(
            stated, INVALID_CHANNEL_ARN,
            "case {case:?}: expected the documented sentence {INVALID_CHANNEL_ARN:?}, \
             got {stated:?}"
        );
        on_the_wire.push((
            case,
            WireAnswer {
                status: reply.status,
                code: reply.error_code(),
                message: stated,
            },
        ));
    }

    // Every row carried the SAME answer: the decision does not depend on what else the
    // request broke, so the rows are compared to one another and not only to the
    // expectation each was asserted against.
    let (first_case, first_answer) = on_the_wire
        .first()
        .cloned()
        .expect("the wrapper path answered at least one row");
    for (case, answered) in &on_the_wire[1..] {
        assert_eq!(
            *answered, first_answer,
            "case {case:?}: expected the answer case {first_case:?} took \
             ({first_answer:?}), got {answered:?}"
        );
    }

    // The same wrapper, on requests whose only faults are elsewhere: the decision is
    // keyed to the expression a channel reference is modelled with, not to any
    // `@pattern` fault, so these are the constraint envelope instead.
    let elsewhere: Vec<(&str, Option<&str>, Vec<Ev>)> = vec![
        ("an external id outside its own expression", Some("bad~id"), vec![ev("evt-1", GOOD_EVENT)]),
        ("an event id outside its own expression", None, vec![ev("bad id!", GOOD_EVENT)]),
        ("a batch under the member's length minimum", None, Vec::new()),
    ];
    for (case, external_id, events) in &elsewhere {
        let reply = harness.put(&registered, *external_id, events).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: a request with no channel reference fault is the constraint \
             envelope, got {} with body {}",
            reply.status,
            reply.body
        );
    }

    // Path two: the service's own refusal seam, which answers a refusal that reaches it
    // without passing the wrapper. It is handed the violations alone, so it is driven
    // with violation sets built the way the validating walk builds them.
    let channel_fault = violation(
        "channelArn",
        ViolationKind::Pattern(CHANNEL_ARN_PATTERN.to_string()),
        "probe-value",
    );
    let short_batch = violation("auditEvents", ViolationKind::MinLength(1), "0 items");
    let long_batch = violation("auditEvents", ViolationKind::MaxLength(100), "101 items");
    let external_id_fault = violation(
        "externalId",
        ViolationKind::Pattern(r"^[\w+=,.@:\/-]*$".to_string()),
        "bad~id",
    );
    let absent_reference = Violation {
        path: "channelArn".to_string(),
        kind: ViolationKind::MissingRequiredMember,
        value: None,
        sensitive: false,
    };

    // The seam's answer must be the answer the wire carried above, so take it from there
    // rather than restating it.
    let on_the_wire_answer = Some((first_answer.code, first_answer.message));
    let through_the_seam: Vec<SeamRow> = vec![
        SeamRow {
            case: "the channel reference fault alone",
            refusal: Refusal::Invalid(vec![channel_fault.clone()]),
            answer: on_the_wire_answer.clone(),
        },
        SeamRow {
            case: "another fault listed before it",
            refusal: Refusal::Invalid(vec![short_batch.clone(), channel_fault.clone()]),
            answer: on_the_wire_answer.clone(),
        },
        SeamRow {
            case: "another fault listed after it",
            refusal: Refusal::Invalid(vec![channel_fault.clone(), external_id_fault.clone()]),
            answer: on_the_wire_answer.clone(),
        },
        SeamRow {
            case: "several other faults around it",
            refusal: Refusal::Invalid(vec![
                long_batch.clone(),
                channel_fault,
                external_id_fault.clone(),
            ]),
            answer: on_the_wire_answer,
        },
        SeamRow {
            case: "another member's expression fault only",
            refusal: Refusal::Invalid(vec![external_id_fault]),
            answer: None,
        },
        SeamRow {
            case: "a length fault only",
            refusal: Refusal::Invalid(vec![short_batch, long_batch]),
            answer: None,
        },
        SeamRow {
            case: "the same member absent rather than outside its expression",
            refusal: Refusal::Invalid(vec![absent_reference]),
            answer: None,
        },
        SeamRow {
            case: "no violations at all",
            refusal: Refusal::Invalid(Vec::new()),
            answer: None,
        },
        SeamRow {
            case: "a caller the request authentication refused",
            refusal: Refusal::Unauthenticated,
            answer: None,
        },
    ];

    let service = EmulatedService::new(Arc::clone(harness.engine()));
    for row in &through_the_seam {
        let answered = service.override_refusal(&row.refusal);
        let stated = answered
            .as_ref()
            .map(|refused| (refused.code.clone(), refused.message.clone()));
        let case = row.case;
        assert_eq!(
            stated, row.answer,
            "case {case:?}: the seam must take the same decision the wrapper takes, got \
             {answered:?}"
        );
    }
}

/// The error codes this operation's model declares, which are the only codes a fault it
/// models may reach a caller under: the shapes bound to the operation
/// (`smithy_query(query="operation", operation="PutAuditEvents")` — its `errors` are
/// `ChannelInsufficientPermission`, `ChannelNotFound`, `ChannelUnsupportedSchema`,
/// `DuplicatedAuditEventId`, `InvalidChannelARN` and `UnsupportedOperationException`, and
/// the same six are this service's `common_errors`). A generated client has a handler for
/// these and for nothing else.
const MODELLED_ERROR_CODES: &[&str] = &[
    "ChannelInsufficientPermission",
    "ChannelNotFound",
    "ChannelUnsupportedSchema",
    "DuplicatedAuditEventId",
    "InvalidChannelARN",
    "UnsupportedOperationException",
];

/// The status every one of those shapes is modelled with (`httpError` 400 on each, from
/// the same query), so a fault the model declares is answered with 400 whichever shape it
/// is.
const MODELLED_ERROR_STATUS: u16 = 400;

/// One fault the model declares a shape for.
struct ModelledFault {
    case: &'static str,
    /// The channel reference the request carries.
    channel: String,
    /// A channel to register before the call, with the external id its resource policy
    /// requires when it has one.
    register: Option<(String, Option<&'static str>)>,
    external_id: Option<&'static str>,
    events: Vec<Ev>,
    code: &'static str,
}

/// A fault this operation's model declares an error shape for is answered under THAT
/// shape — its own code and the HTTP 400 the model gives it — never under a code the model
/// does not declare, and the answer carries the shape's `message` member.
/// The rows span the fault CLASSES the model declares a shape for, and the spellings each
/// class arrives in: a reference the member's expression rejects and one that passes it
/// but names no channel, a channel this emulator does not hold, a channel whose resource
/// policy requires an external id the request does not carry, a batch repeating an event
/// id and an event declaring no schema. One fault class per row, so a class answered under
/// a code the model does not declare — or under the wrong status — fails on its own row.
///
/// A channel ARN naming another ACCOUNT is NOT one of these rows: it is refused by the
/// authorization layer in front of this service, under a shape this model does not declare
/// (the table for it is
/// `a_channel_arn_of_another_account_is_not_one_of_the_services_modelled_refusals`). The
/// ownership fault the model documents `ChannelInsufficientPermission` for — a channel this
/// service RESOLVED whose registration another account holds — cannot be driven over the
/// wire, because the only reference that carries no account of its own is a bare channel id
/// and `channelArn`'s modelled `@pattern ^arn:.*$` refuses one at the boundary, answered as
/// `InvalidChannelARN` (the first row below); the `externalId` row covers the shape itself.
#[tokio::test]
async fn a_fault_the_model_declares_is_answered_under_the_shape_it_declares() {
    let harness = Harness::new();

    let held = channel_arn("7d8e9f01-1223-4344-8556-677889900aab");
    let guarded = channel_arn("8e9f0112-2334-4455-8667-78899a00bbcc");
    // An `eventData` payload that declares no audit event schema: the base payload with
    // its `version` member removed.
    let no_schema = crate::put_audit_events::audit_event_with(serde_json::json!({
        "version": serde_json::Value::Null
    }));

    let rows: Vec<ModelledFault> = vec![
        ModelledFault {
            case: "a reference outside the member's modelled expression",
            channel: "no-arn-at-all".to_string(),
            register: None,
            external_id: None,
            events: vec![ev("evt-1", GOOD_EVENT)],
            code: "InvalidChannelARN",
        },
        ModelledFault {
            case: "an arn: value that names no channel",
            channel: "arn:aws:s3:::a-bucket-name".to_string(),
            register: None,
            external_id: None,
            events: vec![ev("evt-1", GOOD_EVENT)],
            code: "InvalidChannelARN",
        },
        ModelledFault {
            case: "a channel ARN this emulator does not hold",
            channel: channel_arn("1223344a-5566-4778-8899-aabbccddeeff"),
            register: None,
            external_id: None,
            events: vec![ev("evt-1", GOOD_EVENT)],
            code: "ChannelNotFound",
        },
        ModelledFault {
            case: "a channel whose policy requires an external id the request omits",
            channel: guarded.clone(),
            register: Some((guarded.clone(), Some("a-passphrase"))),
            external_id: None,
            events: vec![ev("evt-1", GOOD_EVENT)],
            code: "ChannelInsufficientPermission",
        },
        ModelledFault {
            case: "a batch repeating an event id",
            channel: held.clone(),
            register: Some((held.clone(), None)),
            external_id: None,
            events: vec![ev("evt-1", GOOD_EVENT), ev("evt-1", GOOD_EVENT)],
            code: "DuplicatedAuditEventId",
        },
        ModelledFault {
            case: "an event whose payload declares no audit event schema",
            channel: held.clone(),
            register: Some((held.clone(), None)),
            external_id: None,
            events: vec![ev("evt-1", no_schema.as_str())],
            code: "ChannelUnsupportedSchema",
        },
    ];

    for row in &rows {
        let case = row.case;
        if let Some((arn, external_id)) = &row.register {
            let channel = Channel::from_arn(arn, "Custom").expect("a channel ARN");
            harness.register(match external_id {
                Some(required) => channel.requiring_external_id(*required),
                None => channel,
            });
        }
        let reply = harness.put(&row.channel, row.external_id, &row.events).await;
        assert!(
            MODELLED_ERROR_CODES.contains(&reply.error_code().as_str()),
            "case {case:?}: a fault this model declares must be answered under one of \
             {MODELLED_ERROR_CODES:?}, got body {}",
            reply.body
        );
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (MODELLED_ERROR_STATUS, row.code),
            "case {case:?}: expected the modelled ({MODELLED_ERROR_STATUS}, {:?}), got {} \
             with body {}",
            row.code,
            reply.status,
            reply.body
        );
        // The modelled shapes spell their prose member `message`; the layer that answers
        // an unmodelled refusal spells it `Message`, so the member's own spelling is part
        // of the answer being the modelled shape.
        let stated = reply
            .body
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        assert!(
            !stated.is_empty(),
            "case {case:?}: the modelled shape states its sentence in `message`, got body \
             {}",
            reply.body
        );
    }
}
