// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of WRITES over a DEVICE DEFENDER AUDIT SUPPRESSION:
//! `UpdateAuditSuppression`, how an expiration definition is read, and what a duplicate
//! create reports — each proved through the `DescribeAuditSuppression` reader.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name, `PATCH /audit/suppressions/update` for the
//! update as the model binds it — so what is asserted is what an AWS SDK client would see.
//!
//! The rules under test, none of them specific to one suppression:
//!
//! * an update writes over the record the PAIR `checkName` + `resourceIdentifier` addresses:
//!   every member it states replaces what the record carries, a member it does not state
//!   leaves that part as it was, and the reader reports the record as written — so an applied
//!   update is never lost;
//! * `expirationDate` and `suppressIndefinitely` are ONE definition stated in two
//!   alternatives, so a writer that states either states the whole definition (a suppression
//!   that now expires at an instant is no longer indefinite, and the other way round), and an
//!   update that states neither leaves the stored definition alone;
//! * a definition that is neither alternative — both members, or neither, the flag left unset
//!   counting as neither — is refused `InvalidRequestException` (400) with the service's fixed
//!   expiration sentence, and that definition is read BEFORE the pair is looked up, so a
//!   request that also names an unknown check is told about its expiration definition;
//! * a pair the account holds no suppression for is `ResourceNotFoundException` (404) to the
//!   update, never a create and never a hollow 200;
//! * the pair is a suppression's whole identity and neither half is a name on its own, so the
//!   409 a second create for one pair is refused with states BOTH halves: the check by name
//!   and the identifier as the JSON object of the members the request named.
//!
//! The rows span what those rules generalise over: which members an update states (each one
//! alone, several at once, and the alternatives swapped either way), which member of the
//! identifier names the resource (a flat one, several at once, a nested one), which audit
//! check the suppression is about, and the bounds of `AuditDescription`'s modelled 0..1000.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// What identifies a suppression, and the sentence a collision over one is stated in, live in
// the sibling module both suppression suites read them from.
use crate::audit_suppression_identity::already_exists_message;

/// The region this suite signs for.
const REGION: &str = "eu-west-2";

/// A certificate id of the modelled form: `CertificateId` is `length 64..64`,
/// `pattern ^(0x)?[a-fA-F0-9]+$`.
const DEVICE_CERTIFICATE_ID: &str =
    "1f2e3d4c5b6a79880f1e2d3c4b5a69780f1e2d3c4b5a69781f2e3d4c5b6a7988";

/// A second certificate id of that same form, for the CA certificate half of an identifier.
const CA_CERTIFICATE_ID: &str =
    "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

/// The sentence this service refuses an expiration definition that is neither alternative
/// with: wholly fixed text, naming the two alternatives and nothing of the request.
pub const UNDEFINED_EXPIRATION_MESSAGE: &str = "Definition for suppression's expiration in request \
     is invalid. Either set isSuppressIndefinitely flag to true or provide a valid expiration \
     date but not both.";

/// One row of the update table: a suppression as created, the members an update states, and
/// the record the reader has to report afterwards.
struct Row {
    /// The name this case is reported under.
    case: &'static str,
    /// The audit check whose findings the suppression filters out.
    check_name: &'static str,
    /// The `resourceIdentifier` the suppression is about.
    identifier: Value,
    /// The create's members beyond the pair and the token.
    created: Value,
    /// The members the update states.
    update: Value,
    /// What `DescribeAuditSuppression` has to report beyond the pair once the update applied.
    expected: Value,
}

/// `AuditDescription` is `length 0..1000`, so the longest description a writer may state is
/// 1000 characters; the rows cover that bound and the empty description at the other end.
fn longest_description() -> String {
    "d".repeat(1000)
}

/// The suppressions this suite creates, updates and reads back.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a description alone",
            check_name: "DEVICE_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "deviceCertificateId": DEVICE_CERTIFICATE_ID }),
            created: json!({ "suppressIndefinitely": true, "description": "as created" }),
            update: json!({ "description": "edited by the fleet team" }),
            expected: json!({
                "suppressIndefinitely": true,
                "description": "edited by the fleet team",
            }),
        },
        Row {
            case: "a description onto a suppression that carried none",
            check_name: "CA_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "caCertificateId": CA_CERTIFICATE_ID }),
            created: json!({ "expirationDate": 1_900_000_000_i64 }),
            update: json!({ "description": "first words about this suppression" }),
            expected: json!({
                "expirationDate": 1_900_000_000_i64,
                "description": "first words about this suppression",
            }),
        },
        Row {
            case: "an expiration date replacing the indefinite flag",
            check_name: "CONFLICTING_CLIENT_IDS_CHECK",
            identifier: json!({ "clientId": "shop-floor-sensor-7" }),
            created: json!({ "suppressIndefinitely": true, "description": "kept as it was" }),
            update: json!({ "expirationDate": 2_000_000_000_i64 }),
            expected: json!({
                "expirationDate": 2_000_000_000_i64,
                "description": "kept as it was",
            }),
        },
        Row {
            case: "the indefinite flag replacing an expiration date",
            check_name: "LOGGING_DISABLED_CHECK",
            identifier: json!({ "account": "000000000000" }),
            created: json!({
                "expirationDate": 1_900_000_000_i64,
                "description": "kept as it was",
            }),
            update: json!({ "suppressIndefinitely": true }),
            expected: json!({
                "suppressIndefinitely": true,
                "description": "kept as it was",
            }),
        },
        Row {
            case: "a later expiration date replacing an earlier one",
            check_name: "IOT_POLICY_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({
                "policyVersionIdentifier": {
                    "policyName": "fleet-wide-publish",
                    "policyVersionId": "3",
                },
            }),
            created: json!({ "expirationDate": 1_900_000_000_i64 }),
            update: json!({
                "expirationDate": 2_100_000_000_i64,
                "suppressIndefinitely": false,
            }),
            expected: json!({
                "expirationDate": 2_100_000_000_i64,
                "suppressIndefinitely": false,
            }),
        },
        Row {
            case: "every mutable member at once",
            check_name: "DEVICE_CERTIFICATE_KEY_QUALITY_CHECK",
            identifier: json!({
                "deviceCertificateId": DEVICE_CERTIFICATE_ID,
                "caCertificateId": CA_CERTIFICATE_ID,
                "clientId": "gateway-1",
            }),
            created: json!({ "suppressIndefinitely": true, "description": "as created" }),
            update: json!({
                "expirationDate": 1_950_000_000_i64,
                "description": "edited in one call",
            }),
            expected: json!({
                "expirationDate": 1_950_000_000_i64,
                "description": "edited in one call",
            }),
        },
        Row {
            case: "an empty description, the low bound of AuditDescription",
            check_name: "INTERMEDIATE_CA_REVOKED_FOR_ACTIVE_DEVICE_CERTIFICATES_CHECK",
            identifier: json!({
                "issuerCertificateIdentifier": {
                    "issuerCertificateSubject": "CN=fleet intermediate, O=emulator",
                    "issuerId": "0a1b2c3d4e5f6071",
                },
            }),
            created: json!({ "suppressIndefinitely": true, "description": "as created" }),
            update: json!({ "description": "" }),
            expected: json!({ "suppressIndefinitely": true, "description": "" }),
        },
        Row {
            case: "the longest description AuditDescription allows",
            check_name: "IOT_ROLE_ALIAS_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({
                "roleAliasArn": "arn:aws:iot:eu-west-2:000000000000:rolealias/credential-alias",
            }),
            created: json!({ "suppressIndefinitely": true }),
            update: json!({ "description": longest_description() }),
            expected: json!({
                "suppressIndefinitely": true,
                "description": longest_description(),
            }),
        },
    ]
}

/// The case name as a `ClientRequestToken`: the model gives it
/// `pattern ^[a-zA-Z0-9-_]+$` and `length 1..64`, so anything else in the name becomes a
/// dash.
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
    format!("t-{sanitized}")
}

impl Row {
    /// The pair this row's suppression is addressed by.
    fn pair(&self) -> Map<String, Value> {
        let mut pair = Map::new();
        pair.insert("checkName".to_string(), json!(self.check_name));
        pair.insert("resourceIdentifier".to_string(), self.identifier.clone());
        pair
    }

    /// The create request body this row asks for.
    fn create_body(&self) -> Value {
        let mut body = self.pair();
        merge(&mut body, &self.created);
        body.insert("clientRequestToken".to_string(), json!(token_of(self.case)));
        Value::Object(body)
    }

    /// The update request body this row states.
    fn update_body(&self) -> Value {
        let mut body = self.pair();
        merge(&mut body, &self.update);
        Value::Object(body)
    }

    /// The describe request body addressing this row's suppression: the pair alone.
    fn lookup(&self) -> Value {
        Value::Object(self.pair())
    }

    /// What `DescribeAuditSuppression` has to report once the update applied: the pair plus
    /// the row's expected members.
    fn expected_description(&self) -> Value {
        let mut expected = self.pair();
        merge(&mut expected, &self.expected);
        Value::Object(expected)
    }
}

/// Copy every member of `members` into `body`.
fn merge(body: &mut Map<String, Value>, members: &Value) {
    for (name, value) in members
        .as_object()
        .unwrap_or_else(|| panic!("expected an object of members, got {members}"))
    {
        body.insert(name.clone(), value.clone());
    }
}

/// How this service states that a pair names no audit suppression this account holds.
fn not_found_message(check_name: &str) -> String {
    format!("Resource checkName={check_name} was not found")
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
            // The credential scope names the `iot` signing name the model's
            // `aws.auth#sigv4` trait declares, which is what routes the request.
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

    /// Create `row`'s suppression and require it to succeed.
    async fn created(&self, row: &Row) {
        let reply = self.create(&row.create_body()).await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected CreateAuditSuppression to answer 200, got {} body {}",
            row.case,
            reply.status,
            reply.text()
        );
    }

    /// Read `row`'s suppression back, answering what the reader reports.
    async fn read(&self, row: &Row) -> Value {
        let reply = self.describe(&row.lookup()).await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected DescribeAuditSuppression to answer 200, got {} body {}",
            row.case,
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
fn split_expiration(case: &str, reported: &Value) -> (Option<f64>, Value) {
    let mut members = reported
        .as_object()
        .unwrap_or_else(|| panic!("case {case}: expected an object, got {reported}"))
        .clone();
    let expiration = members.remove("expirationDate").and_then(|value| value.as_f64());
    (expiration, Value::Object(members))
}

/// Require `reported` to be the record `row` expects, comparing the timestamp numerically.
fn assert_reports(case: &str, reported: &Value, expected: &Value) {
    let (reported_expiration, reported_members) = split_expiration(case, reported);
    let (expected_expiration, expected_members) = split_expiration(case, expected);
    assert_eq!(
        reported_expiration, expected_expiration,
        "case {case}: expected expirationDate {expected_expiration:?}, got {reported}"
    );
    assert_eq!(
        reported_members, expected_members,
        "case {case}: expected the record member for member, got {reported}"
    );
}

/// RULE: an update writes every member it states over the record the pair addresses, leaves a
/// member it does not state as it was, and the reader reports the record as written.
#[tokio::test]
async fn an_applied_update_is_reflected_by_the_reader() {
    let emulator = Emulator::new();

    for row in rows() {
        emulator.created(&row).await;

        let applied = emulator.update(&row.update_body()).await;
        assert_eq!(
            applied.status, 200,
            "case {}: expected UpdateAuditSuppression to answer 200, got {} body {}",
            row.case,
            applied.status,
            applied.text()
        );

        let reported = emulator.read(&row).await;
        assert_reports(row.case, &reported, &row.expected_description());

        // Reading it again reports the written record, and applying the same update again
        // leaves it exactly there: the write is over the record the pair addresses.
        let again = emulator.read(&row).await;
        assert_eq!(
            again, reported,
            "case {}: expected two reads of one suppression to report one record",
            row.case
        );
        let repeated = emulator.update(&row.update_body()).await;
        assert_eq!(
            repeated.status, 200,
            "case {}: expected a repeated update to answer 200, got {} body {}",
            row.case,
            repeated.status,
            repeated.text()
        );
        assert_reports(row.case, &emulator.read(&row).await, &row.expected_description());
    }
}

/// RULE: an update writes over the ONE record its pair addresses, so every other suppression
/// the account holds is the record it was.
#[tokio::test]
async fn an_update_leaves_other_suppressions_alone() {
    let emulator = Emulator::new();
    let table = rows();

    for row in &table {
        emulator.created(row).await;
    }

    for updated in &table {
        let before: Vec<Value> = {
            let mut records = Vec::new();
            for row in &table {
                records.push(emulator.read(row).await);
            }
            records
        };
        let applied = emulator.update(&updated.update_body()).await;
        assert_eq!(
            applied.status, 200,
            "case {}: expected UpdateAuditSuppression to answer 200, got {} body {}",
            updated.case,
            applied.status,
            applied.text()
        );

        for (index, row) in table.iter().enumerate() {
            let reported = emulator.read(row).await;
            if row.case == updated.case {
                assert_reports(row.case, &reported, &row.expected_description());
            } else {
                assert_eq!(
                    reported, before[index],
                    "case {}: expected the update of {} to leave this suppression alone",
                    row.case, updated.case
                );
            }
        }
    }
}

/// RULE: a pair the account holds no suppression for is a not-found to the update — it never
/// creates one and never answers a hollow 200.
#[tokio::test]
async fn an_update_of_a_pair_with_no_suppression_is_not_found() {
    let emulator = Emulator::new();

    // One suppression exists; each case addresses a pair that is not it: the same check over
    // another resource, another check over the same resource, and a pair nothing created.
    let present = json!({
        "checkName": "LOGGING_DISABLED_CHECK",
        "resourceIdentifier": { "account": "000000000000" },
        "suppressIndefinitely": true,
        "clientRequestToken": "update-not-found-setup",
    });
    let created = emulator.create(&present).await;
    assert_eq!(
        created.status, 200,
        "case setup: expected CreateAuditSuppression to answer 200, got {} body {}",
        created.status,
        created.text()
    );

    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "other-resource",
            "LOGGING_DISABLED_CHECK",
            json!({ "account": "000000000001" }),
        ),
        (
            "other-check",
            "DEVICE_CERTIFICATE_AGE_CHECK",
            json!({ "account": "000000000000" }),
        ),
        (
            "nothing-created",
            "REVOKED_CA_CERTIFICATE_STILL_ACTIVE_CHECK",
            json!({ "caCertificateId": CA_CERTIFICATE_ID }),
        ),
    ];

    for (case, check_name, identifier) in cases {
        let refused = emulator
            .update(&json!({
                "checkName": check_name,
                "resourceIdentifier": identifier.clone(),
                "description": "an update of nothing",
            }))
            .await;
        assert_eq!(
            refused.status, 404,
            "case {case}: expected 404 for a pair holding no suppression, got {} body {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {case}: expected ResourceNotFoundException, got {}",
            refused.text()
        );
        assert_eq!(
            refused.error_message(),
            not_found_message(check_name),
            "case {case}: expected this family's not-found sentence, got {:?}",
            refused.error_message()
        );

        // The refused update created nothing.
        let read = emulator
            .describe(&json!({
                "checkName": check_name,
                "resourceIdentifier": identifier,
            }))
            .await;
        assert_eq!(
            read.status, 404,
            "case {case}: expected the refused update to persist nothing, got {} body {}",
            read.status,
            read.text()
        );
    }
}

/// Every expiration definition that is neither alternative, with the name each case is
/// reported under: both members stated, neither stated, and the flag left unset alone.
fn undefined_expirations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "both alternatives",
            json!({ "expirationDate": 2_000_000_000_i64, "suppressIndefinitely": true }),
        ),
        ("neither alternative", json!({})),
        (
            "the flag left unset alone",
            json!({ "suppressIndefinitely": false }),
        ),
    ]
}

/// Every expiration definition that IS one alternative or the other.
fn defined_expirations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a date alone",
            json!({ "expirationDate": 2_000_000_000_i64 }),
        ),
        (
            "a date with the flag left unset",
            json!({ "expirationDate": 2_000_000_000_i64, "suppressIndefinitely": false }),
        ),
        ("the flag set", json!({ "suppressIndefinitely": true })),
    ]
}

/// RULE: a create whose expiration definition is neither alternative is refused with the
/// service's fixed expiration sentence, and persists nothing.
#[tokio::test]
async fn a_create_whose_expiration_definition_is_neither_alternative_is_refused() {
    let emulator = Emulator::new();

    for (case, expiration) in undefined_expirations() {
        let mut body = Map::new();
        body.insert("checkName".to_string(), json!("LOGGING_DISABLED_CHECK"));
        body.insert(
            "resourceIdentifier".to_string(),
            json!({ "clientId": format!("undefined-{}", case.replace(' ', "-")) }),
        );
        merge(&mut body, &expiration);
        body.insert(
            "clientRequestToken".to_string(),
            json!(format!("undefined-{}", case.replace(' ', "-"))),
        );
        let body = Value::Object(body);

        let refused = emulator.create(&body).await;
        assert_eq!(
            refused.status, 400,
            "case {case}: expected 400 for an expiration definition that is neither \
             alternative, got {} body {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused.error_code(),
            "InvalidRequestException",
            "case {case}: expected InvalidRequestException, got {}",
            refused.text()
        );
        assert_eq!(
            refused.error_message(),
            UNDEFINED_EXPIRATION_MESSAGE,
            "case {case}: expected the expiration sentence, got {:?}",
            refused.error_message()
        );

        let read = emulator
            .describe(&json!({
                "checkName": "LOGGING_DISABLED_CHECK",
                "resourceIdentifier": {
                    "clientId": format!("undefined-{}", case.replace(' ', "-")),
                },
            }))
            .await;
        assert_eq!(
            read.status, 404,
            "case {case}: expected the refused create to persist nothing, got {} body {}",
            read.status,
            read.text()
        );
    }
}

/// RULE: a definition that IS one alternative or the other is accepted, and the reader reports
/// the definition the writer stated.
#[tokio::test]
async fn a_defined_expiration_is_accepted_and_reported() {
    let emulator = Emulator::new();

    for (case, expiration) in defined_expirations() {
        let identifier = json!({ "clientId": format!("defined-{}", case.replace(' ', "-")) });
        let mut body = Map::new();
        body.insert("checkName".to_string(), json!("CONFLICTING_CLIENT_IDS_CHECK"));
        body.insert("resourceIdentifier".to_string(), identifier.clone());
        merge(&mut body, &expiration);
        body.insert(
            "clientRequestToken".to_string(),
            json!(format!("defined-{}", case.replace(' ', "-"))),
        );

        let created = emulator.create(&Value::Object(body)).await;
        assert_eq!(
            created.status, 200,
            "case {case}: expected CreateAuditSuppression to answer 200, got {} body {}",
            created.status,
            created.text()
        );

        let read = emulator
            .describe(&json!({
                "checkName": "CONFLICTING_CLIENT_IDS_CHECK",
                "resourceIdentifier": identifier.clone(),
            }))
            .await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected DescribeAuditSuppression to answer 200, got {} body {}",
            read.status,
            read.text()
        );
        let mut expected = Map::new();
        expected.insert("checkName".to_string(), json!("CONFLICTING_CLIENT_IDS_CHECK"));
        expected.insert("resourceIdentifier".to_string(), identifier);
        merge(&mut expected, &expiration);
        assert_reports(case, &read.json(), &Value::Object(expected));
    }
}

/// RULE: an update whose expiration definition is neither alternative is refused with the same
/// sentence, and writes none of the members it carried.
#[tokio::test]
async fn an_update_whose_expiration_definition_is_neither_alternative_is_refused() {
    let emulator = Emulator::new();
    let row = &rows()[0];
    emulator.created(row).await;
    let stored = emulator.read(row).await;

    // "Neither alternative" is not the same as naming no expiration member at all, which an
    // update may do, so the cases here are the two that STATE a definition and the flag left
    // unset alone.
    for (case, expiration) in undefined_expirations() {
        if expiration.as_object().is_some_and(Map::is_empty) {
            continue;
        }
        let mut body = row.pair();
        merge(&mut body, &expiration);
        body.insert(
            "description".to_string(),
            json!("a description the refusal must not write"),
        );

        let refused = emulator.update(&Value::Object(body)).await;
        assert_eq!(
            refused.status, 400,
            "case {case}: expected 400 for an expiration definition that is neither \
             alternative, got {} body {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused.error_code(),
            "InvalidRequestException",
            "case {case}: expected InvalidRequestException, got {}",
            refused.text()
        );
        assert_eq!(
            refused.error_message(),
            UNDEFINED_EXPIRATION_MESSAGE,
            "case {case}: expected the expiration sentence, got {:?}",
            refused.error_message()
        );
        assert_eq!(
            emulator.read(row).await,
            stored,
            "case {case}: expected the refused update to leave the stored record alone"
        );
    }

    // An update that names NEITHER expiration member redefines nothing and leaves the stored
    // definition as it was.
    let mut body = row.pair();
    body.insert("description".to_string(), json!("only the description"));
    let applied = emulator.update(&Value::Object(body)).await;
    assert_eq!(
        applied.status, 200,
        "case no expiration member: expected 200, got {} body {}",
        applied.status,
        applied.text()
    );
    let mut expected = row.pair();
    expected.insert("suppressIndefinitely".to_string(), json!(true));
    expected.insert("description".to_string(), json!("only the description"));
    assert_reports(
        "no expiration member",
        &emulator.read(row).await,
        &Value::Object(expected),
    );
}

/// RULE: the expiration definition is a property of the request alone, so it is read BEFORE
/// the pair is looked up: a request that also names an unknown check is told about its
/// expiration definition, by the create and the update alike.
#[tokio::test]
async fn the_expiration_definition_is_read_before_the_pair() {
    let emulator = Emulator::new();

    // Each case names a check the catalog does not hold AND states an expiration definition
    // that is neither alternative.
    for check_name in ["NOT_A_REAL_CHECK", "logging_disabled_check", ""] {
        for (case, expiration) in undefined_expirations() {
            let identifier = json!({ "clientId": "ordering-device" });

            let mut create = Map::new();
            create.insert("checkName".to_string(), json!(check_name));
            create.insert("resourceIdentifier".to_string(), identifier.clone());
            merge(&mut create, &expiration);
            create.insert("clientRequestToken".to_string(), json!("ordering-token"));
            let refused = emulator.create(&Value::Object(create)).await;
            assert_eq!(
                refused.status, 400,
                "case {check_name:?}/{case}: expected 400, got {} body {}",
                refused.status,
                refused.text()
            );
            assert_eq!(
                refused.error_message(),
                UNDEFINED_EXPIRATION_MESSAGE,
                "case {check_name:?}/{case}: expected the expiration sentence rather than the \
                 check refusal, got {:?}",
                refused.error_message()
            );

            let mut update = Map::new();
            update.insert("checkName".to_string(), json!(check_name));
            update.insert("resourceIdentifier".to_string(), identifier);
            merge(&mut update, &expiration);
            if expiration.as_object().is_some_and(Map::is_empty) {
                // An update that states no expiration member states no definition, so this
                // one is about the check instead — the ordering case is the stated ones.
                continue;
            }
            let refused = emulator.update(&Value::Object(update)).await;
            assert_eq!(
                refused.status, 400,
                "case {check_name:?}/{case}: expected 400 from the update, got {} body {}",
                refused.status,
                refused.text()
            );
            assert_eq!(
                refused.error_message(),
                UNDEFINED_EXPIRATION_MESSAGE,
                "case {check_name:?}/{case}: expected the expiration sentence from the update, \
                 got {:?}",
                refused.error_message()
            );
        }
    }
}

/// RULE: the pair is a suppression's whole identity, so the 409 a second create for one pair
/// is refused with states BOTH halves of it — the check by name and the identifier as the JSON
/// object of the members the request named.
#[tokio::test]
async fn the_duplicate_refusal_states_both_halves_of_the_pair() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        emulator.created(&row).await;
        let stored = emulator.read(&row).await;

        // The repeat differs in every member BUT the pair — another definition, another
        // description and a token of its own — so what is refused is the identity.
        let mut repeat = row.pair();
        repeat.insert("suppressIndefinitely".to_string(), json!(true));
        repeat.insert(
            "description".to_string(),
            json!("a second create of the same pair"),
        );
        repeat.insert(
            "clientRequestToken".to_string(),
            json!(format!("repeat-{index}")),
        );

        let refused = emulator.create(&Value::Object(repeat)).await;
        assert_eq!(
            refused.status, 409,
            "case {}: expected 409 for a pair already suppressed, got {} body {}",
            row.case,
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused.error_code(),
            "ResourceAlreadyExistsException",
            "case {}: expected ResourceAlreadyExistsException, got {}",
            row.case,
            refused.text()
        );
        assert_eq!(
            refused.error_message(),
            already_exists_message(row.check_name, &row.identifier),
            "case {}: expected both halves of the pair in the refusal, got {:?}",
            row.case,
            refused.error_message()
        );
        assert_eq!(
            emulator.read(&row).await,
            stored,
            "case {}: expected the refused create to leave the stored record alone",
            row.case
        );
    }
}

/// RULE: the identifier half of the refusal is the one the REQUEST carried, so two resources
/// of one check are told apart by it.
#[tokio::test]
async fn the_duplicate_refusal_names_the_colliding_resource() {
    let emulator = Emulator::new();
    let check_name = "CONFLICTING_CLIENT_IDS_CHECK";

    // One check over several resources: each collision has to name its own resource.
    let identifiers = [
        json!({ "clientId": "device-a" }),
        json!({ "clientId": "device-b" }),
        json!({ "cognitoIdentityPoolId": "device-b" }),
        json!({
            "policyVersionIdentifier": { "policyName": "a-policy", "policyVersionId": "7" },
        }),
    ];

    for (index, identifier) in identifiers.iter().enumerate() {
        let created = emulator
            .create(&json!({
                "checkName": check_name,
                "resourceIdentifier": identifier.clone(),
                "suppressIndefinitely": true,
                "clientRequestToken": format!("colliding-{index}"),
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {index}: expected CreateAuditSuppression to answer 200, got {} body {}",
            created.status,
            created.text()
        );
    }

    for (index, identifier) in identifiers.iter().enumerate() {
        let refused = emulator
            .create(&json!({
                "checkName": check_name,
                "resourceIdentifier": identifier.clone(),
                "suppressIndefinitely": true,
                "clientRequestToken": format!("colliding-repeat-{index}"),
            }))
            .await;
        assert_eq!(
            refused.status, 409,
            "case {index}: expected 409, got {} body {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused.error_message(),
            already_exists_message(check_name, identifier),
            "case {index}: expected the colliding resource in the refusal, got {:?}",
            refused.error_message()
        );
    }
}
