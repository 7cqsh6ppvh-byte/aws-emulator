// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of a SEQUENCE of `UpdateAuditSuppression` calls over one Device
//! Defender audit suppression, each step read back through `DescribeAuditSuppression`.
//!
//! The sibling suite [`crate::audit_suppression_updates`] pins what ONE update writes. This
//! one pins the same rule over a CHAIN of calls, which is where a write that is not member-wise
//! — one that drops the parts the call left out, or keeps a part the call replaced — shows up:
//!
//! * an update is MEMBER-WISE and CUMULATIVE: after any sequence of calls the record carries,
//!   for each member, what the last call that stated it stated, and every part no call stated
//!   as the create left it. Each case drives the sequence against a model of exactly that rule
//!   and compares the reader's answer to it after every step, so no step may lose an earlier
//!   write or invent one;
//! * a repeated identical update is IDEMPOTENT, and a call that states nothing beyond the pair
//!   leaves the record as it was;
//! * the two expiration members are ONE definition, so a record always states exactly one
//!   alternative — a date it expires at, or the indefinite flag set — however often the
//!   alternatives are swapped;
//! * a step whose expiration definition is neither alternative is refused
//!   `InvalidRequestException` (400) and writes NOTHING, so the steps around it are the whole
//!   history of the record;
//! * reading a record never changes it: two reads after a step report one record;
//! * updates that state DISJOINT members commute — the record after a set of such calls does
//!   not depend on the order they were made in.
//!
//! The rows span what the rule generalises over: how many members a step states (none, one,
//! both parts at once), which alternative the expiration is stated in, how many steps there
//! are, which audit check the suppression is about (names off
//! `crate::state::AUDIT_CHECK_NAMES`, the catalog the create accepts), and which members of
//! `resourceIdentifier` name the resource — a flat member, several at once, and a nested
//! identifier with every member stated.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The sentence this service refuses an expiration definition that is neither alternative with
// is stated ONCE, by the sibling suite about suppression writes: two copies of a fixed message
// drift the moment the service rewords it.
use crate::audit_suppression_updates::UNDEFINED_EXPIRATION_MESSAGE;

/// The region this suite signs for.
const REGION: &str = "us-east-2";

/// A certificate id of the modelled form: `CertificateId` is `length 64..64`,
/// `pattern ^(0x)?[a-fA-F0-9]+$`.
const DEVICE_CERTIFICATE_ID: &str =
    "0f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a69780f1e2d3c4b5a6978";

/// The input member a suppression's expiration instant is stated at, and the member the
/// indefinite alternative is stated at: ONE definition in two alternatives
/// (`smithy_query(query="operation",operation="UpdateAuditSuppression")`).
const EXPIRATION_MEMBERS: [&str; 2] = ["expirationDate", "suppressIndefinitely"];

/// The member a suppression's description is stated at.
const DESCRIPTION: &str = "description";

/// `members` as a JSON object, or a panic naming what was passed instead.
fn object(members: &Value) -> &Map<String, Value> {
    members
        .as_object()
        .unwrap_or_else(|| panic!("expected an object of members, got {members}"))
}

/// Copy every member of `members` into `body`.
fn merge(body: &mut Map<String, Value>, members: &Value) {
    for (name, value) in object(members) {
        body.insert(name.clone(), value.clone());
    }
}

/// Does `stated` state an expiration DEFINITION, and is it one this operation accepts?
///
/// `None` when it states neither member — such a call redefines nothing. `Some(true)` when it
/// states exactly one alternative, `Some(false)` when what it states is neither: both members
/// at once, or the flag stated as anything but set with no date beside it.
fn expiration_definition(stated: &Map<String, Value>) -> Option<bool> {
    let date = stated.get(EXPIRATION_MEMBERS[0]);
    let indefinitely = stated.get(EXPIRATION_MEMBERS[1]);
    if date.is_none() && indefinitely.is_none() {
        return None;
    }
    Some(date.is_some() != (indefinitely == Some(&Value::Bool(true))))
}

/// The record a reader has to report, as the rule under test says it stands after the calls so
/// far: a model of the suppression kept beside the emulator's own.
#[derive(Clone, Debug, Default)]
struct Record {
    /// The members beyond the pair, as the last call that stated each left them.
    members: Map<String, Value>,
}

impl Record {
    /// Apply one write of `stated` to this model.
    ///
    /// Each member the call states replaces what the record carries; a member it does not state
    /// leaves that part as it was. The two expiration members are one definition, so a call
    /// that states either replaces BOTH — which is what keeps a record from ever stating both
    /// alternatives or neither.
    fn apply(&mut self, stated: &Value) {
        let stated = object(stated);
        if EXPIRATION_MEMBERS
            .iter()
            .any(|member| stated.contains_key(*member))
        {
            for member in EXPIRATION_MEMBERS {
                self.members.remove(member);
                if let Some(value) = stated.get(member) {
                    self.members.insert(member.to_string(), value.clone());
                }
            }
        }
        if let Some(description) = stated.get(DESCRIPTION) {
            self.members
                .insert(DESCRIPTION.to_string(), description.clone());
        }
    }

    /// What `DescribeAuditSuppression` has to report for `pair`: the pair itself plus this
    /// model's members.
    fn reported_with(&self, pair: &Map<String, Value>) -> Value {
        let mut expected = pair.clone();
        for (name, value) in &self.members {
            expected.insert(name.clone(), value.clone());
        }
        Value::Object(expected)
    }
}

/// One sequence: a suppression as created, and the member sets each later call states.
struct Sequence {
    /// The name this case is reported under.
    case: &'static str,
    /// The audit check whose findings the suppression filters out.
    check_name: &'static str,
    /// The `resourceIdentifier` the suppression is about.
    identifier: Value,
    /// The create's members beyond the pair and the token.
    created: Value,
    /// What each later `UpdateAuditSuppression` call states beyond the pair, in order.
    steps: Vec<Value>,
}

impl Sequence {
    /// The pair this sequence's suppression is addressed by.
    fn pair(&self) -> Map<String, Value> {
        let mut pair = Map::new();
        pair.insert("checkName".to_string(), json!(self.check_name));
        pair.insert("resourceIdentifier".to_string(), self.identifier.clone());
        pair
    }

    /// The create request body this sequence starts from.
    fn create_body(&self) -> Value {
        let mut body = self.pair();
        merge(&mut body, &self.created);
        body.insert("clientRequestToken".to_string(), json!(token_of(self.case)));
        Value::Object(body)
    }

    /// The update request body for one step: the pair plus the members the step states.
    fn update_body(&self, stated: &Value) -> Value {
        let mut body = self.pair();
        merge(&mut body, stated);
        Value::Object(body)
    }

    /// The describe request body addressing this sequence's suppression: the pair alone.
    fn lookup(&self) -> Value {
        Value::Object(self.pair())
    }
}

/// The case name as a `ClientRequestToken`: the model gives it `pattern ^[a-zA-Z0-9-_]+$` and
/// `length 1..64`, so anything else in the name becomes a dash.
fn token_of(case: &str) -> String {
    let sanitized: String = case
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect();
    format!("s-{sanitized}")
}

/// The sequences this suite drives, one suppression each.
fn sequences() -> Vec<Sequence> {
    vec![
        Sequence {
            case: "the same update three times over",
            check_name: "DEVICE_CERTIFICATE_SHARED_CHECK",
            identifier: json!({ "deviceCertificateId": DEVICE_CERTIFICATE_ID }),
            created: json!({ "suppressIndefinitely": true, "description": "as created" }),
            steps: vec![
                json!({ "description": "settled wording" }),
                json!({ "description": "settled wording" }),
                json!({ "description": "settled wording" }),
            ],
        },
        Sequence {
            case: "the alternatives swapped back and forth",
            check_name: "UNAUTHENTICATED_COGNITO_ROLE_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({ "cognitoIdentityPoolId": "us-east-2:11111111-2222-3333-4444-555555555555" }),
            created: json!({ "expirationDate": 1_900_000_000_i64 }),
            steps: vec![
                json!({ "suppressIndefinitely": true }),
                json!({ "expirationDate": 2_000_000_000_i64 }),
                json!({ "suppressIndefinitely": true }),
                json!({ "expirationDate": 2_100_000_000_i64, "suppressIndefinitely": false }),
                json!({ "suppressIndefinitely": true }),
            ],
        },
        Sequence {
            case: "one member per call, accumulating",
            check_name: "IOT_ROLE_ALIAS_ALLOWS_ACCESS_TO_UNUSED_SERVICES_CHECK",
            identifier: json!({
                "iamRoleArn": "arn:aws:iam::000000000000:role/fleet-telemetry",
            }),
            created: json!({ "suppressIndefinitely": true }),
            steps: vec![
                json!({ "description": "first words" }),
                json!({ "expirationDate": 1_950_000_000_i64 }),
                json!({ "description": "second words" }),
                json!({}),
                json!({ "suppressIndefinitely": true }),
            ],
        },
        Sequence {
            case: "refused steps between applied ones",
            check_name: "REVOKED_DEVICE_CERTIFICATE_STILL_ACTIVE_CHECK",
            identifier: json!({
                "issuerCertificateIdentifier": {
                    "issuerCertificateSubject": "CN=fleet root, O=emulator",
                    "issuerId": "1a2b3c4d5e6f7081",
                    "issuerCertificateSerialNumber": "0123456789",
                },
            }),
            created: json!({ "expirationDate": 1_900_000_000_i64, "description": "as created" }),
            steps: vec![
                json!({ "description": "before the refusals" }),
                // Both alternatives at once: no definition at all.
                json!({ "expirationDate": 2_000_000_000_i64, "suppressIndefinitely": true }),
                // The flag stated but not set, with no date beside it: no definition either.
                json!({ "suppressIndefinitely": false, "description": "never written" }),
                json!({ "suppressIndefinitely": true }),
            ],
        },
        Sequence {
            case: "several identifier members and both parts at once",
            check_name: "CA_CERTIFICATE_KEY_QUALITY_CHECK",
            identifier: json!({
                "deviceCertificateId": DEVICE_CERTIFICATE_ID,
                "clientId": "packing-line-3",
                "account": "000000000000",
            }),
            created: json!({ "suppressIndefinitely": true, "description": "as created" }),
            steps: vec![
                json!({
                    "expirationDate": 2_050_000_000_i64,
                    "description": "both parts in one call",
                }),
                json!({}),
                json!({ "description": "" }),
            ],
        },
    ]
}

/// One emulator: the shared engine plus a router with this service mounted.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn dispatch(&self, method: &str, path: &str, body: &Value) -> Reply {
        let host = format!("iot.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            // The credential scope names the `iot` signing name the model's `aws.auth#sigv4`
            // trait declares, which is what routes the request.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .body(Bytes::from(body.to_string()))
            .expect("the audit-suppression request is well formed");
        Reply::of(self.router.dispatch(request).await)
    }

    async fn create(&self, body: &Value) -> Reply {
        self.dispatch("POST", "/audit/suppressions/create", body)
            .await
    }

    async fn update(&self, body: &Value) -> Reply {
        self.dispatch("PATCH", "/audit/suppressions/update", body)
            .await
    }

    async fn describe(&self, body: &Value) -> Reply {
        self.dispatch("POST", "/audit/suppressions/describe", body)
            .await
    }

    /// Create `sequence`'s suppression and require it to succeed.
    async fn created(&self, sequence: &Sequence) {
        let reply = self.create(&sequence.create_body()).await;
        assert_eq!(
            reply.status,
            200,
            "case {}: expected CreateAuditSuppression to answer 200, got {} body {}",
            sequence.case,
            reply.status,
            reply.text()
        );
    }

    /// Read `sequence`'s suppression back, answering what the reader reports.
    async fn read(&self, sequence: &Sequence) -> Value {
        let reply = self.describe(&sequence.lookup()).await;
        assert_eq!(
            reply.status,
            200,
            "case {}: expected DescribeAuditSuppression to answer 200, got {} body {}",
            sequence.case,
            reply.status,
            reply.text()
        );
        reply.json()
    }
}

/// A dispatched response, reduced to what the assertions read.
struct Reply {
    status: u16,
    body: Bytes,
}

impl Reply {
    fn of(response: http::Response<Bytes>) -> Self {
        Self {
            status: response.status().as_u16(),
            body: response.into_body(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response body is not JSON ({e}): {}", self.text()))
    }

    /// The error code a restJson1 error response carries.
    fn error_code(&self) -> String {
        self.json()["__type"]
            .as_str()
            .unwrap_or_else(|| panic!("no __type in {}", self.text()))
            .to_string()
    }

    /// The message a restJson1 error response carries.
    fn error_message(&self) -> String {
        self.json()["message"]
            .as_str()
            .unwrap_or_else(|| panic!("no message in {}", self.text()))
            .to_string()
    }
}

/// A reported suppression with its `expirationDate` lifted out, so a timestamp is compared
/// numerically and every other member member for member.
fn split_expiration(reported: &Value) -> (Option<f64>, Value) {
    let mut members = object(reported).clone();
    let expiration = members
        .remove(EXPIRATION_MEMBERS[0])
        .and_then(|value| value.as_f64());
    (expiration, Value::Object(members))
}

/// Require `reported` to be `expected` member for member, comparing the timestamp numerically.
fn assert_reports(case: &str, reported: &Value, expected: &Value) {
    let (reported_expiration, reported_members) = split_expiration(reported);
    let (expected_expiration, expected_members) = split_expiration(expected);
    assert_eq!(
        reported_expiration, expected_expiration,
        "case {case}: expected expirationDate {expected_expiration:?}, got {reported}"
    );
    assert_eq!(
        reported_members, expected_members,
        "case {case}: expected the record member for member, got {reported}"
    );
}

/// Require the record `reported` to state exactly ONE expiration alternative.
fn assert_one_alternative(case: &str, reported: &Value) {
    assert_eq!(
        expiration_definition(object(reported)),
        Some(true),
        "case {case}: expected a stored record to state exactly one expiration alternative, \
         got {reported}"
    );
}

/// RULE: an update writes member-wise over the record its pair addresses, so after any sequence
/// of updates the record carries, for each member, what the last call that stated it stated and
/// every part no call stated as the create left it — and what the reader reports is that record.
#[tokio::test]
async fn a_sequence_of_updates_accumulates_member_by_member() {
    let emulator = Emulator::new();

    for sequence in &sequences() {
        emulator.created(sequence).await;

        let mut model = Record::default();
        model.apply(&sequence.created);

        let pair = sequence.pair();
        let reported = emulator.read(sequence).await;
        assert_reports(sequence.case, &reported, &model.reported_with(&pair));
        assert_one_alternative(sequence.case, &reported);

        for (index, stated) in sequence.steps.iter().enumerate() {
            let case = format!("{} / step {index}", sequence.case);
            let accepted = expiration_definition(object(stated)).is_none_or(|one| one);
            let reply = emulator.update(&sequence.update_body(stated)).await;

            if accepted {
                assert_eq!(
                    reply.status,
                    200,
                    "case {case}: expected UpdateAuditSuppression to answer 200 for {stated}, \
                     got {} body {}",
                    reply.status,
                    reply.text()
                );
                model.apply(stated);
            } else {
                // A step that defines no expiration is refused, and a refused step writes none
                // of the members it carried: the model is left exactly as it was.
                assert_eq!(
                    reply.status,
                    400,
                    "case {case}: expected 400 for the expiration definition {stated}, got {} \
                     body {}",
                    reply.status,
                    reply.text()
                );
                assert_eq!(
                    reply.error_code(),
                    "InvalidRequestException",
                    "case {case}: expected InvalidRequestException, got {}",
                    reply.text()
                );
                assert_eq!(
                    reply.error_message(),
                    UNDEFINED_EXPIRATION_MESSAGE,
                    "case {case}: expected this service's expiration sentence, got {:?}",
                    reply.error_message()
                );
            }

            let reported = emulator.read(sequence).await;
            assert_reports(&case, &reported, &model.reported_with(&pair));
            assert_one_alternative(&case, &reported);

            // Reading a suppression changes nothing a later caller sees.
            let again = emulator.read(sequence).await;
            assert_eq!(
                again, reported,
                "case {case}: expected two reads of one suppression to report one record"
            );
        }
    }
}

/// RULE: an update replaces only the members it states, so two updates that state DISJOINT
/// members leave the same record whichever order they are made in.
#[tokio::test]
async fn updates_of_disjoint_members_commute() {
    let emulator = Emulator::new();

    // The two calls touch disjoint parts of the record: one redefines the expiration, the other
    // the description.
    let first = json!({ "suppressIndefinitely": true });
    let second = json!({ "description": "written by the other call" });

    let orders: Vec<(&str, Vec<&Value>)> = vec![
        ("expiration then description", vec![&first, &second]),
        ("description then expiration", vec![&second, &first]),
    ];

    let mut records = Vec::new();
    for (index, (case, order)) in orders.into_iter().enumerate() {
        // Each order is driven over its OWN suppression, so neither sees the other's writes;
        // the two differ only in which resource they are about.
        let sequence = Sequence {
            case,
            check_name: "DEVICE_CERTIFICATE_AGE_CHECK",
            identifier: json!({ "clientId": format!("sensor-{index}") }),
            created: json!({ "expirationDate": 1_900_000_000_i64, "description": "as created" }),
            steps: Vec::new(),
        };
        emulator.created(&sequence).await;

        for stated in order {
            let reply = emulator.update(&sequence.update_body(stated)).await;
            assert_eq!(
                reply.status,
                200,
                "case {case}: expected UpdateAuditSuppression to answer 200 for {stated}, got {} \
                 body {}",
                reply.status,
                reply.text()
            );
        }

        let reported = emulator.read(&sequence).await;
        assert_one_alternative(case, &reported);
        // The pair differs between the two orders by design, so what is compared is the record
        // beyond it.
        let mut members = object(&reported).clone();
        members.remove("checkName");
        members.remove("resourceIdentifier");
        records.push((case, Value::Object(members)));
    }

    let (first_case, first_record) = &records[0];
    let (second_case, second_record) = &records[1];
    assert_eq!(
        first_record, second_record,
        "case {first_case} vs {second_case}: expected disjoint updates to commute, got \
         {first_record} and {second_record}"
    );
}
