// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED User Notifications Contacts call leaves behind.
//!
//! The RULE: a call this service refuses persists no change, so it draws nothing from the
//! store's recording accessors — the record set, the generator the ids and activation codes
//! come from, and the instant timeline a recorded `creationTime`/`updateTime`/issue instant
//! is stamped from are all exactly as the refusal found them, and the next change this
//! service records is therefore still stamped on the real clock however many refusals
//! preceded it.
//!
//! The rows span what the rule generalises over: WHICH refusal the call gets (the modelled
//! 404 for an ARN no record uses, the 409 for a contact that is already active, the 400 for
//! an input the shape refuses, the 402 for a create past the published quota), WHICH
//! operation answers it (`SendActivationCode`, `GetEmailContact`, `DeleteEmailContact`,
//! `ActivateEmailContact`, `CreateEmailContact`) and how MANY times the caller repeats it.
//! Every call goes through the router, so a row exercises routing, deserialization, the
//! modelled-constraint walk, the handler and the persisted store — the path a client takes.
//!
//! The suite lives here rather than in the service crate because that crate's single
//! integration-test target is a hand-declared `tests/all.rs`, which a fix may not edit; the
//! router's target picks a new suite up with no declaration, and the service answers here
//! exactly as it does in its own crate — it is registered on one engine the way
//! `core/router/src/lib.rs` registers it.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_notificationscontacts_notificationscontacts::state::{
    self, CONTACT_ID_LEN, MAX_EMAIL_CONTACTS,
};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for. The modelled `EmailContactArn` carries an
/// EMPTY region field, so no ARN below mentions it.
const REGION: &str = "eu-west-1";

/// This service's signing name, the credential-scope element the router routes on.
const SIGNING_NAME: &str = "notifications-contacts";

/// How many times each row repeats its refused call. More than a handful, because what the
/// rule rules out is an advance PER refusal: a store that moved its instant timeline on
/// every refusal would be this far ahead of the clock by the end.
const REPEATS: usize = 300;

/// The most milliseconds the store's own timeline may legitimately lead the clock by when
/// the probe create below runs.
///
/// A RECORDED change may be stamped one millisecond past the clock for each earlier change
/// recorded inside the same millisecond — that is the monotonic guarantee the service's
/// instant accessor exists for — so the probe allows one millisecond per recorded write a
/// row makes. Every row stays well inside it: the fixtures record at most a dozen changes.
const MAX_RECORDED_WRITES: i64 = 32;

/// One emulator: a router carrying this service over one shared engine, as
/// `core/router/src/lib.rs` mounts it, plus the engine itself — the activation code and the
/// store's own timeline exist nowhere on the wire, so the snapshot below reads them there.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_notificationscontacts_notificationscontacts::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    Emulator { router, engine }
}

/// A SigV4 `Authorization` header whose credential scope names this service, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{SIGNING_NAME}/\
         aws4_request, SignedHeaders=host, Signature=0000000000000000000000000000000000000000"
    )
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The modelled error shape the answer reports, or the empty string.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            // An error `__type` may be namespaced (`com.amazonaws.notificationscontacts#Foo`).
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }
}

/// One request, the way a client sends it.
#[derive(Debug, Clone)]
struct Request {
    method: &'static str,
    uri: String,
    body: Option<Value>,
}

async fn call(em: &Emulator, request: &Request) -> Answer {
    let payload = request
        .body
        .as_ref()
        .map(Value::to_string)
        .unwrap_or_default();
    let mut builder = http::Request::builder()
        .method(request.method)
        .uri(&request.uri)
        .header("host", format!("{SIGNING_NAME}.{REGION}.amazonaws.com"))
        .header("authorization", authorization());
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let http_request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = em.router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let mut body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{} {} answered a body that is not JSON ({error}): {:?}",
                request.method,
                request.uri,
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    // restJson1 carries the error shape in `__type`, and the framework also sets the
    // `x-amzn-errortype` header; fold the header in so one accessor reads either.
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut body) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    Answer { status, body }
}

/// Percent-encode an ARN for one non-greedy `@httpLabel` path segment, as an SDK does.
fn label(value: &str) -> String {
    value.replace('/', "%2F")
}

fn create_request(name: &str, address: &str) -> Request {
    Request {
        method: "POST",
        uri: "/2022-09-19/emailcontacts".to_string(),
        body: Some(json!({ "name": name, "emailAddress": address })),
    }
}

fn get_request(arn: &str) -> Request {
    Request {
        method: "GET",
        uri: format!("/emailcontacts/{}", label(arn)),
        body: None,
    }
}

fn send_request(arn: &str) -> Request {
    Request {
        method: "POST",
        uri: format!("/2022-10-31/emailcontacts/{}/activate/send", label(arn)),
        body: None,
    }
}

fn activate_request(arn: &str, code: &str) -> Request {
    Request {
        method: "PUT",
        uri: format!("/emailcontacts/{}/activate/{code}", label(arn)),
        body: None,
    }
}

fn delete_request(arn: &str) -> Request {
    Request {
        method: "DELETE",
        uri: format!("/emailcontacts/{}", label(arn)),
        body: None,
    }
}

/// Create a contact that must succeed, returning its ARN.
async fn create_ok(em: &Emulator, case: &str, name: &str) -> String {
    let answer = call(em, &create_request(name, &format!("{name}@example.com"))).await;
    assert_eq!(
        answer.status, 201,
        "case {case:?}: creating {name:?} must answer 201, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: CreateEmailContact must report an arn, got {:?}",
                answer.body
            )
        })
        .to_string()
}

/// The activation code the store holds for `arn` — the only place it exists, since the real
/// service mails it to the contact's address.
fn issued_code(em: &Emulator, arn: &str) -> Option<String> {
    state::service_state(&*em.engine)
        .expect("the emulator's own engine must expose this service's store")
        .lock()
        .contact(arn)
        .and_then(|contact| {
            contact
                .activation_token
                .as_ref()
                .map(|token| token.code.clone())
        })
}

/// EVERYTHING this service's store holds, as its own `Debug` rendering.
///
/// The whole store rather than the records alone, because the state a refusal must leave
/// alone includes what no response carries: the generator the ids and codes are drawn from,
/// and the timeline the instants this service RECORDS are stamped from. Comparing the
/// rendering before and after a burst of refusals is therefore exact — it needs no clock,
/// and a refusal that touched any of it fails the comparison.
fn store_snapshot(em: &Emulator) -> String {
    let state = state::service_state(&*em.engine)
        .expect("the emulator's own engine must expose this service's store");
    let store = state.lock();
    format!("{:?}", *store)
}

/// Now, in whole milliseconds since the Unix epoch — the clock a recorded instant has to lie
/// on. Read around a call, never subtracted from another reading: nothing here depends on
/// how long anything takes.
fn clock_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A `date-time` member of a reported contact, as epoch milliseconds.
fn as_millis(case: &str, contact: &Value, member: &str) -> i64 {
    let text = contact
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be a date-time, got {contact:?}"));
    DateTime::from_str(text, Format::DateTime)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: {member} {text:?} must parse as a date-time: {error}")
        })
        .to_millis()
        .expect("a representable instant")
}

/// A well-formed ARN of this service that names nothing: the id is 27 lowercase
/// alphanumerics, so the modelled pattern admits it and only the store can refuse it. Built
/// through the service's own ARN writer, so no field of it is spelled here.
fn unknown_arn(seed: char) -> String {
    state::contact_arn(&std::iter::repeat_n(seed, CONTACT_ID_LEN).collect::<String>())
}

/// The refusals a row drives. Each one is a call this service answers with a modelled
/// failure that persists nothing.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    /// `SendActivationCode` for an ARN no record uses.
    SendToAnUnknownArn(char),
    /// `SendActivationCode` for a contact that was created and then deleted.
    SendToADeletedContact,
    /// `SendActivationCode` for a contact that is already active.
    SendToAnActiveContact,
    /// `GetEmailContact` for an ARN no record uses.
    GetAnUnknownArn,
    /// `DeleteEmailContact` for an ARN no record uses.
    DeleteAnUnknownArn,
    /// `ActivateEmailContact` for an ARN no record uses.
    ActivateAnUnknownArn,
    /// `ActivateEmailContact` for a contact no send has issued a code for.
    ActivateAContactWithNoToken,
    /// `CreateEmailContact` with an address the modelled pattern refuses.
    CreateWithAMalformedAddress,
    /// `CreateEmailContact` with the store already at the published quota.
    CreateAtTheQuota,
}

/// One row: a refusal, with the status and error shape this service answers it with.
#[derive(Debug, Clone, Copy)]
struct Row {
    refusal: Refusal,
    status: u16,
    error: &'static str,
}

/// The fixture every row starts from: three contacts covering each state a record can be
/// in, so a refusal that disturbed any of them shows in the snapshot.
struct Fixture {
    /// Inactive, with no activation token.
    untokened: String,
    /// Active, with the token its activation spent an attempt of.
    active: String,
    /// The contacts the quota row filled the store with, if any — what the probe below
    /// deletes to make room, so the fixture's own records stay where they are.
    fillers: Vec<String>,
    /// Where the row's refusals land, filled in by [`setup`].
    request: Request,
}

/// Build the fixture for `row` and return the request its refusals repeat.
async fn setup(em: &Emulator, case: &str, row: Row) -> Fixture {
    let untokened = create_ok(em, case, "untokened").await;

    // Inactive, holding an outstanding code: the record carrying the most state a refusal
    // could disturb.
    let outstanding = create_ok(em, case, "outstanding").await;
    let answer = call(em, &send_request(&outstanding)).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the fixture send must answer 200, got {} with {:?}",
        answer.status, answer.body
    );

    // Active: sent a code and activated with it, so its token carries a spent attempt.
    let active = create_ok(em, case, "active").await;
    let answer = call(em, &send_request(&active)).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the fixture send for the active contact must answer 200, got {} \
         with {:?}",
        answer.status, answer.body
    );
    let code = issued_code(em, &active)
        .unwrap_or_else(|| panic!("case {case:?}: that send must have persisted a code"));
    let answer = call(em, &activate_request(&active, &code)).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the fixture activation must answer 200, got {} with {:?}",
        answer.status, answer.body
    );

    let mut fillers: Vec<String> = Vec::new();
    let request = match row.refusal {
        Refusal::SendToAnUnknownArn(seed) => send_request(&unknown_arn(seed)),
        Refusal::SendToADeletedContact => {
            let doomed = create_ok(em, case, "doomed").await;
            let answer = call(em, &delete_request(&doomed)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the fixture delete must answer 200, got {} with {:?}",
                answer.status, answer.body
            );
            send_request(&doomed)
        }
        Refusal::SendToAnActiveContact => send_request(&active),
        Refusal::GetAnUnknownArn => get_request(&unknown_arn('q')),
        Refusal::DeleteAnUnknownArn => delete_request(&unknown_arn('5')),
        // A well-formed code — 7 lowercase alphanumerics — so the ARN is what is refused.
        Refusal::ActivateAnUnknownArn => activate_request(&unknown_arn('z'), "a1b2c3d"),
        Refusal::ActivateAContactWithNoToken => activate_request(&untokened, "a1b2c3d"),
        // `emailAddress` carries `^(.+)@(.+)$`, which this address does not satisfy.
        Refusal::CreateWithAMalformedAddress => create_request("malformed", "no-at-sign.example"),
        Refusal::CreateAtTheQuota => {
            // The fixture already holds three contacts; fill the rest of the quota.
            for index in 0..MAX_EMAIL_CONTACTS.saturating_sub(3) {
                fillers.push(create_ok(em, case, &format!("filler{index}")).await);
            }
            create_request("past-the-quota", "past-the-quota@example.com")
        }
    };

    Fixture {
        untokened,
        active,
        fillers,
        request,
    }
}

/// After the refusals, drive the ONE kind of call that does record a change and check its
/// stamp still lies on the real clock: a create, read back through `GetEmailContact`.
///
/// The bracket is read around the create, so it compares a stamp against the clock it is
/// drawn from — not against how long anything took. Its upper end allows the monotonic
/// lead a recorded instant may legitimately carry (see [`MAX_RECORDED_WRITES`]).
async fn assert_the_next_recorded_instant_is_on_the_clock(
    em: &Emulator,
    case: &str,
    fixture: &Fixture,
) {
    // A store at its quota refuses a create, so the quota row frees one of its own filler
    // slots first. This runs after the snapshot comparison, so what it records is its own.
    if let Some(filler) = fixture.fillers.first() {
        let answer = call(em, &delete_request(filler)).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: deleting the filler {filler} must answer 200, got {} with {:?}",
            answer.status, answer.body
        );
    }

    let before = clock_millis();
    let arn = create_ok(em, case, "probe").await;
    let after = clock_millis();

    let answer = call(em, &get_request(&arn)).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the probe contact must read back, got {} with {:?}",
        answer.status, answer.body
    );
    let contact = answer.body["emailContact"].clone();
    let created = as_millis(case, &contact, "creationTime");
    let updated = as_millis(case, &contact, "updateTime");

    assert_eq!(
        created, updated,
        "case {case:?}: nothing has changed the probe contact since its creation, so both \
         instants must be the one stamp; got creationTime {created} and updateTime {updated}"
    );
    assert!(
        created >= before,
        "case {case:?}: the recorded creationTime must not predate the clock read before \
         the create; got {created} against {before}"
    );
    assert!(
        created <= after + MAX_RECORDED_WRITES,
        "case {case:?}: the recorded creationTime must still be stamped on the clock after \
         {REPEATS} refusals, within the {MAX_RECORDED_WRITES}ms monotonic lead a burst of \
         recorded writes may carry; got {created} against the clock reading {after}, which \
         is {} ms ahead",
        created - after
    );
}

/// Every refusal this service answers leaves its store exactly as it found it — records,
/// generator and instant timeline alike — however many times the caller repeats it, and the
/// next change it records is still stamped on the real clock.
#[tokio::test]
async fn a_refused_call_records_nothing_and_leaves_the_instant_timeline_alone() {
    // Rows differ along what the rule generalises over: the refusal, the operation that
    // answers it, and the state of the record it names. The statuses and error shapes are
    // this service's modelled ones
    // (`smithy_query(query="operation",operation="SendActivationCode")` and its siblings).
    let rows = [
        Row {
            refusal: Refusal::SendToAnUnknownArn('a'),
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::SendToAnUnknownArn('7'),
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::SendToADeletedContact,
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::SendToAnActiveContact,
            status: 409,
            error: "ConflictException",
        },
        Row {
            refusal: Refusal::GetAnUnknownArn,
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::DeleteAnUnknownArn,
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::ActivateAnUnknownArn,
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::ActivateAContactWithNoToken,
            status: 404,
            error: "ResourceNotFoundException",
        },
        Row {
            refusal: Refusal::CreateWithAMalformedAddress,
            status: 400,
            error: "ValidationException",
        },
        Row {
            refusal: Refusal::CreateAtTheQuota,
            status: 402,
            error: "ServiceQuotaExceededException",
        },
    ];

    for row in rows {
        let case = format!("{:?}", row.refusal);
        let em = emulator();
        let fixture = setup(&em, &case, row).await;

        let before = store_snapshot(&em);
        for attempt in 1..=REPEATS {
            let answer = call(&em, &fixture.request).await;
            assert_eq!(
                answer.status, row.status,
                "case {case:?}: refusal {attempt} must answer {}, got {} with {:?}",
                row.status, answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                row.error,
                "case {case:?}: refusal {attempt} must report {}, got {:?}",
                row.error,
                answer.body
            );
        }
        let after = store_snapshot(&em);

        assert_eq!(
            before, after,
            "case {case:?}: {REPEATS} refused calls must have persisted nothing, so the \
             store must read exactly as it did before them"
        );

        // The two fixture records the refusals addressed still read back as themselves, so
        // the comparison above is over a store that really holds them.
        for arn in [&fixture.untokened, &fixture.active] {
            let answer = call(&em, &get_request(arn)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: {arn} must still read back after the refusals, got {} with \
                 {:?}",
                answer.status, answer.body
            );
        }

        assert_the_next_recorded_instant_is_on_the_clock(&em, &case, &fixture).await;
    }
}
