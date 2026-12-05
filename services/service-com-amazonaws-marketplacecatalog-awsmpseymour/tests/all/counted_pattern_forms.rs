// SPDX-License-Identifier: CC0-1.0

//! The details members whose target declares a COUNTED pattern, end to end over HTTP.
//!
//! One rule is under test: a details member the catalog reads to report it in an
//! `EntitySummary` member whose target declares a pattern with a counted repetition
//! (`^\d{12}$` for every account id, `^subauthz-[a-zA-Z0-9]{13}$` for an offer's
//! subsidiary authorization id) admits exactly that many characters of that class — so a
//! value of any other count is refused, whatever its length bound allows, and the count a
//! refusal quotes back is the count the catalog enforced.
//!
//! The same predicate is reached by the operation that WRITES such a value (the change
//! `StartChangeSet` applies) and by the one that REPORTS it (`ListEntities`), so every
//! case below asserts both: a change carrying a value outside the count fails its change
//! set with that member's `INVALID_VALUE`, and no page reports it; a change carrying a
//! value inside the count succeeds and its page reports exactly that value.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization. Nothing waits a
//! fixed span: each wait polls the service until the condition holds, under a generous
//! deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacecatalog_awsmpseymour::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The catalog every operation's `Catalog` member documents as its fixed value.
const CATALOG: &str = "AWSMarketplace";

/// A SigV4 credential scope naming this service's signing name (`aws-marketplace`), which
/// is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/aws-marketplace/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The `ErrorDetail$ErrorCode` the catalog reports for a details value it cannot read.
const INVALID_VALUE: &str = "INVALID_VALUE";

/// How long a poll may keep looking before the test gives up. Generous on purpose: the
/// condition is what is waited for, never a span.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks. Only ever slept INSIDE a poll loop.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The count every account-id member's pattern states, and the `@length(12, 12)` of the
/// shapes those members target.
const ACCOUNT_ID_DIGITS: usize = 12;

/// The summary members that report an account id, each with the details member it is read
/// from: read off the summaries that declare them (`smithy_query(query="shape",
/// shape="ResaleAuthorizationSummary,SubsidiaryAuthorizationSummary,\
/// OfferBuyerAccountsList")` — `@length(12, 12)` with a twelve-digit pattern on each, and
/// `OfferBuyerAccountsList`'s member carries the same contract inside a list of at most
/// 26).
///
/// `(entity type, details member, the pointer its page reports the member at, whether the
/// member is a LIST of such values)`.
const ACCOUNT_ID_MEMBERS: &[(&str, &str, &str, bool)] = &[
    (
        "ResaleAuthorization",
        "ManufacturerAccountId",
        "/ResaleAuthorizationSummary/ManufacturerAccountId",
        false,
    ),
    (
        "ResaleAuthorization",
        "ResellerAccountID",
        "/ResaleAuthorizationSummary/ResellerAccountID",
        false,
    ),
    (
        "ResaleAuthorization",
        "IssuerAccountId",
        "/ResaleAuthorizationSummary/IssuerAccountId",
        false,
    ),
    (
        "SubsidiaryAuthorization",
        "SubsidiaryAccountId",
        "/SubsidiaryAuthorizationSummary/SubsidiaryAccountId",
        false,
    ),
    ("Offer", "BuyerAccounts", "/OfferSummary/BuyerAccounts", true),
];

/// The values every account-id member is judged against: the count below, at and past the
/// twelve its pattern states, and values of exactly twelve characters that are not twelve
/// ASCII digits.
///
/// `(case, the value a change carries, whether the member's pattern admits it)`.
const ACCOUNT_ID_VALUES: &[(&str, &str, bool)] = &[
    ("no characters at all", "", false),
    ("one digit", "1", false),
    ("eleven digits, one below the count", "11112222333", false),
    ("twelve digits", "111122223333", true),
    ("twelve other digits", "000000000000", true),
    ("thirteen digits, one past the count", "1111222233334", false),
    ("twice twelve digits", "111122223333444455556666", false),
    ("twelve characters, the last a letter", "77778888999a", false),
    ("twelve characters, one of them a space", "7777 8889999", false),
    ("twelve digits that are not ASCII", "١١١١٢٢٢٢٣٣٣٣", false),
];

/// The values `OfferSummary$SubsidiaryAuthorizationId` is judged against: the prefix
/// `OfferSubsidiaryAuthorizationIdString`'s `^subauthz-[a-zA-Z0-9]{13}$` requires followed
/// by a count below, at and past the thirteen that pattern states, a run of the right
/// count carrying a character outside the class, and the right count without the prefix.
///
/// `(case, the value a change carries, whether the member's pattern admits it)`.
const SUBSIDIARY_AUTHORIZATION_IDS: &[(&str, &str, bool)] = &[
    (
        "the prefix and thirteen alphanumerics",
        "subauthz-abc123def456g",
        true,
    ),
    (
        "the prefix and thirteen other alphanumerics",
        "subauthz-0000000000000",
        true,
    ),
    (
        "the prefix and twelve alphanumerics, one below the count",
        "subauthz-abc123def456",
        false,
    ),
    (
        "the prefix and fourteen alphanumerics, one past the count",
        "subauthz-abc123def456gh",
        false,
    ),
    (
        "the prefix and thirteen characters, one of them a hyphen",
        "subauthz-abc123def-56g",
        false,
    ),
    (
        "thirteen alphanumerics without the prefix",
        "abc123def456g",
        false,
    ),
];

/// One case: the details member under test, the value a change carries at it, and whether
/// the counted pattern of the summary member that reports it admits that value.
struct Case {
    label: String,
    entity_type: &'static str,
    member: &'static str,
    pointer: &'static str,
    list: bool,
    value: &'static str,
    admitted: bool,
}

impl Case {
    /// The details one change carries: the member under test alone, as the value itself or
    /// as the one-value list a list member holds.
    fn details(&self) -> Value {
        let held = if self.list {
            json!([self.value])
        } else {
            json!(self.value)
        };
        json!({self.member: held})
    }

    /// What a page reporting this value has to carry at [`Case::pointer`].
    fn reported(&self) -> Value {
        if self.list {
            json!([self.value])
        } else {
            json!(self.value)
        }
    }
}

/// The change type that CREATES an entity of `entity_type`, as the catalog's change-type
/// catalogue names it.
fn create_change_type(entity_type: &str) -> &'static str {
    match entity_type {
        "Offer" => "CreateOffer",
        "ResaleAuthorization" => "CreateResaleAuthorization",
        _ => "CreateProduct",
    }
}

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The string at `pointer`, or the empty string.
    fn text(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The array at `pointer`, or an empty one.
    fn list(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "catalog.marketplace.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// Start the one change `case` describes, and answer the change set id it was accepted
/// under: whether the value is one the member may hold is decided by APPLYING the change,
/// so the request itself is accepted either way.
async fn start(router: &MultiServiceRouter, case: &Case) -> String {
    let started = call(
        router,
        "POST",
        "/StartChangeSet",
        Some(json!({
            "Catalog": CATALOG,
            "ChangeSet": [{
                "ChangeType": create_change_type(case.entity_type),
                "Entity": {"Type": format!("{}@1.0", case.entity_type)},
                "DetailsDocument": case.details(),
            }],
        })),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "case {:?}: content only applying can judge must be accepted, got {} with {:?}",
        case.label, started.status, started.body
    );
    started.text("/ChangeSetId")
}

/// Read change set `id` until the clock has carried it to a terminal status, and answer
/// that description. The wait is for the CONDITION, bounded by a deadline generous enough
/// for a loaded machine.
async fn poll_until_terminal(router: &MultiServiceRouter, label: &str, id: &str) -> Answer {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let described = call(
            router,
            "GET",
            &format!("/DescribeChangeSet?catalog={CATALOG}&changeSetId={id}"),
            None,
        )
        .await;
        let status = described.text("/Status");
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status.as_str()) {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {label:?}: change set {id} must reach a terminal status, last reported \
             {status:?}"
        );
        std::thread::sleep(POLL_PAUSE);
    }
}

/// The summaries `ListEntities` serves for `entity_type`.
async fn summaries(router: &MultiServiceRouter, entity_type: &str) -> Vec<Value> {
    let listed = call(
        router,
        "POST",
        "/ListEntities",
        Some(json!({"Catalog": CATALOG, "EntityType": entity_type, "MaxResults": 50})),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "listing {entity_type} must answer a page, got {} with {:?}",
        listed.status, listed.body
    );
    listed.list("/EntitySummaryList")
}

/// The one `ErrorDetail` a failed change reports, as `(code, message)`.
fn only_error(label: &str, described: &Answer) -> (String, String) {
    let errors = described
        .list("/ChangeSet")
        .first()
        .map(|change| {
            change["ErrorDetailList"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {label:?}: the change must report the one defect it carries, got {:?}",
        described.body
    );
    (
        errors[0]["ErrorCode"].as_str().unwrap_or_default().to_string(),
        errors[0]["ErrorMessage"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// Run every case through one catalog: start all the changes, then judge each change set's
/// end and what the pages report.
///
/// `count` is the repetition the members' patterns state, which a refusal has to quote
/// back as the rule the value was judged by.
async fn judge(cases: &[Case], count: usize) {
    let router = emulator();
    let mut change_sets: Vec<String> = Vec::with_capacity(cases.len());
    for case in cases {
        change_sets.push(start(&router, case).await);
    }

    for (case, id) in cases.iter().zip(&change_sets) {
        let label = &case.label;
        let described = poll_until_terminal(&router, label, id).await;
        if case.admitted {
            assert_eq!(
                described.text("/Status"),
                "SUCCEEDED",
                "case {label:?}: a value of exactly {count} characters of the class the \
                 pattern names must be applied, got {:?}",
                described.body
            );
            continue;
        }
        assert_eq!(
            (described.text("/Status"), described.text("/FailureCode")),
            ("FAILED".to_string(), "CLIENT_ERROR".to_string()),
            "case {label:?}: a value outside the count the member's pattern states must \
             fail the change set, got {:?}",
            described.body
        );
        let (code, message) = only_error(label, &described);
        assert_eq!(
            code, INVALID_VALUE,
            "case {label:?}: a value outside a member's contract is an {INVALID_VALUE}, \
             got {message:?}"
        );
        assert!(
            message.starts_with(&format!("Details.{} accepts ", case.member)),
            "case {label:?}: the refusal must name the member it is about, got {message:?}"
        );
        assert!(
            message.contains(&format!("{{{count}}}$")),
            "case {label:?}: the refusal must quote the counted pattern the value was \
             judged by, got {message:?}"
        );
    }

    // What the pages report follows the same predicate: an admitted value is reported at
    // the member that carries it, and a refused one by no summary of its type, since the
    // change that carried it applied nothing.
    let mut types: Vec<&str> = Vec::new();
    for case in cases {
        if !types.contains(&case.entity_type) {
            types.push(case.entity_type);
        }
    }
    let mut pages: Vec<(&str, Vec<Value>)> = Vec::with_capacity(types.len());
    for entity_type in types {
        let page = summaries(&router, entity_type).await;
        pages.push((entity_type, page));
    }

    for case in cases {
        let page = pages
            .iter()
            .find(|(entity_type, _)| *entity_type == case.entity_type)
            .map(|(_, page)| page)
            .expect("every case's entity type was listed");
        let reported = case.reported();
        let found = page
            .iter()
            .any(|summary| summary.pointer(case.pointer) == Some(&reported));
        assert_eq!(
            found, case.admitted,
            "case {:?}: {} must report {reported:?} only when the member's pattern admits \
             it, got the page {page:?}",
            case.label, case.pointer
        );
    }
}

/// Every account-id member admits exactly the twelve ASCII digits its pattern counts, both
/// where a change writes the value and where a page reports it.
///
/// The rows span the count (none, one, one below, exactly, one past and twice the count)
/// and, at exactly that count, the class (a letter, a space and digits outside ASCII), over
/// every member the model gives that contract: three members of one summary, one of
/// another, and one that is a LIST of such values.
#[tokio::test]
async fn an_account_id_member_admits_exactly_the_digits_its_pattern_counts() {
    let cases: Vec<Case> = ACCOUNT_ID_MEMBERS
        .iter()
        .flat_map(|(entity_type, member, pointer, list)| {
            ACCOUNT_ID_VALUES.iter().map(move |(case, value, admitted)| Case {
                label: format!("{member} carrying {case}"),
                entity_type,
                member,
                pointer,
                list: *list,
                value,
                admitted: *admitted,
            })
        })
        .collect();

    judge(&cases, ACCOUNT_ID_DIGITS).await;
}

/// The same for the other member whose pattern counts a repetition: an offer's subsidiary
/// authorization id, which counts thirteen alphanumerics behind a fixed prefix.
///
/// The rows span the count behind the prefix (one below, exactly and one past), the class
/// at exactly that count, and the prefix itself.
#[tokio::test]
async fn a_prefixed_code_member_admits_exactly_the_characters_its_pattern_counts() {
    /// The count `OfferSubsidiaryAuthorizationIdString`'s pattern states behind the
    /// prefix, which its own doc states in words as well ("the ID begins with
    /// `subauthz-` followed by 13 alphanumeric characters").
    const SUBSIDIARY_AUTHORIZATION_CODE_LENGTH: usize = 13;

    let cases: Vec<Case> = SUBSIDIARY_AUTHORIZATION_IDS
        .iter()
        .map(|(case, value, admitted)| Case {
            label: format!("a subsidiary authorization id of {case}"),
            entity_type: "Offer",
            member: "SubsidiaryAuthorizationId",
            pointer: "/OfferSummary/SubsidiaryAuthorizationId",
            list: false,
            value,
            admitted: *admitted,
        })
        .collect();

    judge(&cases, SUBSIDIARY_AUTHORIZATION_CODE_LENGTH).await;
}
