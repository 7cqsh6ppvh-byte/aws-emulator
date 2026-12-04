// SPDX-License-Identifier: CC0-1.0

//! The attribution every state-changing call of this service leaves, driven end to end
//! over HTTP through the production router.
//!
//! RULE: a call of this service that CHANGES stored state records exactly one event on
//! the emulator's audit target ([`AUDIT_TARGET`]), naming the operation that ran, the
//! access key id the request presented and how the call ended — whichever way the
//! handler returned, so an attempted change that was refused is attributed too. A call
//! that only REPORTS records nothing, because it changes nothing. The record is
//! metadata about the call: it never carries the contact's own data, and nothing about
//! it reaches the answer or the store.
//!
//! The rows below span what the rule generalises over: the six operations of this
//! service that write ([`CreateEmailContact`, `SendActivationCode`,
//! `ActivateEmailContact`, `TagResource`, `UntagResource`, `DeleteEmailContact`]), the
//! three reads beside them, how a call ended (a change, a no-op success, a refusal, a
//! store that is not there), and which identity the request presented — including a
//! request that presents none.
//!
//! This suite is a child module of `tests/all/email_contacts.rs`, the suite that owns
//! the harness every case drives, so the wire path, the engine and the request builder
//! are that one harness rather than a second copy; only the signing identity is this
//! module's own, because the identity is what the rule is about.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

use super::{
    call_signed_for, emulator, emulator_with_notifications, issued_code, label, unknown_arn,
    Emulator, CONTACTS_SIGNING_NAME, NOTIFICATIONS_SIGNING_NAME, REGION,
};

/// The target an attribution record is emitted on, transcribed here so the assertions
/// below name it independently of the recorder under test.
const AUDIT_TARGET: &str = "emulator::audit";

/// The access key id each test signs with — one per test, so the records of a sibling
/// test or a sibling suite running in parallel over the same routes are neither counted
/// here nor drained from under it. That is what lets an assertion demand EXACTLY one
/// record per call.
const CONTACT_LIFECYCLE_AKID: &str = "AKIDAUDITLIFECYCLE";
const ACTIVATION_AKID: &str = "AKIDAUDITACTIVATION";
const TAG_WRITE_AKID: &str = "AKIDAUDITTAGS";
const REFUSAL_AKID: &str = "AKIDAUDITREFUSALS";
const REPORTING_AKID: &str = "AKIDAUDITREPORTING";
const FIRST_IDENTITY_AKID: &str = "AKIDAUDITFIRSTCALLER";
const SECOND_IDENTITY_AKID: &str = "AKIDAUDITSECONDCALLER";
const ASSOCIATION_AKID: &str = "AKIDAUDITASSOCIATIONS";

/// What `::emulator_server::extract_akid` attributes a request that presents no
/// credential scope to.
const UNSIGNED_IDENTITY: &str = "default";

// ---------------------------------------------------------------------------
// The capture: one `tracing` subscriber for this test binary.
// ---------------------------------------------------------------------------

/// A `tracing` subscriber that renders each [`AUDIT_TARGET`] event as one
/// `target field=value …` line and keeps the lines so a case can read them back.
///
/// Written against `tracing`'s own `Subscriber` trait rather than pulling in a
/// formatting subscriber, so capturing records adds no dependency. Events on every other
/// target are dropped: what this suite asserts is what reached the audit target.
#[derive(Clone, Default)]
struct CapturedRecords(Arc<Mutex<Vec<String>>>);

impl CapturedRecords {
    /// The records captured so far that calls signing with `akid` wrote, TAKEN from the
    /// buffer and leaving every other test's records in it.
    fn drain_for(&self, akid: &str) -> Vec<String> {
        let mut held = self.0.lock().expect("the audit capture lock");
        let (mine, theirs) = std::mem::take(&mut *held)
            .into_iter()
            .partition(|record| record.contains(&format!("akid={akid:?}")));
        *held = theirs;
        mine
    }
}

/// Renders an event's fields as ` name=value` onto one line.
struct RecordLine(String);

impl tracing::field::Visit for RecordLine {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        let _ = write!(self.0, " {}={value}", field.name());
    }
}

impl tracing::Subscriber for CapturedRecords {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == AUDIT_TARGET && *metadata.level() <= tracing::Level::INFO
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        // This service emits events, never spans; an id is still required by the trait.
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if event.metadata().target() != AUDIT_TARGET {
            return;
        }
        let mut line = RecordLine(format!("{} ", event.metadata().target()));
        event.record(&mut line);
        self.0.lock().expect("the audit capture lock").push(line.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// This binary's capture, installed on first use as its ONE global `tracing` subscriber.
///
/// Global rather than scoped on purpose: `tracing` caches per callsite whether any
/// subscriber is interested, that cache is process-wide, and tests run in parallel on
/// other threads. A test binary admits exactly one global default, so this function owns
/// it and every case below shares it, told apart by the access key id each signs with.
fn audit_capture() -> &'static CapturedRecords {
    static CAPTURE: OnceLock<CapturedRecords> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let captured = CapturedRecords::default();
        tracing::subscriber::set_global_default(captured.clone())
            .expect("this module is the only installer of a global tracing subscriber");
        captured
    })
}

// ---------------------------------------------------------------------------
// Driving a call under a chosen identity.
// ---------------------------------------------------------------------------

/// One request for this service, presenting `akid` as the access key id of its SigV4
/// credential scope — or, for an EMPTY `akid`, presenting no `Authorization` header at
/// all, which still routes because the host-style endpoint names the service.
///
/// The shared harness signs every request with one fixed access key id; the rule here is
/// about WHICH identity a record names, so these cases choose their own.
fn request_as(
    akid: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{CONTACTS_SIGNING_NAME}.{REGION}.amazonaws.com"));
    if !akid.is_empty() {
        builder = builder.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={akid}/20260101/{REGION}/{CONTACTS_SIGNING_NAME}/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    }
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call presenting `akid`. An empty body reads as
/// `Value::Null`.
async fn call_as(
    em: &Emulator,
    akid: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = em.router.dispatch(request_as(akid, method, uri, body)).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// `CreateEmailContact` under `akid`.
async fn create_as(em: &Emulator, akid: &str, name: &str, address: &str) -> (u16, Value) {
    let body = json!({ "name": name, "emailAddress": address });
    call_as(em, akid, "POST", "/2022-09-19/emailcontacts", Some(&body)).await
}

/// `CreateEmailContact` under `akid`, which must succeed, answering the ARN it minted.
async fn create_ok_as(em: &Emulator, akid: &str, name: &str) -> String {
    let (status, body) = create_as(em, akid, name, &format!("{name}@example.com")).await;
    assert_eq!(
        status, 201,
        "setup: creating {name:?} must answer 201, got {status} / {body:?}"
    );
    body["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: a create answers an arn, got {body:?}"))
        .to_string()
}

async fn send_code_as(em: &Emulator, akid: &str, arn: &str) -> (u16, Value) {
    let uri = format!("/2022-10-31/emailcontacts/{}/activate/send", label(arn));
    call_as(em, akid, "POST", &uri, None).await
}

async fn activate_as(em: &Emulator, akid: &str, arn: &str, code: &str) -> (u16, Value) {
    let uri = format!("/emailcontacts/{}/activate/{}", label(arn), label(code));
    call_as(em, akid, "PUT", &uri, None).await
}

async fn tag_as(em: &Emulator, akid: &str, arn: &str, key: &str, value: &str) -> (u16, Value) {
    let body = json!({ "tags": { key: value } });
    call_as(em, akid, "POST", &format!("/tags/{}", label(arn)), Some(&body)).await
}

async fn untag_as(em: &Emulator, akid: &str, arn: &str, key: &str) -> (u16, Value) {
    let uri = format!("/tags/{}?tagKeys={key}", label(arn));
    call_as(em, akid, "DELETE", &uri, None).await
}

async fn delete_as(em: &Emulator, akid: &str, arn: &str) -> (u16, Value) {
    let uri = format!("/emailcontacts/{}", label(arn));
    call_as(em, akid, "DELETE", &uri, None).await
}

/// The one record a state-changing call owed, asserted field by field so a failure says
/// which half is wrong.
fn assert_attributed(
    records: &[String],
    case: &str,
    operation: &str,
    akid: &str,
    outcome: &str,
    associations_removed: usize,
) {
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: a state-changing call records exactly one audit record, got {records:?}"
    );
    let record = &records[0];
    for field in [
        format!("operation={operation}"),
        format!("akid={akid:?}"),
        format!("outcome={outcome}"),
        format!("associations_removed={associations_removed}"),
    ] {
        assert!(
            record.contains(&field),
            "case {case:?}: the record must carry {field:?}, got {record:?}"
        );
    }
    assert!(
        record.starts_with(&format!("{AUDIT_TARGET} ")),
        "case {case:?}: the record must be emitted on {AUDIT_TARGET}, got {record:?}"
    );
}

// ---------------------------------------------------------------------------
// The cases.
// ---------------------------------------------------------------------------

/// RULE (a change to the stored contact): the create that mints a contact and the delete
/// that removes it are each attributed to the identity that made them, with the outcome
/// naming the change.
#[tokio::test]
async fn minting_and_removing_a_contact_are_each_attributed_to_the_caller() {
    let capture = audit_capture();
    let em = emulator();
    let akid = CONTACT_LIFECYCLE_AKID;

    let arn = create_ok_as(&em, akid, "minted").await;
    assert_attributed(
        &capture.drain_for(akid),
        "a create that minted a contact",
        "CreateEmailContact",
        akid,
        "created",
        0,
    );

    let (status, body) = delete_as(&em, akid, &arn).await;
    assert_eq!(
        status, 200,
        "the delete of the minted contact must answer 200, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "a delete that removed a contact",
        "DeleteEmailContact",
        akid,
        "deleted",
        0,
    );
}

/// RULE (the activation slice): every call that writes the activation token or the
/// contact's status is attributed, and the outcome tells apart the change, the no-op
/// repeat and the refusal.
#[tokio::test]
async fn every_call_of_the_activation_slice_is_attributed() {
    let capture = audit_capture();
    let em = emulator();
    let akid = ACTIVATION_AKID;
    let arn = create_ok_as(&em, akid, "activating").await;
    let _ = capture.drain_for(akid);

    let (status, body) = send_code_as(&em, akid, &arn).await;
    assert_eq!(
        status, 200,
        "SendActivationCode must answer 200, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "a send that persisted an activation code",
        "SendActivationCode",
        akid,
        "code-issued",
        0,
    );

    let code = issued_code(&em, &arn).expect("the store must hold the issued code");
    // A code that is not the outstanding one: the same seven-character shape, so the
    // modelled constraints admit it and only the stored token can refuse it.
    let wrong: String = code
        .chars()
        .map(|c| if c == 'a' { 'b' } else { 'a' })
        .collect();
    let (status, body) = activate_as(&em, akid, &arn, &wrong).await;
    assert_eq!(
        status, 400,
        "a disagreeing code must be refused, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "an activation refused on a disagreeing code",
        "ActivateEmailContact",
        akid,
        "refused",
        0,
    );

    let (status, body) = activate_as(&em, akid, &arn, &code).await;
    assert_eq!(
        status, 200,
        "the outstanding code must activate the contact, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "an activation that moved the contact's status",
        "ActivateEmailContact",
        akid,
        "activated",
        0,
    );

    let (status, body) = activate_as(&em, akid, &arn, &code).await;
    assert_eq!(
        status, 200,
        "repeating the activation must answer 200, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "the no-op repeat of the call that activated the contact",
        "ActivateEmailContact",
        akid,
        "already-active",
        0,
    );

    // An activated contact has no activation email left to send: a refusal, recorded.
    let (status, body) = send_code_as(&em, akid, &arn).await;
    assert_eq!(
        status, 409,
        "a send against an active contact must be refused, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "a send refused because the contact is already active",
        "SendActivationCode",
        akid,
        "refused",
        0,
    );
}

/// RULE (the tag writes): writing and removing a contact's tags are state changes, so
/// each is attributed — including the removal that had nothing to remove, which is still
/// a write path and still a success.
#[tokio::test]
async fn both_tag_writes_are_attributed() {
    let capture = audit_capture();
    let em = emulator();
    let akid = TAG_WRITE_AKID;
    let arn = create_ok_as(&em, akid, "tagged").await;
    let _ = capture.drain_for(akid);

    for (case, key) in [("the first key", "team"), ("a second key", "env")] {
        let (status, body) = tag_as(&em, akid, &arn, key, "infra").await;
        assert_eq!(
            status, 204,
            "case {case:?}: TagResource must answer 204, got {status} / {body:?}"
        );
        assert_attributed(
            &capture.drain_for(akid),
            case,
            "TagResource",
            akid,
            "tagged",
            0,
        );
    }

    for (case, key) in [
        ("a key the contact carries", "team"),
        ("a key the contact never carried", "never-set"),
    ] {
        let (status, body) = untag_as(&em, akid, &arn, key).await;
        assert_eq!(
            status, 204,
            "case {case:?}: UntagResource must answer 204, got {status} / {body:?}"
        );
        assert_attributed(
            &capture.drain_for(akid),
            case,
            "UntagResource",
            akid,
            "untagged",
            0,
        );
    }
}

/// RULE: an ATTEMPTED change is attributed like any other — a call the handler refused
/// records one record naming the refusal, whatever refused it and whichever operation it
/// was.
#[tokio::test]
async fn a_refused_state_change_is_attributed_too() {
    let capture = audit_capture();
    let em = emulator();
    let akid = REFUSAL_AKID;
    let missing = unknown_arn('z');
    let _ = capture.drain_for(akid);

    // A create the handler refuses on the contact-name pattern it applies itself.
    let (status, body) = create_as(&em, akid, "a name with spaces", "spaced@example.com").await;
    assert_eq!(
        status, 400,
        "a name outside the modelled pattern must be refused, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(akid),
        "a create refused on its name",
        "CreateEmailContact",
        akid,
        "refused",
        0,
    );

    for (case, operation) in [
        ("a delete naming no stored contact", "DeleteEmailContact"),
        ("a send naming no stored contact", "SendActivationCode"),
        ("an activation naming no stored contact", "ActivateEmailContact"),
        ("a tag write naming no stored resource", "TagResource"),
        ("a tag removal naming no stored resource", "UntagResource"),
    ] {
        // Driven inside the loop, so each call's record is read back before the next
        // call is made and "exactly one record per call" is what is asserted.
        let (status, body) = match operation {
            "DeleteEmailContact" => delete_as(&em, akid, &missing).await,
            "SendActivationCode" => send_code_as(&em, akid, &missing).await,
            // A well-formed code — seven lowercase alphanumerics — so the modelled
            // constraints admit it and only the store can refuse the call.
            "ActivateEmailContact" => activate_as(&em, akid, &missing, "abcdefg").await,
            "TagResource" => tag_as(&em, akid, &missing, "team", "ghost").await,
            _ => untag_as(&em, akid, &missing, "team").await,
        };
        assert_eq!(
            status, 404,
            "case {case:?}: an unresolvable resource must be refused, got {status} / {body:?}"
        );
        assert_attributed(
            &capture.drain_for(akid),
            case,
            operation,
            akid,
            "refused",
            0,
        );
    }
}

/// RULE: a call that only REPORTS records nothing — it changes nothing to attribute, so
/// reading a contact, listing them or listing a contact's tags leaves the trail empty.
#[tokio::test]
async fn a_reporting_call_records_nothing() {
    let capture = audit_capture();
    let em = emulator();
    let akid = REPORTING_AKID;
    let arn = create_ok_as(&em, akid, "reported").await;
    let _ = capture.drain_for(akid);

    for (case, method, uri) in [
        (
            "GetEmailContact",
            "GET",
            format!("/emailcontacts/{}", label(&arn)),
        ),
        ("ListEmailContacts", "GET", "/emailcontacts".to_string()),
        (
            "ListTagsForResource",
            "GET",
            format!("/tags/{}", label(&arn)),
        ),
    ] {
        let (status, body) = call_as(&em, akid, method, &uri, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the read must answer 200, got {status} / {body:?}"
        );
        let records = capture.drain_for(akid);
        assert!(
            records.is_empty(),
            "case {case:?}: a reporting call changes nothing, so it records nothing, got \
             {records:?}"
        );
    }
}

/// RULE: the identity a record names is the one the REQUEST presented — not a fixed
/// value and not the identity of some other call — and a request that presents no
/// credential scope is attributed to the fallback identity rather than dropped.
#[tokio::test]
async fn the_record_names_the_identity_the_request_presented() {
    let capture = audit_capture();
    let em = emulator();

    // The same operation, driven three times under three different identities.
    for (case, akid) in [
        ("the first caller", FIRST_IDENTITY_AKID),
        ("the second caller", SECOND_IDENTITY_AKID),
    ] {
        let arn = create_ok_as(&em, akid, &format!("contact-{akid}")).await;
        assert_attributed(
            &capture.drain_for(akid),
            case,
            "CreateEmailContact",
            akid,
            "created",
            0,
        );
        // The other caller's identity never appears in this caller's record, which the
        // per-identity drain above already demands, and neither does it leave a second
        // record behind.
        let (status, body) = delete_as(&em, akid, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the delete must answer 200, got {status} / {body:?}"
        );
        assert_attributed(
            &capture.drain_for(akid),
            case,
            "DeleteEmailContact",
            akid,
            "deleted",
            0,
        );
    }

    // A request presenting no credential scope at all: it routes by its host-style
    // endpoint, and the change it makes is still attributed.
    let (status, body) = create_as(&em, "", "unsigned", "unsigned@example.com").await;
    assert_eq!(
        status, 201,
        "an unsigned create must answer 201, got {status} / {body:?}"
    );
    assert_attributed(
        &capture.drain_for(UNSIGNED_IDENTITY),
        "a request presenting no credential scope",
        "CreateEmailContact",
        UNSIGNED_IDENTITY,
        "created",
        0,
    );
}

/// `AssociateChannel` on the sibling User Notifications service: associate `channel` with
/// a configuration of its own, so a delete of the contact has an association to drop.
async fn associate(em: &Emulator, case: &str, channel: &str, index: usize) {
    let body = json!({ "name": format!("configuration-{index}"), "description": "a configuration" });
    let (status, answer) = call_signed_for(
        em,
        NOTIFICATIONS_SIGNING_NAME,
        "POST",
        "/notification-configurations",
        Some(&body),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: the configuration must be created, got {status} / {answer:?}"
    );
    let configuration = answer["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create answers an arn, got {answer:?}"))
        .to_string();
    let body = json!({ "notificationConfigurationArn": configuration });
    let (status, answer) = call_signed_for(
        em,
        NOTIFICATIONS_SIGNING_NAME,
        "POST",
        &format!("/channels/associate/{}", label(channel)),
        Some(&body),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: associating the contact must answer 201, got {status} / {answer:?}"
    );
}

/// RULE: a delete's record states how many channel associations the deletion dropped from
/// the sibling store — the count the deletion actually removed, so it grows with the
/// associations the contact had and is zero for a contact that had none.
#[tokio::test]
async fn a_delete_records_how_many_associations_it_dropped() {
    let capture = audit_capture();
    let akid = ASSOCIATION_AKID;

    for associations in [0usize, 1, 3] {
        let case = format!("a contact associated with {associations} configurations");
        // One emulator per row, with the sibling service mounted beside this one, so the
        // count is the one this delete removed rather than a leftover.
        let em = emulator_with_notifications();
        let arn = create_ok_as(&em, akid, "associated").await;
        for index in 0..associations {
            associate(&em, &case, &arn, index).await;
        }
        let _ = capture.drain_for(akid);

        let (status, body) = delete_as(&em, akid, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the delete must answer 200, got {status} / {body:?}"
        );
        assert_attributed(
            &capture.drain_for(akid),
            &case,
            "DeleteEmailContact",
            akid,
            "deleted",
            associations,
        );
    }
}
