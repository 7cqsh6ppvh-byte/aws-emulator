// SPDX-License-Identifier: CC0-1.0

//! The contract-plane refusals that name the caller, end to end over the
//! awsJson1_0 wire.
//!
//! One rule: a refusal this service composes by resolving the caller's identity
//! — which reaches ANOTHER service's store — is composed with no lock of this
//! service's own store held; the facts it is decided from are read under a guard
//! that is released again first. So while such a refusal is being composed,
//! every other caller of this service is still answered, and the refusal itself
//! is the modeled one, naming the principal the identity service reports.
//!
//! Both operations whose refusals are decided from a stored private pricing
//! contract are driven here — `AssociateContract` (the `contractDocumentId` the
//! request presents is not the one printed on the contract document) and
//! `CreateContractualInvestmentAttestation` (the same, and a contract whose
//! recorded restrictions block self-service attestations). The rows differ along
//! what the rule generalises over: the operation, which fact of the contract
//! refuses the request, and the form of the id the request presents (another
//! contract's, one nothing records, the contract's own in another case or with
//! trailing space, and the shortest and longest the member admits).

use std::sync::mpsc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    contract_arn, PrivatePricingContract, CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state::{
    ambient_identity, ComAmazonawsStsAwssecuritytokenservicev20110615State,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code};
use crate::private_pricing_contracts::{eligible, emulator, record};
use crate::rejection_fidelity::message;

/// The contract every row addresses, and the id printed on its document.
const CONTRACT_ID: &str = "ppa-contract-plane-2026";
const DOCUMENT_ID: &str = "CTR-4410073";

/// A second contract of the same account, carrying the one restriction the
/// model's `ContractRestriction` declares, and the id on ITS document.
const RESTRICTED_CONTRACT_ID: &str = "ppa-contract-plane-restricted";
const RESTRICTED_DOCUMENT_ID: &str = "CTR-4410074";

/// The reason both contract-plane handlers give for refusing an id that is not
/// the one printed on the contract document.
const DOCUMENT_MISMATCH: &str =
    "the contractDocumentId in the request does not match the contract document";

/// How long a wait for an answer is given before the test calls the request
/// unanswered. Generous on purpose: what is asserted is that a caller IS
/// answered while a refusal resolves the caller's identity, never how fast the
/// host runs.
const PATIENCE: Duration = Duration::from_secs(30);

/// The contracts every case is recorded against: the contract the rows address
/// and the restricted one.
fn contracts() -> Vec<PrivatePricingContract> {
    let mut held = eligible(
        CONTRACT_ID,
        "2026-01-01T00:00:00Z",
        "2027-12-31T23:59:59Z",
        Some("Cross-Service"),
    );
    held.contract_document_id = DOCUMENT_ID.to_string();
    let mut restricted = eligible(
        RESTRICTED_CONTRACT_ID,
        "2026-01-01T00:00:00Z",
        "2027-12-31T23:59:59Z",
        Some("Other"),
    );
    restricted.contract_document_id = RESTRICTED_DOCUMENT_ID.to_string();
    restricted.contract_restrictions =
        vec![CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED.to_string()];
    vec![held, restricted]
}

/// How a row builds its request from the contract ARN it addresses and the
/// contract document id it presents.
type RequestOf = fn(&str, &str) -> Value;

/// The two operations whose refusals are decided from a stored contract, each
/// with the smallest well-formed request that reaches that decision.
fn operations() -> [(&'static str, RequestOf); 2] {
    [
        ("AssociateContract", |arn, document_id| {
            json!({ "contractArn": arn, "contractDocumentId": document_id })
        }),
        (
            "CreateContractualInvestmentAttestation",
            |arn, document_id| {
                json!({
                    "contractArn": arn,
                    "contractDocumentId": document_id,
                    "investmentSummaryId": "summary-outcomes-2026",
                    "investmentId": "outcome-plain",
                    "approverDetails": {
                        "name": "Dana Reyes",
                        "title": "Chief Financial Officer",
                        "email": "dana.reyes@example.com",
                    },
                    "attestationDetails": {
                        "attestationValue": {
                            "attestationAmount": {
                                "currencyCode": "USD",
                                "currencyAmount": "2500.00",
                            },
                        },
                    },
                })
            },
        ),
    ]
}

/// The ids a request can present that are NOT the one printed on the contract
/// document, each in a form the member itself admits.
///
/// Source: the `contractDocumentId` member of `AssociateContract` and
/// `CreateContractualInvestmentAttestation` — `ContractDocumentId`, length
/// 1..36 — `smithy_query(query="operation", operation="AssociateContract")`. So
/// the shortest and the longest value the member admits are rows of their own,
/// beside ids that differ from the contract's only in case or in trailing
/// space.
fn presented_ids() -> Vec<(String, String)> {
    vec![
        (
            "another contract's document id".to_string(),
            RESTRICTED_DOCUMENT_ID.to_string(),
        ),
        (
            "an id nothing records".to_string(),
            "CTR-0000000".to_string(),
        ),
        (
            "the contract's own id in lower case".to_string(),
            DOCUMENT_ID.to_lowercase(),
        ),
        (
            "the contract's own id with a trailing space".to_string(),
            format!("{DOCUMENT_ID} "),
        ),
        (
            "the shortest id the member admits".to_string(),
            "7".to_string(),
        ),
        (
            "the longest id the member admits".to_string(),
            "C".repeat(36),
        ),
    ]
}

/// The refusal message both handlers compose: the principal the identity
/// service reports, the action, the resource and the reason.
fn refusal_message(caller: &str, operation: &str, arn: &str, because: &str) -> String {
    format!(
        "User: {caller} is not authorized to perform: billing:{operation} on resource: {arn} \
         because {because}"
    )
}

/// The reason the attestation refusal gives for a contract whose recorded
/// restrictions block self-service attestations.
fn restriction_reason() -> String {
    format!(
        "the contract restriction {CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED} blocks \
         self-service attestations on it"
    )
}

/// One refusal the experiment below drives: the request, the contract ARN it
/// names and the reason the refusal must give for it.
struct Row {
    case: String,
    operation: &'static str,
    request: Value,
    arn: String,
    because: String,
}

/// One call of the service made on a thread of its own.
///
/// A handler waiting for a store's lock blocks the thread it runs on, so the
/// thread making the assertions can never be the thread the request under test
/// runs on: each request gets its own thread and its own current-thread
/// runtime, and answers through a channel the assertions wait on with a
/// deadline.
struct InFlight {
    /// Signalled by the request's thread once it is running, so a case knows
    /// the call is on its way before it goes on.
    started: mpsc::Receiver<()>,
    /// The status and body the call was answered with.
    answered: mpsc::Receiver<(u16, Value)>,
}

/// Start `operation` on a thread of its own.
fn in_flight(router: &MultiServiceRouter, operation: &'static str, request: Value) -> InFlight {
    let (started_tx, started) = mpsc::channel();
    let (answered_tx, answered) = mpsc::channel();
    let router = router.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime for the request's own thread");
        let _ = started_tx.send(());
        let answer = runtime.block_on(call(&router, operation, &request));
        let _ = answered_tx.send(answer);
    });
    InFlight { started, answered }
}

#[tokio::test]
async fn an_id_that_is_not_the_contract_documents_is_refused_by_both_contract_plane_operations() {
    let (router, engine) = emulator();
    record(&engine, &contracts());
    // The identity the STS store answers `GetCallerIdentity` with for the
    // credentials this harness signs with — the principal the refusal names.
    let caller = ambient_identity().arn;
    let arn = contract_arn(CONTRACT_ID);

    for (operation, request_of) in operations() {
        for (presented_case, presented) in presented_ids() {
            let case = format!("{operation}: {presented_case}");
            let (status, body) = call(&router, operation, &request_of(&arn, &presented)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?}: expected the modeled 403 AccessDeniedException, got {status} \
                 {body:?}"
            );
            assert_eq!(
                message(&body),
                refusal_message(&caller, operation, &arn, DOCUMENT_MISMATCH),
                "case {case:?}: expected the refusal to name the caller the identity service \
                 reports, got {:?}",
                message(&body)
            );
            assert!(
                !message(&body).contains(DOCUMENT_ID),
                "case {case:?}: the id printed on the contract document is `@sensitive`, so the \
                 refusal echoes it nowhere, got {:?}",
                message(&body)
            );
        }
    }

    // The contract whose restrictions block self-service attestations refuses
    // the submission even when it presents the id printed on ITS document, so
    // the two refusals are decided from two different facts of the contract.
    let restricted_arn = contract_arn(RESTRICTED_CONTRACT_ID);
    let (_, request_of) = operations()[1];
    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &request_of(&restricted_arn, RESTRICTED_DOCUMENT_ID),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (403, "AccessDeniedException"),
        "case \"a contract whose restrictions block self-service attestations\": expected the \
         modeled 403, got {status} {body:?}"
    );
    assert_eq!(
        message(&body),
        refusal_message(
            &caller,
            "CreateContractualInvestmentAttestation",
            &restricted_arn,
            &restriction_reason()
        ),
        "case \"a contract whose restrictions block self-service attestations\": got {:?}",
        message(&body)
    );

    // What the refusals kept: no association was recorded and no attestation
    // was stored by any of them.
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        for contract in state.private_pricing_contracts.values() {
            assert!(
                !contract.associated && contract.last_associated_at.is_none(),
                "case \"after the refusals\": a refused call records no association, got \
                 {contract:?}"
            );
        }
        assert!(
            state.investment_attestations.is_empty(),
            "case \"after the refusals\": a refused submission stores no attestation, got {} \
             stored",
            state.investment_attestations.len()
        );
    }
}

#[tokio::test]
async fn an_absent_contract_arn_is_the_modeled_404_whatever_the_request_presents() {
    let (router, engine) = emulator();
    record(&engine, &contracts());
    // An own-account ARN this store holds no contract under: the answer is the
    // resource that did not resolve, never a refusal of the caller, so the
    // answer to an absent ARN does not depend on what the request presented.
    let absent = contract_arn("ppa-nothing-recorded");

    for (operation, request_of) in operations() {
        for (presented_case, presented) in presented_ids()
            .into_iter()
            .chain([("the contract's own id".to_string(), DOCUMENT_ID.to_string())])
        {
            let case = format!("{operation}: an absent ARN with {presented_case}");
            let (status, body) = call(&router, operation, &request_of(&absent, &presented)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?}: expected the modeled 404 ResourceNotFoundException, got {status} \
                 {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_id_printed_on_the_contract_document_is_admitted_by_both_operations() {
    let (router, engine) = emulator();
    record(&engine, &contracts());
    let arn = contract_arn(CONTRACT_ID);
    let [(_, associate), (_, submit)] = operations();

    // The association the contract's own id takes, proving the refusals above
    // are not a blanket one.
    let (status, body) = call(&router, "AssociateContract", &associate(&arn, DOCUMENT_ID)).await;
    assert_eq!(
        status, 200,
        "case \"the contract's own document id\": expected the association to be taken, got \
         {status} {body:?}"
    );

    // The submission presenting the contract's own id gets PAST the access
    // decision: what refuses it is the investment it names, which this contract
    // records none of — a 404 about that identifier, not a 403 about the
    // caller.
    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submit(&arn, DOCUMENT_ID),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "ResourceNotFoundException"),
        "case \"the contract's own document id\": the submission must pass the access decision \
         and be refused by the investment it names, got {status} {body:?}"
    );
}

#[test]
fn a_contract_plane_refusal_leaves_this_services_store_reachable_while_it_resolves_the_caller() {
    let (router, engine) = emulator();
    record(&engine, &contracts());
    let billing = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let sts = engine.state::<ComAmazonawsStsAwssecuritytokenservicev20110615State>();
    let caller = ambient_identity().arn;
    let arn = contract_arn(CONTRACT_ID);
    let restricted_arn = contract_arn(RESTRICTED_CONTRACT_ID);

    // Every contract-plane refusal that names the caller, one per thread: two
    // decided from the contract document id and one from the contract's
    // restrictions.
    let [(_, associate), (_, submit)] = operations();
    let rows = vec![
        Row {
            case: "AssociateContract with an id that is not the contract document's".to_string(),
            operation: "AssociateContract",
            request: associate(&arn, "CTR-0000000"),
            arn: arn.clone(),
            because: DOCUMENT_MISMATCH.to_string(),
        },
        Row {
            case: "CreateContractualInvestmentAttestation with an id that is not the contract \
                   document's"
                .to_string(),
            operation: "CreateContractualInvestmentAttestation",
            request: submit(&arn, "CTR-0000000"),
            arn: arn.clone(),
            because: DOCUMENT_MISMATCH.to_string(),
        },
        Row {
            case: "CreateContractualInvestmentAttestation against a contract that blocks \
                   self-service attestations"
                .to_string(),
            operation: "CreateContractualInvestmentAttestation",
            request: submit(&restricted_arn, RESTRICTED_DOCUMENT_ID),
            arn: restricted_arn.clone(),
            because: restriction_reason(),
        },
    ];

    // Each refusal and the read are driven once with NOTHING held first. Every
    // path a request walks is then warm — the schemas it deserializes through,
    // the store handles it resolves — so what the experiment below times is the
    // locks the handlers take and not the first walk of a code path.
    for row in &rows {
        let case = &row.case;
        let answered = in_flight(&router, row.operation, row.request.clone())
            .answered
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|error| panic!("case {case:?}: the warm-up is answered: {error}"));
        assert_eq!(
            answered.0, 403,
            "case {case:?}: the warm-up must walk the whole refusal, got {answered:?}"
        );
    }
    let warm_read = in_flight(&router, "ListContracts", json!({}))
        .answered
        .recv_timeout(PATIENCE)
        .expect("the warm-up read is answered");
    assert_eq!(
        warm_read.0, 200,
        "the warm-up read must be answered, got {warm_read:?}"
    );

    // This service's own store is held first, so every refusal below parks on
    // it rather than racing the read for it; the store of the service the
    // caller's identity is resolved from is held next, so a refusal that gets
    // past this service's store waits at that lookup — and waits there holding
    // whatever it still holds of this service's.
    let own_store = billing.lock();
    let flights: Vec<(Row, InFlight)> = rows
        .into_iter()
        .map(|row| {
            let flight = in_flight(&router, row.operation, row.request.clone());
            let case = &row.case;
            flight
                .started
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|error| panic!("case {case:?}: the request's thread runs: {error}"));
            (row, flight)
        })
        .collect();
    let identity_store = sts.lock();
    drop(own_store);

    // With every refusal on its way to that lookup, a plain read of THIS
    // service must still be answered: a refusal composed with this service's
    // own guard held would hold it until the identity lookup returned, and the
    // read would wait behind it. The reads are made one after another, each
    // taking and releasing the store, so a refusal that had not yet reached the
    // store when the first read was made has taken it well before the last.
    let reads: Vec<Result<(u16, Value), mpsc::RecvTimeoutError>> = (0..5)
        .map(|_| {
            in_flight(&router, "ListContracts", json!({}))
                .answered
                .recv_timeout(PATIENCE)
        })
        .collect();

    // Released, so every refusal can finish and no thread is left waiting —
    // whatever the reads above answered.
    drop(identity_store);
    let answers: Vec<(Row, (u16, Value))> = flights
        .into_iter()
        .map(|(row, flight)| {
            let case = &row.case;
            let answer = flight
                .answered
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|error| panic!("case {case:?}: the refusal is answered: {error}"));
            (row, answer)
        })
        .collect();

    for (index, read) in reads.iter().enumerate() {
        let case = format!("a read made while {} refusals resolve the caller", answers.len());
        let (status, body) = read.as_ref().unwrap_or_else(|error| {
            panic!(
                "case {case:?} (read {index}): expected this service to answer a read while a \
                 refusal resolves the caller's identity against another service's store, got \
                 {error}"
            )
        });
        assert_eq!(
            *status, 200,
            "case {case:?} (read {index}): expected HTTP 200, got {status} {body:?}"
        );
    }

    for (row, (status, body)) in &answers {
        let case = &row.case;
        assert_eq!(
            (*status, error_code(body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected the modeled 403 AccessDeniedException, got {status} {body:?}"
        );
        assert_eq!(
            message(body),
            refusal_message(&caller, row.operation, &row.arn, &row.because),
            "case {case:?}: expected the refusal composed after the guard was released, got {:?}",
            message(body)
        );
    }
}
