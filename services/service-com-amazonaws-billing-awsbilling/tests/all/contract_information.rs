// SPDX-License-Identifier: CC0-1.0

//! `GetContractInformation`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: a read that names a resource by ARN
//! answers from the ONE persisted record stored under that ARN, projected member
//! by member, and writes nothing — so the details this reports are the facts the
//! stored private pricing contract holds, an ARN of the caller's account that
//! nothing is stored under is the modeled 404, and an ARN of another account is
//! refused before the store is consulted at all.
//!
//! A private pricing contract is negotiated with Amazon Web Services outside
//! this API, so nothing in the emulator mints one: most cases below start from a
//! store holding none of the agreements the account is provisioned with and put
//! their own contracts in state directly (the same shared engine the router
//! hands every handler), the way the other contract-plane suites do, while the
//! last case asks a FRESH emulator and asserts the provisioned agreements
//! resolve too.
//!
//! The rows differ along everything the rule generalises over: the
//! classification (every value the model's `ContractType` enum declares, and
//! none at all), the width of the term (a single day, a year, a decade), how
//! many accounts are eligible to receive an investment (none, one, several),
//! whether the contract carries the one restriction the model's
//! `ContractRestriction` enum declares, and how many legal entities the contract
//! document names (none, one, a name of the longest length the modeled
//! `LegalEntity$legalEntityName` admits, and the ten the modeled `LegalEntities`
//! list admits at most).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    CONTRACT_RESTRICTION_VALUES, CONTRACT_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, contract_arn, PrivatePricingContract, ARN_NOT_FOUND_MESSAGE,
    CONTRACT_RESOURCE_TYPE, CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// A 12-digit account that is NOT the caller: the account whose contracts
/// belong to its own answer and to nobody else's.
const OTHER_ACCOUNT_ID: &str = "123456789012";

/// The longest legal entity name the modeled `LegalEntity$legalEntityName`
/// admits ("this value can be up to 256 characters", `length 1..256`).
const LEGAL_ENTITY_NAME_MAX_LEN: usize = 256;

/// The most legal entities the modeled `LegalEntities` list admits ("the list
/// contains at most 10 legal entities", `length max 10`).
const LEGAL_ENTITIES_MAX: usize = 10;

/// The longest resource id a contract ARN's `contract/<id>` segment admits: the
/// 70 free characters of the modeled `ArnString` pattern plus the alphanumeric
/// it must end on.
const RESOURCE_ID_MAX_LEN: usize = 71;

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state.
///
/// The agreements the store is provisioned with are dropped first: the cases
/// that record their own contracts assert the whole answer of the read against
/// the record their row stored.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = fresh_emulator();
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        state.lock().private_pricing_contracts.clear();
    }
    (router, engine)
}

/// The same router over a store left exactly as the emulator created it.
fn fresh_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one awsJson1_0 call and return its HTTP status and decoded body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AWSBilling.{operation}"))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/billing/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

/// One `GetContractInformation` call.
async fn get(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(router, "GetContractInformation", &json!({ "contractArn": arn })).await
}

/// The `__type` an awsJson error body carries, without its namespace prefix.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// An RFC 3339 UTC instant as the epoch seconds the modeled `Timestamp` carries
/// on the awsJson wire — read from the date text, so an expected bound is never
/// computed by the code under test.
fn secs(rfc3339: &str) -> f64 {
    DateTime::from_str(rfc3339, Format::DateTime)
        .unwrap_or_else(|error| panic!("{rfc3339:?} is an instant: {error}"))
        .as_secs_f64()
}

/// The same instant as the `SystemTime` the store holds.
fn at(rfc3339: &str) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs_f64(secs(rfc3339))
}

/// The contracts the store holds, ascending by ARN — the persisted records the
/// wire answers are compared against.
fn stored(engine: &Arc<engine::InMemoryEngine>) -> Vec<PrivatePricingContract> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state.private_pricing_contracts.values().cloned().collect()
}

/// Persist the contracts, asserting the store took each one.
fn record(engine: &Arc<engine::InMemoryEngine>, contracts: &[PrivatePricingContract]) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for contract in contracts {
        assert!(
            state.record_private_pricing_contract(contract.clone()),
            "the store must take the contract {:?}",
            contract.arn
        );
    }
}

/// The same ARN with the account segment replaced by `account_id`: the account
/// an ARN names is the fifth colon-separated segment, and it is what decides
/// whose contract the record is.
fn contract_arn_of(account_id: &str, contract_id: &str) -> String {
    let mine = contract_arn(contract_id);
    let mut segments: Vec<&str> = mine.split(':').collect();
    assert!(
        segments.len() > 5 && segments[4] == caller_account_id(),
        "a contract ARN names the caller's account in its fifth segment, got {mine:?}"
    );
    segments[4] = account_id;
    segments.join(":")
}

/// One row of the table: the facts of a contract the store is to hold, as its
/// agreement document states them.
struct Row {
    /// What the case is called in an assertion message.
    case: &'static str,
    /// The resource id its ARN carries.
    contract_id: &'static str,
    /// Its classification, or none at all — the model leaves it optional.
    contract_type: Option<&'static str>,
    /// The inclusive ends of its term.
    term_start: &'static str,
    term_end: &'static str,
    /// The accounts eligible to receive an investment under it.
    investment_accounts: &'static [&'static str],
    /// The restrictions recorded on it.
    contract_restrictions: &'static [&'static str],
    /// How many legal entities its document names; each name is derived from
    /// the row's own contract id, so no two rows share one.
    legal_entities: usize,
    /// Whether the last of those names is as long as the model admits.
    longest_legal_entity_name: bool,
}

/// The legal entity names the row's document carries.
fn legal_entities(row: &Row) -> Vec<String> {
    (0..row.legal_entities)
        .map(|index| {
            let name = format!("{} Holdings {index}", row.contract_id);
            if row.longest_legal_entity_name && index + 1 == row.legal_entities {
                // The longest name the modeled member admits, so the case
                // covers the published bound rather than a short name only.
                let mut longest = name.clone();
                longest.push_str(&"x".repeat(LEGAL_ENTITY_NAME_MAX_LEN.saturating_sub(name.len())));
                longest
            } else {
                name
            }
        })
        .collect()
}

/// The row as the store holds it.
fn held(row: &Row) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: contract_arn(row.contract_id),
        term_start: at(row.term_start),
        term_end: at(row.term_end),
        contract_type: row.contract_type.map(str::to_string),
        // The association the account holds is reported by `ListContracts`, not
        // by this read, so every row records a contract nobody associated.
        associated: false,
        last_associated_at: None,
        contract_document_id: format!("CTR-{}", row.contract_id),
        investment_accounts: row
            .investment_accounts
            .iter()
            .map(|account| (*account).to_string())
            .collect(),
        contract_restrictions: row
            .contract_restrictions
            .iter()
            .map(|restriction| (*restriction).to_string())
            .collect(),
        legal_entities: legal_entities(row),
    }
}

/// The table: one contract per combination of the facts the rule generalises
/// over. The classifications are the model's own (`CONTRACT_TYPE_VALUES`, from
/// `smithy_query(query="shape",shape="ContractType")`) and the restriction is
/// the one value `ContractRestriction` declares.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cross-service agreement over a decade",
            contract_id: "ppa-decade",
            contract_type: Some(CONTRACT_TYPE_VALUES[0]),
            term_start: "2020-01-01T00:00:00Z",
            term_end: "2029-12-31T23:59:59Z",
            investment_accounts: &["111122223333"],
            contract_restrictions: &[],
            legal_entities: 1,
            longest_legal_entity_name: false,
        },
        Row {
            case: "an agreement of one day naming no legal entity",
            contract_id: "ppa-one-day",
            contract_type: Some(CONTRACT_TYPE_VALUES[1]),
            term_start: "2024-02-29T00:00:00Z",
            term_end: "2024-02-29T23:59:59Z",
            investment_accounts: &[],
            contract_restrictions: &[],
            legal_entities: 0,
            longest_legal_entity_name: false,
        },
        Row {
            case: "a restricted agreement of one year with several investment accounts",
            contract_id: "ppa-restricted",
            contract_type: Some(CONTRACT_TYPE_VALUES[2]),
            term_start: "2025-01-01T00:00:00Z",
            term_end: "2025-12-31T23:59:59Z",
            investment_accounts: &["111122223333", "444455556666", "777788889999"],
            contract_restrictions: &[CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED],
            legal_entities: 2,
            longest_legal_entity_name: true,
        },
        Row {
            case: "an unclassified agreement naming as many legal entities as the model admits",
            contract_id: "ppa-unclassified",
            contract_type: None,
            term_start: "2023-07-01T00:00:00Z",
            term_end: "2026-06-30T23:59:59Z",
            investment_accounts: &["111122223333"],
            contract_restrictions: &[],
            legal_entities: LEGAL_ENTITIES_MAX,
            longest_legal_entity_name: false,
        },
    ]
}

/// The `privatePricingAddendum` of a successful answer, asserting the union
/// carries exactly that member and nothing else.
fn addendum(case: &str, body: &Value) -> Value {
    let contract = body
        .get("contract")
        .unwrap_or_else(|| panic!("case {case:?}: the required contract member is absent: {body}"));
    let members = contract
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected a union, got {contract}"));
    assert_eq!(
        members.keys().collect::<Vec<&String>>(),
        vec!["privatePricingAddendum"],
        "case {case:?}: expected exactly the private pricing addendum member, got {contract}"
    );
    contract["privatePricingAddendum"].clone()
}

/// Assert the reported addendum is the stored record, member by member.
fn assert_reports_record(case: &str, reported: &Value, contract: &PrivatePricingContract) {
    assert_eq!(
        reported["contractArn"].as_str(),
        Some(contract.arn.as_str()),
        "case {case:?}: expected the record's own ARN, got {reported}"
    );
    assert_eq!(
        reported["contractTerm"]["startDateInclusive"].as_f64(),
        Some(
            contract
                .term_start
                .duration_since(UNIX_EPOCH)
                .expect("the term start is after the epoch")
                .as_secs_f64()
        ),
        "case {case:?}: expected the record's inclusive term start, got {reported}"
    );
    assert_eq!(
        reported["contractTerm"]["endDateInclusive"].as_f64(),
        Some(
            contract
                .term_end
                .duration_since(UNIX_EPOCH)
                .expect("the term end is after the epoch")
                .as_secs_f64()
        ),
        "case {case:?}: expected the record's inclusive term end, got {reported}"
    );
    // The payer accounts eligible under the agreement are the account it
    // belongs to, which is the account its own ARN names.
    assert_eq!(
        reported["eligiblePayerAccounts"],
        json!(contract.eligible_payer_accounts()),
        "case {case:?}: expected the account the contract's ARN names, got {reported}"
    );
    assert_eq!(
        reported["investmentAccounts"],
        json!(contract.investment_accounts),
        "case {case:?}: expected the record's own investment accounts, got {reported}"
    );
    assert_eq!(
        reported["legalEntities"],
        json!(contract
            .legal_entities
            .iter()
            .map(|name| json!({ "legalEntityName": name }))
            .collect::<Vec<Value>>()),
        "case {case:?}: expected the legal entities the document names, in order, got {reported}"
    );
    // "An empty or absent value indicates that no restrictions apply", so a
    // contract carrying none reports the member as absent rather than empty.
    if contract.contract_restrictions.is_empty() {
        assert!(
            reported.get("contractRestrictions").is_none()
                || reported["contractRestrictions"].is_null(),
            "case {case:?}: a contract with no restriction carries no contractRestrictions, \
             got {reported}"
        );
    } else {
        assert_eq!(
            reported["contractRestrictions"],
            json!(contract.contract_restrictions),
            "case {case:?}: expected the record's own restrictions, got {reported}"
        );
        for restriction in &contract.contract_restrictions {
            assert!(
                CONTRACT_RESTRICTION_VALUES.contains(&restriction.as_str()),
                "case {case:?}: expected a restriction the model declares, got {restriction:?}"
            );
        }
    }
    // The id printed on the contract document is `@sensitive` and is not a
    // member of the addendum: no read discloses it.
    assert!(
        !serde_json::to_string(reported)
            .expect("the reported addendum serializes")
            .contains(&contract.contract_document_id),
        "case {case:?}: the id printed on the contract document must not be disclosed, \
         got {reported}"
    );
}

#[tokio::test]
async fn the_read_reports_the_stored_contract_member_by_member() {
    let (router, engine) = emulator();
    let table = rows();
    let contracts: Vec<PrivatePricingContract> = table.iter().map(held).collect();
    record(&engine, &contracts);
    let before = stored(&engine);

    for (row, contract) in table.iter().zip(contracts.iter()) {
        let case = row.case;
        let (status, body) = get(&router, &contract.arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for {:?}, got {status} {body}",
            contract.arn
        );
        let reported = addendum(case, &body);
        assert_reports_record(case, &reported, contract);

        // The read writes nothing: asked again, the emulator answers exactly
        // what it answered, and the store holds exactly what it held.
        let (status, again) = get(&router, &contract.arn).await;
        assert_eq!(
            (status, &again),
            (200, &body),
            "case {case:?}: a read must not change what a later caller sees"
        );
    }

    assert_eq!(
        stored(&engine),
        before,
        "the reads must leave the store exactly as they found it"
    );
}

#[tokio::test]
async fn an_own_account_arn_nothing_is_stored_under_is_refused_as_the_missing_contract() {
    let (router, engine) = emulator();
    // One contract IS stored, so the refusals below are about the ARN the
    // request named rather than about an empty store.
    let present = held(&rows()[0]);
    record(&engine, std::slice::from_ref(&present));
    let before = stored(&engine);

    // The ids differ along the characters the modeled ARN pattern admits and
    // along length, so no case is the recorded one with a different name only.
    // The longest is the 70 free characters the pattern admits plus the
    // alphanumeric it must end on
    // (`^arn:aws[a-z-]*:billing::[0-9]{12}:contract/[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]$`).
    let longest = format!("ppa-{}z", "0".repeat(RESOURCE_ID_MAX_LEN - 5));
    let absent = [
        ("a plain id", "ppa-nothing-stored".to_string()),
        (
            "an id of the admitted punctuation",
            "ppa_+=.@-nothing1".to_string(),
        ),
        ("a single-character id", "p".to_string()),
        ("an id as long as the pattern admits", longest),
    ];
    for (case, contract_id) in absent {
        let arn = contract_arn(&contract_id);
        let (status, body) = get(&router, &arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modeled 404 for {arn:?}, got {status} {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(ARN_NOT_FOUND_MESSAGE),
            "case {case:?}: expected the sentence the error class documents, got {body}"
        );
        assert_eq!(
            body["resourceId"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the refusal to name the ARN that resolved to nothing, \
             got {body}"
        );
        assert_eq!(
            body["resourceType"].as_str(),
            Some(CONTRACT_RESOURCE_TYPE),
            "case {case:?}: expected the refusal to name the contract resource, got {body}"
        );
    }

    // The contract that IS stored still answers, and no refusal recorded one.
    let (status, body) = get(&router, &present.arn).await;
    assert_eq!(
        status, 200,
        "case \"after the refusals\": expected the stored contract to answer, got {status} {body}"
    );
    assert_eq!(
        stored(&engine),
        before,
        "case \"after the refusals\": a refused read records no contract"
    );
}

#[tokio::test]
async fn an_arn_of_another_account_is_refused_before_the_store_is_consulted() {
    let (router, engine) = emulator();

    // A contract recorded under an ARN of ANOTHER account: the refusal below
    // cannot be coming from a lookup, and it must leave that record as it found
    // it.
    let foreign_id = "another-accounts-contract";
    let foreign = PrivatePricingContract {
        arn: contract_arn_of(OTHER_ACCOUNT_ID, foreign_id),
        ..held(&rows()[0])
    };
    record(&engine, std::slice::from_ref(&foreign));
    let before = stored(&engine);

    // The rows vary whether the account holds such a contract at all: the one
    // recorded above, and an ARN of the same foreign account nothing is stored
    // under. Both are refused the same way, which is what "before the store is
    // consulted" means.
    let cases = [
        ("a foreign ARN a contract is stored under", foreign.arn.clone()),
        (
            "a foreign ARN nothing is stored under",
            contract_arn_of(OTHER_ACCOUNT_ID, "nothing-stored-here"),
        ),
    ];
    for (case, arn) in cases {
        let (status, body) = get(&router, &arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected the modeled 403 for {arn:?}, got {status} {body}"
        );
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("GetContractInformation")
                    && message.contains(&arn)),
            "case {case:?}: expected a refusal naming the action and the resource, got {body}"
        );
    }

    assert_eq!(
        stored(&engine),
        before,
        "a refused read must leave another account's contract exactly as it found it"
    );
}

#[tokio::test]
async fn a_fresh_emulator_reports_each_provisioned_agreement_as_the_listing_does() {
    let (router, engine) = fresh_emulator();

    let provisioned = stored(&engine);
    assert!(
        !provisioned.is_empty(),
        "the account holds its negotiated agreements before its first call, so this case has an \
         ARN to read"
    );

    // What `ListContracts` reports for the same agreements: the two reads
    // project ONE record, so the facts both report must agree.
    let (status, listed) = call(&router, "ListContracts", &json!({})).await;
    assert_eq!(
        status, 200,
        "expected the listing to answer on a fresh emulator, got {status} {listed}"
    );
    let summaries = listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the required items member must be a list, got {listed}"))
        .clone();

    for contract in &provisioned {
        let case = contract.arn.as_str();
        let (status, body) = get(&router, &contract.arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a provisioned agreement's ARN to resolve, got {status} {body}"
        );
        let reported = addendum(case, &body);
        assert_reports_record(case, &reported, contract);
        assert!(
            !contract.legal_entities.is_empty(),
            "case {case:?}: a provisioned agreement names the legal entities on its document, \
             got {:?}",
            contract.legal_entities
        );

        let summary = summaries
            .iter()
            .find(|summary| summary["contractArn"].as_str() == Some(case))
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report it, got {listed}"));
        assert_eq!(
            reported["contractTerm"], summary["contractTerm"],
            "case {case:?}: both reads project one record's term, got {reported} and {summary}"
        );
        assert_eq!(
            reported["eligiblePayerAccounts"],
            json!(vec![caller_account_id()]),
            "case {case:?}: the caller is the payer account the listing reported it to, \
             got {reported}"
        );
    }
}
