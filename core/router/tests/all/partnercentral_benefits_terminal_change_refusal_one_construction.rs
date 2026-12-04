// SPDX-License-Identifier: CC0-1.0

//! The ONE construction of the terminal-application refusal, driven end to end over the
//! wire through one operation per former hand-rolled copy.
//!
//! The rule under test: a benefit application AWS has already finished with (a status in
//! `TERMINAL_STATUSES`) accepts no change to its stored record, whichever part of that
//! record the change names, and that refusal is the single `ConflictException` (HTTP 409)
//! that
//! `service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice`'s
//! `state::terminal_change_refusal` builds for the action the request carries — so the wire
//! answer of every operation applying the gate moves with that one helper and none of them
//! can test the status or word the refusal its own way.
//!
//! The rows span the class rather than one call: every operation that changes a stored
//! application and applies this gate — the four that each carried their own inline copy of
//! it (`CancelBenefitApplication`, `AmendBenefitApplication`,
//! `AssociateBenefitApplicationResource`, `DisassociateBenefitApplicationResource`) and the
//! two that already reached the helper (`TagResource`, `UntagResource`) — crossed with
//! every terminal status, in every catalog the service holds. The other side of the rule
//! has its own table: from every NON-terminal modelled status
//! (`BENEFIT_APPLICATION_STATUS_VALUES` minus `TERMINAL_STATUSES`, so neither row set can
//! drift from the model) the same gate refuses nothing and the same operations are served.
//!
//! Every expected message is read out of that one helper itself, against the live store
//! this suite's emulator runs on, so a change to what the helper builds changes what every
//! row must answer and no row can pass against a handler carrying its own copy of the gate.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch` with `awsJson1_0` bodies,
//! `POST /` and `X-Amz-Target: PartnerCentralBenefitsService.<Operation>`, so what it pins
//! is the assembled emulator's HTTP behaviour rather than an internal helper.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::ops::types::BENEFIT_APPLICATION_STATUS_VALUES;
use service_com_amazonaws_partnercentralbenefits_partnercentralbenefitsservice::state::{
    service_state, status_conflict_message, terminal_change_refusal, SEEDED_CATALOGS,
    STATUS_CANCELED, STATUS_IN_REVIEW, STATUS_PENDING_SUBMISSION, TERMINAL_STATUSES,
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

/// A resource ARN the modelled `Arn` pattern admits, for the two association operations.
const RESOURCE_ARN: &str = "arn:aws:s3:::terminal-change-refusal-probe";

/// The tag key every application below is created with, so the removal names a key the
/// stored record actually carries.
const TAG_KEY: &str = "env";

/// One emulator holding this service, mounted the way the router mounts it.
struct Harness {
    router: MultiServiceRouter,
    /// The same engine the registered service holds, so the shared gate can be asked
    /// directly what it builds for the stored application a row is about.
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    /// An emulator whose one account holds an active AWS partner benefit, so this
    /// service's entitlement gate admits its requests and every row reaches the status
    /// gate under test.
    fn entitled() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // The API models no partner registration, so an entitled account is recorded in
        // process here, through the shared engine.
        service_state(&*engine)
            .expect("the in-memory engine carries this service's state")
            .lock()
            .grant_partner_entitlement(engine::EMULATOR_ACCOUNT_ID);
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below
        // is not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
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
                    "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20261203/{REGION}/\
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

    /// Call one operation that must answer 200, and return its body.
    async fn ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, out) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation} to answer 200, got {status} with {out:?}"
        );
        out
    }

    /// The id of the first `ACTIVE` benefit of `catalog`, which every create applies for.
    async fn active_benefit(&self, case: &str, catalog: &str) -> String {
        let out = self
            .ok(case, "ListBenefits", &json!({ "Catalog": catalog }))
            .await;
        let summaries = out["BenefitSummaries"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: ListBenefits returned no list: {out:?}"))
            .clone();
        let active = summaries
            .into_iter()
            .find(|benefit| benefit["Status"] == json!("ACTIVE"))
            .unwrap_or_else(|| {
                panic!("case {case:?}: {catalog:?} holds no ACTIVE benefit: {out:?}")
            });
        text(case, &active, "Id")
    }

    /// Create one draft application in `catalog`, carrying one tag, and return its create
    /// response (which reports the `Id` and the `Arn` the rows address it by).
    async fn create(&self, case: &str, catalog: &str, token: &str) -> Value {
        let benefit = self.active_benefit(case, catalog).await;
        self.ok(
            case,
            "CreateBenefitApplication",
            &json!({
                "Catalog": catalog,
                "ClientToken": token,
                "BenefitIdentifier": benefit,
                "Name": "the application the one-construction gate is asserted on",
                "Tags": [{ "Key": TAG_KEY, "Value": "probe" }],
            }),
        )
        .await
    }

    /// Read one stored application back over the wire.
    async fn get(&self, case: &str, catalog: &str, identifier: &str) -> Value {
        self.ok(
            case,
            "GetBenefitApplication",
            &json!({ "Catalog": catalog, "Identifier": identifier }),
        )
        .await
    }

    /// Put one application into `status`, and assert the read reports it.
    ///
    /// The transition is made through the operation that produces it wherever this
    /// emulator has one — `SubmitBenefitApplication` for `IN_REVIEW`,
    /// `CancelBenefitApplication` for `CANCELED`. `ACTION_REQUIRED`, `APPROVED` and
    /// `REJECTED` are set by AWS's own review workflow and no modelled operation reaches
    /// them, so those rows are placed in the store after a real submission; the behaviour
    /// under test is still driven and asserted over the wire.
    async fn reach(&self, case: &str, catalog: &str, identifier: &str, status: &str, token: &str) {
        let submit = json!({ "Catalog": catalog, "Identifier": identifier });
        match status {
            STATUS_PENDING_SUBMISSION => {}
            STATUS_IN_REVIEW => {
                self.ok(case, "SubmitBenefitApplication", &submit).await;
            }
            STATUS_CANCELED => {
                self.ok(
                    case,
                    "CancelBenefitApplication",
                    &json!({
                        "Catalog": catalog,
                        "ClientToken": format!("reach-{token}"),
                        "Identifier": identifier,
                        "Reason": "withdrawn by the partner",
                    }),
                )
                .await;
            }
            other => {
                self.ok(case, "SubmitBenefitApplication", &submit).await;
                self.place_status(case, catalog, identifier, other);
            }
        }
        let placed = self.get(case, catalog, identifier).await;
        assert_eq!(
            placed["Status"],
            json!(status),
            "case {case:?}: expected the application to be {status}, got {placed:?}"
        );
    }

    /// Put one stored application into `status`, directly in the store.
    fn place_status(&self, case: &str, catalog: &str, identifier: &str, status: &str) {
        let state =
            service_state(&*self.engine).expect("the in-memory engine carries this service's state");
        let mut store = state.lock();
        let application = store
            .application_mut(catalog, identifier)
            .unwrap_or_else(|| panic!("case {case:?}: {identifier:?} names no stored application"));
        application.status = status.to_string();
    }

    /// What the ONE shared construction builds for a change named `action` to the stored
    /// application `identifier`, read against this emulator's live store — and `None`
    /// while that record still admits changes.
    fn gate(&self, case: &str, catalog: &str, identifier: &str, action: &str) -> Option<String> {
        let state =
            service_state(&*self.engine).expect("the in-memory engine carries this service's state");
        let store = state.lock();
        let application = store
            .require_application(catalog, identifier)
            .unwrap_or_else(|refusal| {
                panic!("case {case:?}: the store must hold {identifier:?}, got {refusal:?}")
            });
        terminal_change_refusal(application, action).map(|refusal| refusal.message)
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

/// The message an error body carries, under the member name this service's modelled
/// errors declare.
fn message_of(body: &Value) -> Option<String> {
    body.get("Message")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One member of a response body, as text.
fn text(case: &str, body: &Value, member: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no {member}: {body:?}"))
        .to_string()
}

/// One well-formed request per operation that applies the gate, each a change to the same
/// stored record, paired with the `action` word that operation refuses with.
///
/// These are the six operations that change a stored application's record: its status
/// (`CancelBenefitApplication`), its content (`AmendBenefitApplication`), the resources it
/// is linked to (`AssociateBenefitApplicationResource`,
/// `DisassociateBenefitApplicationResource`) and the tag set it carries (`TagResource`,
/// `UntagResource`) — the whole class the single construction serves.
///
/// `token` keeps every `ClientToken` distinct across rows, so an idempotency record can
/// never stand in the way of the gate under test, and is spelled with the characters the
/// strictest of the modelled token patterns admits (`^[a-zA-Z0-9-]{1,64}$`).
fn changing_requests(
    catalog: &str,
    identifier: &str,
    resource_arn: &str,
    revision: &str,
    token: &str,
) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "CancelBenefitApplication",
            "canceled",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("cancel-{token}"),
                "Identifier": identifier,
                "Reason": "a terminal-change probe",
            }),
        ),
        (
            "AmendBenefitApplication",
            "amended",
            json!({
                "Catalog": catalog,
                "ClientToken": format!("amend-{token}"),
                "Identifier": identifier,
                "Revision": revision,
                "AmendmentReason": "the partner corrected the application",
                "Amendments": [{ "FieldPath": "Name", "NewValue": "amended-value" }],
            }),
        ),
        (
            "AssociateBenefitApplicationResource",
            "associated with an AWS resource",
            json!({
                "Catalog": catalog,
                "BenefitApplicationIdentifier": identifier,
                "ResourceArn": RESOURCE_ARN,
            }),
        ),
        (
            "DisassociateBenefitApplicationResource",
            "disassociated from an AWS resource",
            json!({
                "Catalog": catalog,
                "BenefitApplicationIdentifier": identifier,
                "ResourceArn": RESOURCE_ARN,
            }),
        ),
        (
            "TagResource",
            "tagged",
            json!({
                "resourceArn": resource_arn,
                "tags": [{ "Key": TAG_KEY, "Value": "re-tagged" }],
            }),
        ),
        (
            "UntagResource",
            "untagged",
            json!({ "resourceArn": resource_arn, "tagKeys": [TAG_KEY] }),
        ),
    ]
}

/// The modelled statuses AWS has NOT finished with: every `BenefitApplicationStatus` the
/// model declares that `TERMINAL_STATUSES` does not name, so neither side's row set can
/// drift from the model.
fn live_statuses() -> Vec<&'static str> {
    BENEFIT_APPLICATION_STATUS_VALUES
        .iter()
        .copied()
        .filter(|status| !TERMINAL_STATUSES.contains(status))
        .collect()
}

/// Every operation that changes a stored application answers a terminal one with exactly
/// the refusal the ONE construction builds for that action — the four former inline copies
/// included — and persists nothing.
#[tokio::test]
async fn every_change_to_a_terminal_application_answers_the_one_constructions_refusal() {
    let harness = Harness::entitled();
    for (catalog_index, catalog) in SEEDED_CATALOGS.iter().enumerate() {
        for (status_index, status) in TERMINAL_STATUSES.iter().enumerate() {
            let row = format!("{catalog}, a {status} application");
            let token = format!("terminal-{catalog_index}-{status_index}");
            let created = harness.create(&row, catalog, &format!("seed-{token}")).await;
            let id = text(&row, &created, "Id");
            let arn = text(&row, &created, "Arn");
            harness.reach(&row, catalog, &id, status, &token).await;

            let before = harness.get(&row, catalog, &id).await;
            let revision = text(&row, &before, "Revision");
            for (operation, action, body) in
                changing_requests(catalog, &id, &arn, &revision, &token)
            {
                let case = format!("{row} on {operation}");
                let expected = harness.gate(&case, catalog, &id, action).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the one construction must refuse a change to a {status} \
                         application"
                    )
                });
                let (http, out) = harness.call(operation, &body).await;
                assert_eq!(
                    http, 409,
                    "case {case:?}: expected 409, got {http} with {out:?}"
                );
                assert_eq!(
                    error_code(&out),
                    "ConflictException",
                    "case {case:?}: expected ConflictException, got {out:?}"
                );
                let message = message_of(&out).unwrap_or_else(|| {
                    panic!("case {case:?}: the answer carries no message: {out:?}")
                });
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected the one construction's refusal {expected:?}, got \
                     {message:?}"
                );
                // The refusal states the status refusal of this service in its own
                // wording, which is where the `action` word lands.
                assert_eq!(
                    message,
                    status_conflict_message(&id, status, action),
                    "case {case:?}: the refusal must be worded as every status refusal of this \
                     service is, got {message:?}"
                );
            }

            let after = harness.get(&row, catalog, &id).await;
            assert_eq!(
                after, before,
                "case {row:?}: a refused change must persist nothing, got {after:?}"
            );
        }
    }
}

/// The other side of the rule: while AWS has not finished with the application the same
/// construction refuses nothing, and every one of the same operations is served — so the
/// gate cannot have widened past the statuses it is about.
///
/// Each row gets its own freshly created application, so one row's accepted change cannot
/// decide the next row's answer.
#[tokio::test]
async fn no_change_to_a_live_application_is_refused_by_the_one_construction() {
    let harness = Harness::entitled();
    let mut row_index = 0_usize;
    for catalog in SEEDED_CATALOGS {
        for status in live_statuses() {
            // The operation list is the table's own, so the two tests cannot span
            // different sets of operations.
            let operations: Vec<(&'static str, &'static str)> =
                changing_requests(catalog, "benappl-00000000000000", "arn", "1", "shape")
                    .into_iter()
                    .map(|(operation, action, _)| (operation, action))
                    .collect();
            for (operation, action) in operations {
                let row = format!("{catalog}, a {status} application on {operation}");
                let token = format!("live-{row_index}");
                row_index += 1;
                let created = harness.create(&row, catalog, &format!("seed-{token}")).await;
                let id = text(&row, &created, "Id");
                let arn = text(&row, &created, "Arn");
                harness.reach(&row, catalog, &id, status, &token).await;

                let refusal = harness.gate(&row, catalog, &id, action);
                assert!(
                    refusal.is_none(),
                    "case {row:?}: the one construction must refuse no change to an \
                     application this store still admits changes to, got {refusal:?}"
                );

                let revision = text(&row, &harness.get(&row, catalog, &id).await, "Revision");
                let body = changing_requests(catalog, &id, &arn, &revision, &token)
                    .into_iter()
                    .find(|(name, _, _)| *name == operation)
                    .map(|(_, _, body)| body)
                    .unwrap_or_else(|| panic!("case {row:?}: the table must hold {operation}"));
                let (http, out) = harness.call(operation, &body).await;
                let message = message_of(&out).unwrap_or_default();
                assert_ne!(
                    message,
                    status_conflict_message(&id, status, action),
                    "case {row:?}: a status the gate admits must never be refused as terminal, \
                     got {http} with {out:?}"
                );
                assert_eq!(
                    http, 200,
                    "case {row:?}: expected the change to be served, got {http} with {out:?}"
                );
            }
        }
    }
}
