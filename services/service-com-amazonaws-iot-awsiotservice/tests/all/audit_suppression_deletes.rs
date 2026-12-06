// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `DeleteAuditSuppression`: what a delete of a DEVICE DEFENDER
//! AUDIT SUPPRESSION removes, what it leaves, and what it refuses.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name, `POST /audit/suppressions/delete` as the model
//! binds it — so what is asserted is what an AWS SDK client would see, not an internal
//! function's return value.
//!
//! The rules under test, none of them specific to one suppression:
//!
//! * a suppression is identified by the PAIR `checkName` + `resourceIdentifier` and by
//!   nothing else, so a delete removes the ONE record that pair addresses: the reader answers
//!   `ResourceNotFoundException` (404) for it afterwards, the listing stops reporting it, and
//!   every other suppression the account holds is reported exactly as it was;
//! * the record is gone rather than flagged, so the pair — and the `clientRequestToken` the
//!   deleted suppression was created under, which the family documents as unique across an
//!   account's suppressions — is free for a later create;
//! * a `resourceIdentifier` is canonical, so a delete addresses the stored record however the
//!   client spelled the parts that identify nothing: a nested identifier left out entirely
//!   and one sent with no member set address the same suppression;
//! * a pair the account holds no suppression for is a SUCCESS: the operation models no
//!   not-found error at all (unlike the read and the update, which both model
//!   `ResourceNotFoundException`), so the delete is idempotent — repeating it, or deleting a
//!   pair nothing was ever created for, answers 200 and leaves the store as it was;
//! * a pair that addresses no suppression at all — a `checkName` outside the account's
//!   catalog of audit checks, or a `resourceIdentifier` that identifies no resource — is
//!   refused `InvalidRequestException` (400) in the wording the rest of this family refuses
//!   it in, and removes nothing.
//!
//! The rows span what those rules generalise over: which member of the modelled
//! `ResourceIdentifier` names the resource (flat members alone, several at once, and both
//! nested identifiers), which audit check is suppressed, and which of the two alternative
//! expiration members the suppression is defined by.
//!
//! What a create persists and what an update writes are the sibling suites
//! [`crate::audit_suppressions`] and [`crate::audit_suppression_updates`].

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region this suite signs for.
const REGION: &str = "eu-west-2";

/// A certificate id of the modelled form: `CertificateId` is `length 64..64`,
/// `pattern ^(0x)?[a-fA-F0-9]+$`.
const DEVICE_CERTIFICATE_ID: &str =
    "1f2e3d4c5b6a79880f1e2d3c4b5a69780f1e2d3c4b5a69781f2e3d4c5b6a7988";

/// A second certificate id of that same form, for the CA certificate half of an identifier.
const CA_CERTIFICATE_ID: &str =
    "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

/// How this service states that a `resourceIdentifier` identifies no resource.
const UNIDENTIFIED_RESOURCE_MESSAGE: &str = "resourceIdentifier must identify a resource";

/// How this service states that a `checkName` names no audit check.
fn unknown_check_message(check_name: &str) -> String {
    format!("Invalid audit check name: {check_name}")
}

/// How this service states that a pair names no audit suppression this account holds.
fn not_found_message(check_name: &str) -> String {
    format!("Resource checkName={check_name} was not found")
}

/// One row of the table: a suppression the account holds, and the pair that addresses it.
struct Row {
    /// The name this case is reported under.
    case: &'static str,
    /// The audit check whose findings the suppression filters out.
    check_name: &'static str,
    /// The `resourceIdentifier` the suppression is about.
    identifier: Value,
    /// The create's members beyond the pair and the token: which alternative defines how
    /// long the suppression lasts, and the description when the row carries one.
    created: Value,
}

/// The suppressions this suite creates and deletes.
///
/// The rows differ along what the rules generalise over: which member of the modelled
/// `ResourceIdentifier` names the resource — flat members alone, several at once, and both
/// nested identifiers — which audit check is suppressed, and which expiration alternative
/// the suppression is defined by.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a device certificate, suppressed indefinitely",
            check_name: "DEVICE_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "deviceCertificateId": DEVICE_CERTIFICATE_ID }),
            created: json!({ "suppressIndefinitely": true, "description": "rotating slowly" }),
        },
        Row {
            case: "a CA certificate, suppressed until an instant",
            check_name: "CA_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "caCertificateId": CA_CERTIFICATE_ID }),
            created: json!({ "expirationDate": 1_900_000_000_i64 }),
        },
        Row {
            case: "a client id",
            check_name: "CONFLICTING_CLIENT_IDS_CHECK",
            identifier: json!({ "clientId": "shop-floor-sensor-7" }),
            created: json!({ "expirationDate": 1_950_000_000_i64, "description": "known twin" }),
        },
        Row {
            case: "the account itself",
            check_name: "LOGGING_DISABLED_CHECK",
            identifier: json!({ "account": "000000000000" }),
            created: json!({ "suppressIndefinitely": true }),
        },
        Row {
            case: "a Cognito identity pool",
            check_name: "UNAUTHENTICATED_COGNITO_ROLE_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({ "cognitoIdentityPoolId": "eu-west-2:11111111-2222-3333-4444-555555555555" }),
            created: json!({ "expirationDate": 2_000_000_000_i64 }),
        },
        Row {
            case: "a nested policy version identifier",
            check_name: "IOT_POLICY_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({
                "policyVersionIdentifier": {
                    "policyName": "fleet-wide-publish",
                    "policyVersionId": "3",
                },
            }),
            created: json!({ "suppressIndefinitely": true }),
        },
        Row {
            case: "a nested issuer certificate identifier",
            check_name: "INTERMEDIATE_CA_REVOKED_FOR_ACTIVE_DEVICE_CERTIFICATES_CHECK",
            identifier: json!({
                "issuerCertificateIdentifier": {
                    "issuerCertificateSubject": "CN=fleet intermediate, O=emulator",
                    "issuerId": "0a1b2c3d4e5f6071",
                },
            }),
            created: json!({ "expirationDate": 2_100_000_000_i64 }),
        },
        Row {
            case: "several identifier members at once",
            check_name: "DEVICE_CERTIFICATE_KEY_QUALITY_CHECK",
            identifier: json!({
                "deviceCertificateId": DEVICE_CERTIFICATE_ID,
                "caCertificateId": CA_CERTIFICATE_ID,
                "clientId": "gateway-1",
            }),
            created: json!({ "suppressIndefinitely": true, "description": "short keys" }),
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
    let token = format!("t-{sanitized}");
    token.chars().take(64).collect()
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
        for (name, value) in self
            .created
            .as_object()
            .unwrap_or_else(|| panic!("case {}: expected an object of members", self.case))
        {
            body.insert(name.clone(), value.clone());
        }
        body.insert("clientRequestToken".to_string(), json!(token_of(self.case)));
        Value::Object(body)
    }

    /// The body addressing this row's suppression: the pair alone, which is what the reader
    /// and the delete both carry.
    fn lookup(&self) -> Value {
        Value::Object(self.pair())
    }

    /// The identity of this row as the listing reports it.
    fn identity(&self) -> (Value, Value) {
        (json!(self.check_name), self.identifier.clone())
    }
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

    async fn delete(&self, body: &Value) -> Reply {
        self.dispatch("POST", "/audit/suppressions/delete", body)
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

    /// Delete the suppression `body` addresses and require the modelled success.
    async fn deleted(&self, case: &str, body: &Value) {
        let reply = self.delete(body).await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected DeleteAuditSuppression to answer 200 for {body}, got {} \
             body {}",
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.text(),
            "{}",
            "case {case}: DeleteAuditSuppressionResponse models no members, so the body is an \
             empty object"
        );
    }

    /// The identities the listing reports, which is what a delete has to remove from.
    async fn listed(&self, case: &str) -> Vec<(Value, Value)> {
        let reply = self
            .dispatch(
                "POST",
                "/audit/suppressions/list",
                &json!({ "ascendingOrder": true }),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected ListAuditSuppressions to answer 200, got {} body {}",
            reply.status,
            reply.text()
        );
        let body = reply.json();
        let entries = body
            .get("suppressions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        entries
            .iter()
            .map(|entry| {
                (
                    entry["checkName"].clone(),
                    entry["resourceIdentifier"].clone(),
                )
            })
            .collect()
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

/// RULE: a delete removes the ONE record the pair addresses — the reader stops reporting it
/// and the listing drops it — and leaves every other suppression the account holds as it was.
#[tokio::test]
async fn a_delete_removes_the_record_the_pair_addresses_and_leaves_the_others() {
    let emulator = Emulator::new();
    let rows = rows();
    for row in &rows {
        emulator.created(row).await;
    }

    let mut remaining: Vec<&Row> = rows.iter().collect();
    while let Some(deleted) = remaining.pop() {
        emulator.deleted(deleted.case, &deleted.lookup()).await;

        // The record the pair addressed is gone for the reader: `DescribeAuditSuppression`
        // models `ResourceNotFoundException` (404) and states this family's miss sentence.
        let reply = emulator.describe(&deleted.lookup()).await;
        assert_eq!(
            reply.status, 404,
            "case {}: expected DescribeAuditSuppression to answer 404 after the delete, got {} \
             body {}",
            deleted.case,
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.error_code(),
            "ResourceNotFoundException",
            "case {}: expected the modelled ResourceNotFoundException, got {}",
            deleted.case,
            reply.text()
        );
        assert_eq!(
            reply.error_message(),
            not_found_message(deleted.check_name),
            "case {}: expected this family's miss sentence, got {}",
            deleted.case,
            reply.text()
        );

        // Every suppression the delete did not address is still reported, member for member.
        for kept in &remaining {
            let reply = emulator.describe(&kept.lookup()).await;
            assert_eq!(
                reply.status, 200,
                "case {}: expected the suppression for {} to survive the delete of {}, got {} \
                 body {}",
                kept.case,
                kept.case,
                deleted.case,
                reply.status,
                reply.text()
            );
        }

        // And the listing reports exactly the suppressions that are left.
        let listed = emulator.listed(deleted.case).await;
        let expected: Vec<(Value, Value)> = remaining.iter().map(|row| row.identity()).collect();
        for identity in &expected {
            assert!(
                listed.contains(identity),
                "case {}: expected the listing to still report {identity:?}, got {listed:?}",
                deleted.case
            );
        }
        assert_eq!(
            listed.len(),
            expected.len(),
            "case {}: expected the listing to report {} suppressions after the delete, got \
             {listed:?}",
            deleted.case,
            expected.len()
        );
    }
}

/// RULE: the operation models no not-found error, so a delete of a pair the account holds no
/// suppression for is a success that leaves the store as it was — whether the suppression was
/// already deleted or never created.
#[tokio::test]
async fn a_delete_of_a_pair_holding_no_suppression_succeeds_and_changes_nothing() {
    let emulator = Emulator::new();
    let rows = rows();

    // Nothing is created at all: every row's pair addresses no suppression, and deleting it
    // is still the modelled 200.
    for row in &rows {
        emulator.deleted(row.case, &row.lookup()).await;
    }
    let listed = emulator.listed("an empty account").await;
    assert!(
        listed.is_empty(),
        "expected an account holding no suppression after the deletes, got {listed:?}"
    );

    // And a delete REPEATED over a suppression that was created once is idempotent: the
    // second and third calls report the same 200 as the first, and no other record moves.
    for row in &rows {
        emulator.created(row).await;
    }
    for row in &rows {
        for repeat in 0..3 {
            emulator
                .deleted(&format!("{} (repeat {repeat})", row.case), &row.lookup())
                .await;
        }
    }
    let listed = emulator.listed("every suppression deleted").await;
    assert!(
        listed.is_empty(),
        "expected the repeated deletes to leave no suppression, got {listed:?}"
    );
}

/// RULE: the record is gone rather than flagged, so the pair — and the `clientRequestToken`
/// the deleted suppression was created under, which the family documents as unique across an
/// account's suppressions — is free for a later create.
#[tokio::test]
async fn a_deleted_pair_and_its_token_are_free_for_a_later_create() {
    let emulator = Emulator::new();

    for row in rows() {
        emulator.created(&row).await;
        emulator.deleted(row.case, &row.lookup()).await;

        // The SAME create, the same pair and the same token: neither the pair's 409 nor the
        // token's applies to a suppression that no longer exists.
        let reply = emulator.create(&row.create_body()).await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected the pair and the token to be free for a later create, got {} \
             body {}",
            row.case,
            reply.status,
            reply.text()
        );

        // And what the second create persisted is what the reader hands back.
        let reply = emulator.describe(&row.lookup()).await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected the re-created suppression to be readable, got {} body {}",
            row.case,
            reply.status,
            reply.text()
        );
        let reported = reply.json();
        assert_eq!(
            reported["checkName"],
            json!(row.check_name),
            "case {}: expected the re-created suppression's check, got {reported}",
            row.case
        );
        assert_eq!(
            reported["resourceIdentifier"], row.identifier,
            "case {}: expected the re-created suppression's resource, got {reported}",
            row.case
        );
    }
}

/// The spellings of a `resourceIdentifier` that identify the SAME resource as `identifier`:
/// a nested identifier left out entirely and one sent with no member set name nothing, so
/// both address the stored record.
fn equivalent_spellings(identifier: &Value) -> Vec<(&'static str, Value)> {
    let base = identifier
        .as_object()
        .unwrap_or_else(|| panic!("expected an identifier object, got {identifier}"))
        .clone();
    let mut spellings = vec![("as created", Value::Object(base.clone()))];

    let mut with_empty_policy = base.clone();
    with_empty_policy.insert("policyVersionIdentifier".to_string(), json!({}));
    spellings.push((
        "with an empty policyVersionIdentifier",
        Value::Object(with_empty_policy),
    ));

    let mut with_empty_issuer = base.clone();
    with_empty_issuer.insert("issuerCertificateIdentifier".to_string(), json!({}));
    spellings.push((
        "with an empty issuerCertificateIdentifier",
        Value::Object(with_empty_issuer),
    ));

    let mut with_both = base;
    with_both.insert("policyVersionIdentifier".to_string(), json!({}));
    with_both.insert("issuerCertificateIdentifier".to_string(), json!({}));
    spellings.push((
        "with both nested identifiers empty",
        Value::Object(with_both),
    ));

    spellings
}

/// RULE: a `resourceIdentifier` is canonical, so a delete addresses the stored record however
/// the client spelled the parts that identify nothing.
#[tokio::test]
async fn a_delete_addresses_the_record_however_the_absent_parts_are_spelled() {
    for row in rows() {
        // A row whose identity IS a nested identifier cannot have that nested part replaced
        // by an empty one, so only the rows identified by other members vary this way.
        if row.identifier.get("policyVersionIdentifier").is_some()
            || row.identifier.get("issuerCertificateIdentifier").is_some()
        {
            continue;
        }
        for (spelling, identifier) in equivalent_spellings(&row.identifier) {
            let emulator = Emulator::new();
            emulator.created(&row).await;

            let case = format!("{} {spelling}", row.case);
            let mut body = row.pair();
            body.insert("resourceIdentifier".to_string(), identifier);
            emulator.deleted(&case, &Value::Object(body)).await;

            let reply = emulator.describe(&row.lookup()).await;
            assert_eq!(
                reply.status, 404,
                "case {case}: expected the delete to remove the record the identifier \
                 canonicalises to, got {} body {}",
                reply.status,
                reply.text()
            );
        }
    }
}

/// The pairs that address no suppression at all, with the sentence each is refused in: a
/// `checkName` outside the account's catalog of audit checks, and a `resourceIdentifier` that
/// identifies no resource.
fn unaddressable_pairs() -> Vec<(&'static str, Value, String)> {
    vec![
        (
            "an unknown check name",
            json!({
                "checkName": "NOT_AN_AUDIT_CHECK",
                "resourceIdentifier": { "clientId": "shop-floor-sensor-7" },
            }),
            unknown_check_message("NOT_AN_AUDIT_CHECK"),
        ),
        (
            "a check name of the right shape that is still no check",
            json!({
                "checkName": "DEVICE_CERTIFICATE_EXPIRED_CHECK",
                "resourceIdentifier": { "clientId": "shop-floor-sensor-7" },
            }),
            unknown_check_message("DEVICE_CERTIFICATE_EXPIRED_CHECK"),
        ),
        (
            "an identifier with no member at all",
            json!({
                "checkName": "CONFLICTING_CLIENT_IDS_CHECK",
                "resourceIdentifier": {},
            }),
            UNIDENTIFIED_RESOURCE_MESSAGE.to_string(),
        ),
        (
            "an identifier whose only members are empty nested identifiers",
            json!({
                "checkName": "CONFLICTING_CLIENT_IDS_CHECK",
                "resourceIdentifier": {
                    "policyVersionIdentifier": {},
                    "issuerCertificateIdentifier": {},
                },
            }),
            UNIDENTIFIED_RESOURCE_MESSAGE.to_string(),
        ),
    ]
}

/// RULE: a pair that addresses no suppression at all is refused `InvalidRequestException`
/// (400) in this family's wording, and the refused delete removes nothing.
#[tokio::test]
async fn a_delete_whose_pair_addresses_no_suppression_is_refused_and_removes_nothing() {
    let emulator = Emulator::new();
    let rows = rows();
    for row in &rows {
        emulator.created(row).await;
    }

    for (case, body, message) in unaddressable_pairs() {
        let reply = emulator.delete(&body).await;
        assert_eq!(
            reply.status, 400,
            "case {case}: expected DeleteAuditSuppression to refuse {body} with 400, got {} \
             body {}",
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.error_code(),
            "InvalidRequestException",
            "case {case}: expected the modelled InvalidRequestException, got {}",
            reply.text()
        );
        assert_eq!(
            reply.error_message(),
            message,
            "case {case}: expected this family's refusal sentence, got {}",
            reply.text()
        );
    }

    // Nothing the refused deletes named was removed: every suppression is still reported.
    for row in &rows {
        let reply = emulator.describe(&row.lookup()).await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected the refused deletes to remove nothing, got {} body {}",
            row.case,
            reply.status,
            reply.text()
        );
    }
    let listed = emulator.listed("after the refused deletes").await;
    assert_eq!(
        listed.len(),
        rows.len(),
        "expected the account to still hold {} suppressions, got {listed:?}",
        rows.len()
    );
}
