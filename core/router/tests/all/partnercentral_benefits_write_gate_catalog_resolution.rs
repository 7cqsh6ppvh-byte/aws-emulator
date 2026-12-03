// SPDX-License-Identifier: CC0-1.0

//! The ONE catalog resolution a WRITING PartnerCentral Benefits operation goes through,
//! driven end to end over the wire through one operation per former hand-rolled copy.
//!
//! The rule under test: resolving the `Catalog` a request names and refusing a catalog the
//! service does not hold are ONE step per request, so a writing operation answers exactly
//! what its shared request gate
//! (`service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice`'s
//! `state::write_request_refusal`) built for that request — the 404 naming the catalog, or
//! the partner-entitlement denial of a request whose catalog resolved — and resolves the
//! catalog key no second time of its own.
//!
//! The rows span the class rather than one call: every writing operation that carried its
//! own second resolution of the same key (`SubmitBenefitApplication`,
//! `UpdateBenefitApplication`, `AmendBenefitApplication`, `CancelBenefitApplication`,
//! `RecallBenefitApplication`, `AssociateBenefitApplicationResource`,
//! `DisassociateBenefitApplicationResource`), crossed with several catalog names the
//! modelled `CatalogName` pattern admits (`^[A-Za-z0-9_-]+$`,
//! `smithy_query(query="shape",shape="CatalogName")`, which bounds the length not at all)
//! and no catalog answers to, and — on the other side of the rule — with every catalog the
//! service holds, at both entitlements.
//!
//! Every expected answer is read out of that one gate itself, against the live store this
//! suite's emulator runs on, so a change to what the gate builds changes what every row
//! must answer and no row can pass against a handler carrying its own copy of the lookup.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch` with `awsJson1_0` bodies,
//! `POST /` and `X-Amz-Target: PartnerCentralBenefitsService.<Operation>`, so what it pins
//! is the assembled emulator's HTTP behaviour rather than an internal helper.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    not_found_message, service_state, write_request_refusal, WriteRequestRefusal, CATALOG_KIND,
    SEEDED_CATALOGS,
};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// This service's sigv4 signing name, the 4th field of the credential scope the router
/// resolves the service from (the crate's `OPERATIONS.md`, "Wire protocol").
const SIGNING_NAME: &str = "partnercentral-benefits";

/// The `X-Amz-Target` prefix the service answers on (same source).
const TARGET_PREFIX: &str = "PartnerCentralBenefitsService";

/// The region every request below signs for.
const REGION: &str = "us-west-2";

/// The access key id every request below is signed with.
const ACCESS_KEY_ID: &str = "AKIDEXAMPLE";

/// The status the entitlement denial is served with, written out here rather than read
/// from the service's own constant so the value itself is under test. The shape's modelled
/// `@httpError` is 403 and the override is recorded behaviour, pinned on its own in the
/// service crate's `tests/all/entitlement_denial.rs`.
const DENIED_STATUS: u16 = 400;

/// An application identifier the modelled `BenefitApplicationIdentifier` admits
/// (`^(arn:.+|benappl-[0-9a-z]{14})$`) and no create ever minted: the rows are about the
/// CATALOG, which is resolved before any application inside one.
const APPLICATION: &str = "benappl-19740317abcd01";

/// A resource ARN the modelled `Arn` pattern admits, for the two association operations.
const RESOURCE_ARN: &str = "arn:aws:s3:::write-gate-resolution-probe";

/// One emulator holding this service, mounted the way the router mounts it.
struct Harness {
    router: MultiServiceRouter,
    /// The same engine the registered service holds, so the shared gate can be asked
    /// directly what it builds for a request this suite is about to send.
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    /// An emulator whose one account holds an active AWS partner benefit, so the
    /// entitlement half of the shared gate admits its requests.
    fn entitled() -> Self {
        Self::with_entitlement(true)
    }

    /// An emulator whose account holds NO active AWS partner benefit — the state the
    /// store starts in, and what every caller from the wire is.
    fn unentitled() -> Self {
        Self::with_entitlement(false)
    }

    fn with_entitlement(entitled: bool) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        if entitled {
            // The API models no partner registration, so an entitled account is recorded
            // in process here, through the shared engine.
            service_state(&*engine)
                .expect("the in-memory engine carries this service's state")
                .lock()
                .grant_partner_entitlement(engine::EMULATOR_ACCOUNT_ID);
        }
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// What the ONE shared write gate builds for a request naming `catalog`, read against
    /// this emulator's live store.
    fn gate(&self, catalog: &str) -> Option<WriteRequestRefusal> {
        write_request_refusal(&*self.engine, catalog)
    }

    /// The gate's catalog refusal for `catalog`, which every row of the missing-catalog
    /// table must answer with.
    fn missing_catalog_message(&self, case: &str, catalog: &str) -> String {
        match self.gate(catalog) {
            Some(WriteRequestRefusal::MissingCatalog(missing)) => missing.message,
            other => panic!(
                "case {case:?}: expected the shared gate to refuse the unheld catalog \
                 {catalog:?} as a missing catalog, got {other:?}"
            ),
        }
    }

    /// The gate's entitlement denial for `catalog`, which every row of the denial table
    /// must answer with.
    fn denial_message(&self, case: &str, catalog: &str) -> String {
        match self.gate(catalog) {
            Some(WriteRequestRefusal::NotEntitled(denied)) => denied.message,
            other => panic!(
                "case {case:?}: expected the shared gate to deny a request naming the held \
                 catalog {catalog:?}, got {other:?}"
            ),
        }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20261129/{REGION}/\
                     {SIGNING_NAME}/aws4_request, SignedHeaders=host;x-amz-target, \
                     Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// The message an error body carries, under the member name the model declares.
fn message_of(body: &Value) -> Option<String> {
    body.get("Message").and_then(Value::as_str).map(str::to_string)
}

/// One well-formed request per writing operation that used to resolve the catalog key a
/// second time, all naming `catalog`.
///
/// `token` distinguishes the rows that carry a `ClientToken`, so an idempotency record can
/// never stand in the way of the resolution under test; it is spelled with the characters
/// the strictest of the modelled token patterns admits (`^[a-zA-Z0-9-]{1,64}$`).
fn write_requests(catalog: &str, token: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "SubmitBenefitApplication",
            json!({ "Catalog": catalog, "Identifier": APPLICATION }),
        ),
        (
            "UpdateBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("update-{token}"),
                "Identifier": APPLICATION,
                "Revision": "1",
                "Name": "a write-gate resolution probe",
            }),
        ),
        (
            "AmendBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("amend-{token}"),
                "Identifier": APPLICATION,
                "Revision": "1",
                "AmendmentReason": "a write-gate resolution probe",
                "Amendments": [{ "FieldPath": "Name", "NewValue": "a probe" }],
            }),
        ),
        (
            "CancelBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("cancel-{token}"),
                "Identifier": APPLICATION,
                "Reason": "a write-gate resolution probe",
            }),
        ),
        (
            "RecallBenefitApplication",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("recall-{token}"),
                "Identifier": APPLICATION,
                "Reason": "a write-gate resolution probe",
            }),
        ),
        (
            "AssociateBenefitApplicationResource",
            json!({
                "Catalog": catalog,
                "BenefitApplicationIdentifier": APPLICATION,
                "ResourceArn": RESOURCE_ARN,
            }),
        ),
        (
            "DisassociateBenefitApplicationResource",
            json!({
                "Catalog": catalog,
                "BenefitApplicationIdentifier": APPLICATION,
                "ResourceArn": RESOURCE_ARN,
            }),
        ),
    ]
}

/// Catalog names this service holds no catalog for, each admitted by the modelled
/// `CatalogName` pattern: a hyphenated name, digits only, an underscored name, a single
/// character and a long one.
fn unheld_catalogs() -> Vec<(&'static str, String)> {
    vec![
        ("a hyphenated name", "held-by-no-catalog-19831121".to_string()),
        ("digits only", "86420864".to_string()),
        ("an underscored name", "held_by_no_catalog".to_string()),
        ("a single character", "w".to_string()),
        ("a long name", "y".repeat(513)),
    ]
}

/// Every writing operation answers a catalog this service does not hold with exactly the
/// 404 the ONE shared gate built for that request — so the lookup and the refusal it fails
/// with are a single step per request, whichever of those operations ran it.
#[tokio::test]
async fn every_write_operation_answers_the_refusal_the_shared_gate_builds() {
    let harness = Harness::entitled();
    for (index, (case, catalog)) in unheld_catalogs().into_iter().enumerate() {
        assert!(
            !SEEDED_CATALOGS.contains(&catalog.as_str()),
            "case {case:?}: {catalog:?} must name no catalog this service holds"
        );
        let expected = harness.missing_catalog_message(case, &catalog);
        for (operation, body) in &write_requests(&catalog, &format!("unheld-{index}")) {
            let (status, response) = harness.call(operation, body).await;
            assert_eq!(
                status, 404,
                "case {case:?} on {operation}: expected 404, got {status} with {response:?}"
            );
            assert_eq!(
                error_code(&response),
                "ResourceNotFoundException",
                "case {case:?} on {operation}: expected ResourceNotFoundException, got \
                 {response:?}"
            );
            let message = message_of(&response).unwrap_or_else(|| {
                panic!("case {case:?} on {operation}: the answer carries no message: {response:?}")
            });
            assert_eq!(
                message, expected,
                "case {case:?} on {operation}: expected the shared gate's refusal \
                 {expected:?}, got {message:?}"
            );
        }
    }
}

/// The gate's other branch, through the same operations: a request whose catalog resolved
/// and whose account holds no active AWS partner benefit is answered with exactly the
/// denial that one gate built — on every catalog the service holds.
#[tokio::test]
async fn every_write_operation_answers_the_denial_the_shared_gate_builds() {
    let harness = Harness::unentitled();
    for (index, catalog) in SEEDED_CATALOGS.iter().enumerate() {
        let expected = harness.denial_message(catalog, catalog);
        for (operation, body) in &write_requests(catalog, &format!("denied-{index}")) {
            let (status, response) = harness.call(operation, body).await;
            assert_eq!(
                status, DENIED_STATUS,
                "case {catalog:?} on {operation}: expected {DENIED_STATUS}, got {status} with \
                 {response:?}"
            );
            assert_eq!(
                error_code(&response),
                "AccessDeniedException",
                "case {catalog:?} on {operation}: expected AccessDeniedException, got \
                 {response:?}"
            );
            let message = message_of(&response).unwrap_or_else(|| {
                panic!(
                    "case {catalog:?} on {operation}: the answer carries no message: {response:?}"
                )
            });
            assert_eq!(
                message, expected,
                "case {catalog:?} on {operation}: expected the shared gate's denial \
                 {expected:?}, got {message:?}"
            );
        }
    }
}

/// The resolved side of the rule: for a catalog the service holds, the shared gate refuses
/// an entitled caller's request not at all, and every one of the same operations gets past
/// it — the answer is about the APPLICATION the request named, never the catalog and never
/// the entitlement.
#[tokio::test]
async fn a_catalog_the_shared_gate_resolved_is_reported_missing_by_no_write_operation() {
    let harness = Harness::entitled();
    for (index, catalog) in SEEDED_CATALOGS.iter().enumerate() {
        let refusal = harness.gate(catalog);
        assert!(
            refusal.is_none(),
            "case {catalog:?}: the shared gate must refuse no entitled request naming a \
             catalog this service holds, got {refusal:?}"
        );
        let forbidden = not_found_message(CATALOG_KIND, catalog);
        for (operation, body) in &write_requests(catalog, &format!("held-{index}")) {
            let (status, response) = harness.call(operation, body).await;
            let message = message_of(&response).unwrap_or_default();
            assert_ne!(
                message, forbidden,
                "case {catalog:?} on {operation}: a catalog the gate resolved must never be \
                 reported missing, got {status} with {response:?}"
            );
            assert_ne!(
                error_code(&response),
                "AccessDeniedException",
                "case {catalog:?} on {operation}: an entitled caller must not be denied, got \
                 {status} with {response:?}"
            );
        }
    }
}
