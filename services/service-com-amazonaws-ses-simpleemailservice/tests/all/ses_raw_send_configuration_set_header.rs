// SPDX-License-Identifier: CC0-1.0

//! The configuration set a RAW send is made through, end to end over the awsQuery
//! wire.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch`, so each call is a
//! real awsQuery request: form-urlencoded body in, XML out, one shared engine behind
//! all of them.
//!
//! The rule these cases pin: **a send whose message is a MIME document the caller
//! composed itself takes its configuration set from the request's
//! `ConfigurationSetName` when the request names one and otherwise from the
//! document's own `X-SES-CONFIGURATION-SET` header, and the set-level gates — the set
//! has to exist, and its sending has to be enabled — are run on the name that
//! resolution yields, ahead of the sending-identity gate.** The resolved name is also
//! the set the accepted message is logged under.
//!
//! A raw message states its configuration set the way it states the
//! sending-authorization ARNs: in the request, or in an X-header of the document, with
//! the request's parameter winning when both are there (`SendRawEmailRequest$FromArn`:
//! "If you use both the FromArn parameter and the corresponding X-header, Amazon SES
//! uses the value of the FromArn parameter"). The refusals are the ones the model
//! declares for this operation — `ConfigurationSetDoesNotExistException` and
//! `ConfigurationSetSendingPausedException`, both HTTP 400
//! (`smithy_query(query="operation",operation="SendRawEmail")`).
//!
//! The rows span what the rule generalises over: where the set is named (the request,
//! the document, both, neither), the state of the named set (never created, created
//! and enabled, created and paused, created and then deleted), the spelling of the
//! header's name (a header block's field names are case-insensitive) and of its value
//! (surrounded by the spaces a header value may be written with, empty, blank), and
//! the forms a configuration-set name itself takes.

use crate::harness::{
    call, element, emulator_and_engine, field, grant_production_access, settle_verifications,
    xml_text, Field,
};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The header line a raw message names its configuration set on.
const CONFIGURATION_SET_HEADER: &str = "X-SES-CONFIGURATION-SET";

/// The sender every message here is from, verified in the account these cases run
/// against (except the one case that is about an unverified one).
const SENDER: &str = "sender@example.com";

/// The single recipient every message here is addressed to.
const RECIPIENT: &str = "reader@example.net";

/// A set the account holds with its sending enabled.
const ENABLED_SET: &str = "enabled-set";

/// A set the account holds with its sending paused.
const PAUSED_SET: &str = "paused-set";

/// A set the account created and then deleted, so it holds it no longer.
const DELETED_SET: &str = "deleted-set";

/// A name the account never created a set under.
const UNKNOWN_SET: &str = "never-created-set";

/// A raw RFC 5322 message from [`SENDER`] to [`RECIPIENT`], carrying `extra` header
/// lines after its own: the header block, the blank line SES requires between header
/// and body, and a body.
fn document(extra: &[(&str, &str)]) -> String {
    let mut raw = String::new();
    for (name, value) in [
        ("From", SENDER),
        ("To", RECIPIENT),
        ("Subject", "a raw message"),
    ]
    .iter()
    .chain(extra.iter())
    {
        raw.push_str(name);
        raw.push_str(": ");
        raw.push_str(value);
        raw.push_str("\r\n");
    }
    raw.push_str("\r\nbody text\r\n");
    raw
}

/// What the service answered one send with: the status, the refusal code and the
/// refusal message (the last two empty on an accepted send), and the id an accepted
/// send was answered with.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    status: u16,
    code: String,
    message: String,
    message_id: String,
}

/// `SendRawEmail` carrying `raw` as its `RawMessage`, and `ConfigurationSetName` when
/// the case names one.
///
/// `RawMessage$Data` is a blob, so the awsQuery wire carries it base64-encoded.
async fn send_raw(router: &MultiServiceRouter, raw: &str, member: Option<&str>) -> Answer {
    let mut params: Vec<Field> = vec![field(
        "RawMessage.Data",
        ::aws_smithy_types::base64::encode(raw),
    )];
    if let Some(name) = member {
        params.push(field("ConfigurationSetName", name));
    }
    let (status, body) = call(router, "SendRawEmail", &params).await;
    Answer {
        status,
        code: element(&body, "Code").unwrap_or_default(),
        message: element(&body, "Message")
            .map(|message| xml_text(&message))
            .unwrap_or_default(),
        message_id: element(&body, "MessageId").unwrap_or_default(),
    }
}

/// One call that must succeed, as its XML body.
async fn ok(router: &MultiServiceRouter, action: &str, params: &[Field]) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {action}: expected 200, got {status} with {body}"
    );
    body
}

/// `CreateConfigurationSet`.
async fn create_set(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateConfigurationSet",
        &[field("ConfigurationSet.Name", name)],
    )
    .await;
}

/// `UpdateConfigurationSetSendingEnabled`.
async fn set_sending_enabled(router: &MultiServiceRouter, name: &str, enabled: bool) {
    ok(
        router,
        "UpdateConfigurationSetSendingEnabled",
        &[
            field("ConfigurationSetName", name),
            field("Enabled", enabled.to_string()),
        ],
    )
    .await;
}

/// `DeleteConfigurationSet`.
async fn delete_set(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "DeleteConfigurationSet",
        &[field("ConfigurationSetName", name)],
    )
    .await;
}

/// The send log, as `(how many messages it holds, the set the newest was logged
/// under)`: what an accepted send WROTE, read from the store the handler wrote it to.
fn send_log(engine: &Arc<engine::InMemoryEngine>) -> (usize, Option<String>) {
    let state = service_com_amazonaws_ses_simpleemailservice::state::service_state(&**engine)
        .expect("this service has a store on the engine it is mounted on");
    let store = state.lock();
    (
        store.sent_messages.len(),
        store
            .sent_messages
            .last()
            .and_then(|message| message.configuration_set.clone()),
    )
}

/// An account with [`SENDER`] verified for sending, production access, and the three
/// sets the rows name: one enabled, one paused, one deleted again.
async fn account_with_sets() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = emulator_and_engine();
    ok(
        &router,
        "VerifyEmailIdentity",
        &[field("EmailAddress", SENDER)],
    )
    .await;
    // The request only ASKS for the address's verification; these rows are about the
    // configuration set a send resolves, so the store is settled past the span the
    // clock owes the record rather than slept through. Production access for the same
    // reason: a SANDBOX account's sends are weighed on their recipients too, which is
    // `ses_sandbox_destination_gate.rs`'s rule rather than this one.
    settle_verifications(&engine);
    grant_production_access(&engine);
    for name in [ENABLED_SET, PAUSED_SET, DELETED_SET] {
        create_set(&router, name).await;
    }
    set_sending_enabled(&router, PAUSED_SET, false).await;
    delete_set(&router, DELETED_SET).await;
    (router, engine)
}

/// What a row expects of its send.
#[derive(Debug)]
enum Expected<'a> {
    /// The send is accepted and logged under this set (`None`: under no set at all).
    Accepted(Option<&'a str>),
    /// The send is refused with `ConfigurationSetDoesNotExist`, naming this set.
    Missing(&'a str),
    /// The send is refused with `ConfigurationSetSendingPausedException`, naming this
    /// set.
    Paused(&'a str),
}

/// The refusal a set whose sending is paused is reported with: fixed text, then the
/// set's name, bare.
fn paused_message(name: &str) -> String {
    format!("Sending is paused for configuration set {name}")
}

/// The refusal a set the account does not hold is reported with.
fn missing_message(name: &str) -> String {
    format!("Configuration set <{name}> does not exist.")
}

/// Drive one row: send the message, then assert the answer and what the log holds.
async fn assert_row(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    raw: &str,
    member: Option<&str>,
    expected: &Expected<'_>,
) {
    let (logged_before, _) = send_log(engine);
    let answer = send_raw(router, raw, member).await;
    match expected {
        Expected::Accepted(through) => {
            assert_eq!(
                (answer.status, answer.code.as_str()),
                (200, ""),
                "case {case:?}: expected the send to be accepted, got {answer:?}"
            );
            assert!(
                !answer.message_id.is_empty(),
                "case {case:?}: an accepted send is answered with a MessageId, got {answer:?}"
            );
            let (logged_after, logged_set) = send_log(engine);
            assert_eq!(
                logged_after,
                logged_before + 1,
                "case {case:?}: an accepted send is logged once, got {logged_after} entries \
                 after {logged_before}"
            );
            assert_eq!(
                logged_set.as_deref(),
                *through,
                "case {case:?}: expected the message logged under {through:?}, got {logged_set:?}"
            );
        }
        Expected::Missing(name) => {
            assert_eq!(
                (
                    answer.status,
                    answer.code.as_str(),
                    answer.message.as_str()
                ),
                (
                    400,
                    "ConfigurationSetDoesNotExist",
                    missing_message(name).as_str()
                ),
                "case {case:?}: expected the unknown-set refusal naming {name:?}, got {answer:?}"
            );
            let (logged_after, _) = send_log(engine);
            assert_eq!(
                logged_after, logged_before,
                "case {case:?}: a refused send logs nothing, got {logged_after} entries after \
                 {logged_before}"
            );
        }
        Expected::Paused(name) => {
            assert_eq!(
                (
                    answer.status,
                    answer.code.as_str(),
                    answer.message.as_str()
                ),
                (
                    400,
                    "ConfigurationSetSendingPausedException",
                    paused_message(name).as_str()
                ),
                "case {case:?}: expected the paused-set refusal naming {name:?}, got {answer:?}"
            );
            let (logged_after, _) = send_log(engine);
            assert_eq!(
                logged_after, logged_before,
                "case {case:?}: a refused send logs nothing, got {logged_after} entries after \
                 {logged_before}"
            );
        }
    }
}

#[tokio::test]
async fn the_set_a_raw_send_resolves_is_the_member_or_the_documents_own_header() {
    /// One row: where the set is named, and what the send must answer.
    struct Case {
        case: &'static str,
        /// The request's `ConfigurationSetName`, when it carries one.
        member: Option<&'static str>,
        /// The header line the document carries, as `(name, value)`.
        header: Option<(&'static str, &'static str)>,
        expected: Expected<'static>,
    }

    let rows = [
        Case {
            case: "neither the request nor the document names a set",
            member: None,
            header: None,
            expected: Expected::Accepted(None),
        },
        Case {
            case: "the request names an enabled set",
            member: Some(ENABLED_SET),
            header: None,
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names an enabled set",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names an enabled set, the field name in lower case",
            member: None,
            header: Some(("x-ses-configuration-set", ENABLED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names a paused set, the field name in mixed case",
            member: None,
            header: Some(("X-Ses-Configuration-Set", PAUSED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "only the document names an enabled set, written with spaces around it",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "   enabled-set   ")),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "only the document names a set the account never created",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, UNKNOWN_SET)),
            expected: Expected::Missing(UNKNOWN_SET),
        },
        Case {
            case: "only the document names a set whose sending is paused",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, PAUSED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "only the document names a set the account has deleted",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, DELETED_SET)),
            expected: Expected::Missing(DELETED_SET),
        },
        Case {
            case: "the request's enabled set wins over the document's paused one",
            member: Some(ENABLED_SET),
            header: Some((CONFIGURATION_SET_HEADER, PAUSED_SET)),
            expected: Expected::Accepted(Some(ENABLED_SET)),
        },
        Case {
            case: "the request's paused set wins over the document's enabled one",
            member: Some(PAUSED_SET),
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Paused(PAUSED_SET),
        },
        Case {
            case: "the request's unknown set wins over the document's enabled one",
            member: Some(UNKNOWN_SET),
            header: Some((CONFIGURATION_SET_HEADER, ENABLED_SET)),
            expected: Expected::Missing(UNKNOWN_SET),
        },
        Case {
            case: "the document's header carries no name at all",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "")),
            expected: Expected::Accepted(None),
        },
        Case {
            case: "the document's header carries only spaces",
            member: None,
            header: Some((CONFIGURATION_SET_HEADER, "    ")),
            expected: Expected::Accepted(None),
        },
    ];

    let (router, engine) = account_with_sets().await;
    for row in rows {
        let extra: Vec<(&str, &str)> = row.header.into_iter().collect();
        let raw = document(&extra);
        assert_row(
            &router,
            &engine,
            row.case,
            &raw,
            row.member,
            &row.expected,
        )
        .await;
    }
}

#[tokio::test]
async fn a_set_the_document_names_gates_the_send_whatever_the_name() {
    // Names spanning the forms the documented configuration-set naming rule admits —
    // separators, case, the shortest name and the longest one
    // (`MAX_CONFIGURATION_SET_NAME_LEN`, 64) — so the rule is asserted over the name
    // as well as over the state of the set.
    let longest = "a".repeat(64);
    let names = ["gated-set", "Gated_Set_2", "z", longest.as_str()];

    let (router, engine) = account_with_sets().await;
    for name in names {
        let raw = document(&[(CONFIGURATION_SET_HEADER, name)]);

        // Nothing holds this name yet.
        assert_row(
            &router,
            &engine,
            &format!("{name}: before it is created"),
            &raw,
            None,
            &Expected::Missing(name),
        )
        .await;

        // Created: the document's set resolves, and the message is logged under it.
        create_set(&router, name).await;
        assert_row(
            &router,
            &engine,
            &format!("{name}: created and enabled"),
            &raw,
            None,
            &Expected::Accepted(Some(name)),
        )
        .await;

        // Paused: the set the DOCUMENT names stops the send.
        set_sending_enabled(&router, name, false).await;
        assert_row(
            &router,
            &engine,
            &format!("{name}: sending paused"),
            &raw,
            None,
            &Expected::Paused(name),
        )
        .await;

        // Enabled again: the same document is accepted again, so the refusal above
        // was the stored flag and not the name.
        set_sending_enabled(&router, name, true).await;
        assert_row(
            &router,
            &engine,
            &format!("{name}: sending enabled again"),
            &raw,
            None,
            &Expected::Accepted(Some(name)),
        )
        .await;

        // Deleted: the account holds it no longer.
        delete_set(&router, name).await;
        assert_row(
            &router,
            &engine,
            &format!("{name}: deleted"),
            &raw,
            None,
            &Expected::Missing(name),
        )
        .await;
    }
}

#[tokio::test]
async fn the_set_the_document_names_is_resolved_before_the_sending_identity_gate() {
    // No identity is verified in this account at all, so every send below would fail
    // the sending-identity gate — which is what makes the set-level refusals here
    // evidence of their ORDER.
    let (router, engine) = emulator_and_engine();
    grant_production_access(&engine);
    create_set(&router, ENABLED_SET).await;
    create_set(&router, PAUSED_SET).await;
    set_sending_enabled(&router, PAUSED_SET, false).await;

    for (case, name, expected) in [
        (
            "a set the account never created",
            UNKNOWN_SET,
            Expected::Missing(UNKNOWN_SET),
        ),
        (
            "a set whose sending is paused",
            PAUSED_SET,
            Expected::Paused(PAUSED_SET),
        ),
    ] {
        let raw = document(&[(CONFIGURATION_SET_HEADER, name)]);
        assert_row(&router, &engine, case, &raw, None, &expected).await;
    }

    // And once the set the document names resolves and is enabled, the send reaches
    // that identity gate: the refusal is the unverified sender's, naming the address.
    let raw = document(&[(CONFIGURATION_SET_HEADER, ENABLED_SET)]);
    let answer = send_raw(&router, &raw, None).await;
    assert_eq!(
        (answer.status, answer.code.as_str()),
        (400, "MessageRejected"),
        "case an enabled set with an unverified sender: expected the identity refusal, got \
         {answer:?}"
    );
    assert!(
        answer.message.contains(SENDER),
        "case an enabled set with an unverified sender: expected the refusal to name {SENDER:?}, \
         got {answer:?}"
    );
    let (logged, _) = send_log(&engine);
    assert_eq!(
        logged, 0,
        "case an enabled set with an unverified sender: a refused send logs nothing, got {logged} \
         entries"
    );
}
