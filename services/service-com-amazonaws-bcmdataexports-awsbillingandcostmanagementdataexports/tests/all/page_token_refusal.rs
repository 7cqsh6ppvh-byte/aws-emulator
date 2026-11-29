// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ONE page-token rule every paginated listing of this service
//! answers: `ListExports`, `ListTables`, `ListTagsForResource` and `ListExecutions`.
//!
//! The rule under test: a `NextToken` a listing did not itself issue is the modelled
//! `ValidationException` (HTTP 400) naming the `NextToken` member with reason
//! `fieldValidationFailed`, while a token the listing DID issue resumes it — and the
//! MESSAGE that refusal carries is the one the REFUSING OPERATION words, not one sentence
//! shared by the whole service: the listings that resume a stored sequence through the
//! pagination-token codec report that codec's own reading of the submitted token (the
//! operation the call was made against and the wrapping schema read out of the token),
//! while the catalog listing carries no explanatory text at all.
//!
//! It is asserted over a TABLE whose rows differ along what the rule generalises over:
//! each of the four listings (the service-owned catalog, the account's exports, one
//! export's tags and one export's executions), each crossed with a set of unissued tokens
//! differing in FORM — not hex at all, too short to carry the integrity tag, hex of a
//! plausible position with no tag, an issued token with its tag corrupted, an issued token
//! truncated — and with every OTHER listing's genuinely issued token, which names a
//! position in a sequence this listing never walked. The per-listing row of the table is
//! then asserted to agree with every other row on the status, the error code and the named
//! member, which is the shared condition, to carry its OWN requirement sentence for the
//! member, and to word its message as its own operation words it
//! ([`assert_unissued_message`]), which is what a listing contributes to it.
//!
//! [`each_listing_words_its_own_unissued_token_refusal`] is the wording half: a table of
//! tokens whose PAYLOAD is stated byte for byte, so the number the codec's sentence states
//! is checked against the one those bytes spell.
//!
//! The router, the signing, the error-code helper, the store seeding and the minimal
//! export request all come from the other suites of this same test target.

use serde_json::{json, Map, Value};

use crate::delivery_executions::hold_delivery;
use crate::execution_lookup::{client_and_engine, record_execution};
use crate::export_lifecycle::{error_code, Client};
use crate::table_listing::minimal_export_request;

/// The input member every paginated listing of this service resumes from, and therefore
/// the member a refusal of a token names (smithy_query operations `ListExports`,
/// `ListTables`, `ListTagsForResource`, `ListExecutions`, member `NextToken`).
pub(crate) const PAGE_TOKEN_MEMBER: &str = "NextToken";

/// The status the modelled `ValidationException` is answered with (smithy_query shape
/// `ValidationException`, `@httpError`).
const VALIDATION_STATUS: u16 = 400;

/// The `ValidationExceptionReason` a refusal of one named input member reports, from the
/// model's own published list (smithy_query shape `ValidationExceptionReason`:
/// `cannotParse`, `fieldValidationFailed`, `other`, `unknownOperation`).
const REASON_FIELD_VALIDATION_FAILED: &str = "fieldValidationFailed";

/// One row of the table: a paginated listing, the request members that select what it
/// pages over (none, for the two listings that page over everything they can see), and how
/// that operation words the message of an unissued-token refusal.
///
/// `pub(crate)` with [`seeded`], [`request`], [`issued_token`] and [`refusal`] so a suite
/// covering another facet of the SAME shared page-token rule drives the same four listings
/// through the same harness instead of growing a second copy of it.
pub(crate) struct Listing {
    /// The operation name, as `X-Amz-Target` names it.
    pub(crate) operation: &'static str,
    /// The members this listing's request needs beyond the paging ones.
    pub(crate) selector: Vec<(&'static str, String)>,
    /// The message this operation words an unissued-token refusal with.
    pub(crate) wording: Wording,
}

/// How one operation words the MESSAGE of its refusal of a `NextToken` it never issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wording {
    /// No explanatory text at all: `Message` is the empty string, which the modelled
    /// `ValidationException.Message` admits — it is `@required` over a `@length(0, 1024)`
    /// string (smithy_query shape `ValidationException`, member `Message`).
    Silent,
    /// The pagination-token codec's report of the token it could not read: the operation
    /// the call was made against, and the wrapping schema the token's payload states.
    PaginationTokenException,
}

/// The fixed text the codec's sentence opens with, ahead of the operation name.
const PAGINATION_EXCEPTION_PREFIX: &str = "Pagination token exception in operation '";

/// The fixed text between the operation name and the wrapping-schema number.
const PAGINATION_EXCEPTION_INFIX: &str = "': invalid payload wrapping schema ";

/// Assert `message` is the sentence `listing` words an unissued-token refusal with, and
/// report the wrapping-schema number it stated (`None` for the listing that states none).
///
/// The number itself is a function of the token submitted, so what is asserted here is the
/// SENTENCE: its fixed text, the operation it names, and that what follows is a number
/// inside the range two bytes read as a signed big-endian integer can spell.
/// [`each_listing_words_its_own_unissued_token_refusal`] is where the number is checked
/// against a token whose payload the case states.
pub(crate) fn assert_unissued_message(
    case: &str,
    listing: &Listing,
    message: &str,
) -> Option<i32> {
    match listing.wording {
        Wording::Silent => {
            assert!(
                message.is_empty(),
                "case {case:?}: this listing refuses an unissued token with no explanatory text, expected \"\", got {message:?}"
            );
            None
        }
        Wording::PaginationTokenException => {
            let opening = format!(
                "{PAGINATION_EXCEPTION_PREFIX}{}{PAGINATION_EXCEPTION_INFIX}",
                listing.operation
            );
            let stated = message.strip_prefix(&opening).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the refusal to open with {opening:?}, got {message:?}"
                )
            });
            let schema: i32 = stated.parse().unwrap_or_else(|error| {
                panic!("case {case:?}: expected a wrapping-schema number, got {stated:?} ({error})")
            });
            assert!(
                (i32::from(i16::MIN)..=i32::from(i16::MAX)).contains(&schema),
                "case {case:?}: a schema read from two bytes lies in {}..={}, got {schema}",
                i16::MIN,
                i16::MAX
            );
            Some(schema)
        }
    }
}

/// A request for `listing` carrying the paging members a case sets.
pub(crate) fn request(listing: &Listing, max_results: Option<i64>, token: Option<&str>) -> Value {
    let mut body = Map::new();
    for (member, value) in &listing.selector {
        body.insert((*member).to_string(), json!(value));
    }
    if let Some(max) = max_results {
        body.insert("MaxResults".to_string(), json!(max));
    }
    if let Some(token) = token {
        body.insert(PAGE_TOKEN_MEMBER.to_string(), json!(token));
    }
    Value::Object(body)
}

/// A client whose store holds enough of everything for each of the four listings to cut a
/// page token: two exports, two tags on the first of them, and two recorded executions of
/// it.
///
/// The deliveries the service owes the exports it persisted are held out of the way, so
/// the executions this suite pages over are the ones it wrote (`delivery_executions.rs`
/// covers the accrual itself).
pub(crate) async fn seeded() -> (Client, Vec<Listing>) {
    let (client, engine) = client_and_engine();

    let mut arns: Vec<String> = Vec::new();
    for name in ["token_rule_one", "token_rule_two"] {
        let mut create = minimal_export_request(name);
        create["ResourceTags"] = json!([
            { "Key": "env", "Value": "dev" },
            { "Key": "owner", "Value": "billing" },
        ]);
        let created = client.ok("CreateExport", &create).await;
        let arn = created["ExportArn"]
            .as_str()
            .expect("CreateExport returns an ExportArn")
            .to_string();
        hold_delivery(&engine, &arn);
        arns.push(arn);
    }
    let tagged = arns[0].clone();
    for (index, execution_id) in ["exec-a", "exec-b"].iter().enumerate() {
        record_execution(&engine, &tagged, execution_id, index);
    }

    let listings = vec![
        Listing {
            operation: "ListExports",
            selector: Vec::new(),
            wording: Wording::PaginationTokenException,
        },
        Listing {
            operation: "ListTables",
            selector: Vec::new(),
            wording: Wording::Silent,
        },
        Listing {
            operation: "ListTagsForResource",
            selector: vec![("ResourceArn", tagged.clone())],
            wording: Wording::PaginationTokenException,
        },
        Listing {
            operation: "ListExecutions",
            selector: vec![("ExportArn", tagged)],
            wording: Wording::PaginationTokenException,
        },
    ];
    (client, listings)
}

/// The token `listing` cuts for a page of one item: a token it really did issue.
pub(crate) async fn issued_token(client: &Client, listing: &Listing) -> String {
    let page = client
        .ok(listing.operation, &request(listing, Some(1), None))
        .await;
    page[PAGE_TOKEN_MEMBER]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: a first page of one over a sequence of two must carry {PAGE_TOKEN_MEMBER}, got {page}",
                listing.operation
            )
        })
        .to_string()
}

/// How `listing` refuses `token`: the two values the shared condition fixes and that a
/// caller reads out of the body — the wire error code and the named member — plus the
/// requirement sentence that member carries, which is the listing's own. The STATUS is
/// asserted here rather than returned, so a comparison across listings is not comparing a
/// constant with itself; the MESSAGE is asserted here too
/// ([`assert_unissued_message`]) rather than returned, because it is worded by the
/// refusing operation and, for the listings whose sentence reads the token, states a
/// number that is a function of the token submitted.
pub(crate) async fn refusal(
    client: &Client,
    listing: &Listing,
    token: &str,
) -> (String, String, String) {
    let case = format!("{} with {token:?}", listing.operation);
    let (status, body) = client
        .call(listing.operation, &request(listing, None, Some(token)))
        .await;
    assert_eq!(
        status, VALIDATION_STATUS,
        "case {case:?}: an unissued {PAGE_TOKEN_MEMBER} must be refused with {VALIDATION_STATUS}, got {status} with {body}"
    );
    let named = body["Fields"][0]["Name"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must name a field, got {body}"))
        .to_string();
    let requirement = body["Fields"][0]["Message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the named field must carry a requirement, got {body}")
        })
        .to_string();
    let message = body["Message"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry a Message, got {body}"))
        .to_string();
    let reason = body["Reason"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry a Reason, got {body}"))
        .to_string();
    assert_eq!(
        (reason.as_str(), named.as_str()),
        (REASON_FIELD_VALIDATION_FAILED, PAGE_TOKEN_MEMBER),
        "case {case:?}: the refusal must name the paging member with the field-validation reason, got {body}"
    );
    assert!(
        requirement.contains(listing.operation),
        "case {case:?}: the named member's requirement must say which listing issues the token, got {requirement:?}"
    );
    assert_unissued_message(&case, listing, &message);
    (error_code(&body), named, requirement)
}

/// Tokens no listing of this service ever issued, differing in form.
fn forged_tokens(issued: &str) -> Vec<String> {
    let mut corrupted = issued.to_string();
    corrupted.replace_range(0..1, if issued.starts_with('a') { "b" } else { "a" });
    vec![
        "not-a-token-this-service-issued".to_string(),
        "00".to_string(),
        hex::encode("exec-a"),
        corrupted,
        issued
            .get(..issued.len().saturating_sub(2))
            .expect("an issued token is hex, so its bytes end on a character boundary")
            .to_string(),
    ]
}

/// Every listing refuses a `NextToken` it did not issue — whatever its form, and including
/// a token another listing really did issue — with the one modelled refusal condition, each
/// listing wording its own message for it, and keeps honouring the token it did issue.
#[tokio::test]
async fn every_listing_refuses_an_unissued_page_token() {
    let (client, listings) = seeded().await;

    let mut issued: Vec<String> = Vec::new();
    for listing in &listings {
        issued.push(issued_token(&client, listing).await);
    }

    // The value the shared condition fixes that a row could still differ on, as the FIRST
    // row reported it; every later row must agree with it. The status, the named member
    // and the message's own wording are asserted in place by `refusal`, so they are not
    // compared again here.
    let mut shared: Option<String> = None;
    for (index, listing) in listings.iter().enumerate() {
        // This listing's own token, every forged form, and every other listing's token:
        // each of them is a token THIS sequence never issued.
        let mut unissued = forged_tokens(&issued[index]);
        unissued.extend(
            issued
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, token)| token.clone()),
        );
        for token in unissued {
            let (code, _, _) = refusal(&client, listing, &token).await;
            match &shared {
                None => shared = Some(code),
                Some(first) => assert_eq!(
                    &code, first,
                    "case {:?} with {token:?}: every listing must report the unissued-token condition with the same error code, got {code:?} against {first:?}",
                    listing.operation
                ),
            }
        }

        // The token this listing DID cut still resumes it: the de-duplicated path answers
        // the valid token as well as the invalid one.
        let resumed = client
            .ok(
                listing.operation,
                &request(listing, Some(1), Some(&issued[index])),
            )
            .await;
        assert!(
            resumed["Message"].is_null(),
            "case {:?}: the token this listing issued must resume it, got {resumed}",
            listing.operation
        );
    }
    assert!(
        shared.is_some(),
        "the table must have refused at least one token per listing"
    );
}

/// Each listing's refusal carries ITS OWN requirement sentence for the named member, so
/// the shared refusal still tells the caller which listing issues a usable token.
#[tokio::test]
async fn each_listing_names_itself_in_the_members_requirement() {
    let (client, listings) = seeded().await;

    let mut sentences: Vec<String> = Vec::new();
    for listing in &listings {
        let (_, _, requirement) = refusal(&client, listing, "not-a-token-this-service-issued").await;
        assert!(
            !sentences.contains(&requirement),
            "case {:?}: each listing's requirement sentence must be its own, got {requirement:?} twice",
            listing.operation
        );
        sentences.push(requirement);
    }
    assert_eq!(
        sentences.len(),
        listings.len(),
        "every listing must report a requirement for the named member, got {sentences:?}"
    );
}

/// One token of the wording table: what the case is, the PAYLOAD the token carries, and
/// the wrapping-schema number those payload bytes spell.
struct PayloadCase {
    /// What this payload is, for the assertion messages.
    case: &'static str,
    /// The token as a caller submits it.
    token: String,
    /// The number the codec's sentence must state for it, or `None` for a token that
    /// carries no readable payload.
    schema: Option<i32>,
}

/// `payload` as a caller submits it: a pagination token travels base64-encoded, so a token
/// carrying exactly these bytes is their base64.
fn token_carrying(payload: &[u8]) -> String {
    use ::base64::Engine as _;
    ::base64::engine::general_purpose::STANDARD.encode(payload)
}

/// Tokens no listing issued, each with the wrapping schema its payload states: the leading
/// two bytes of the payload read as a big-endian SIGNED 16-bit integer, so the rows walk
/// that reading's own span — zero, a small positive value, both ends of the span
/// (`0x7fff` and `0x8000`), an all-ones payload, a payload of printable text, and payloads
/// of fewer than two bytes, whose value is what the bytes present spell.
fn payload_cases() -> Vec<PayloadCase> {
    let mut cases: Vec<PayloadCase> = [
        ("a payload of two zero bytes", vec![0x00, 0x00], 0),
        ("a payload stating one", vec![0x00, 0x01], 1),
        ("a payload at the top of the span", vec![0x7f, 0xff], 32_767),
        (
            "a payload at the bottom of the span",
            vec![0x80, 0x00],
            -32_768,
        ),
        ("a payload of all ones", vec![0xff, 0xff], -1),
        // Text, which is the form a caller is most likely to hand back by mistake: `u`
        // (0x75) and `n` (0x6e) spell 0x756e.
        ("a payload of text", b"unissued".to_vec(), 30_062),
        // Fewer bytes than the schema takes: what is present is read, and the leading
        // bit is still the sign.
        ("a payload of one positive byte", vec![0x05], 5),
        ("a payload of one negative byte", vec![0x80], -128),
        // More payload than the schema takes: the bytes beyond the leading two are the
        // wrapped body and do not change the schema.
        (
            "a payload longer than the schema",
            vec![0x01, 0x02, 0x03, 0x04, 0x05, 0x06],
            258,
        ),
    ]
    .into_iter()
    .map(|(case, payload, schema)| PayloadCase {
        case,
        token: token_carrying(&payload),
        schema: Some(schema),
    })
    .collect();
    // A value that is no base64 at all carries no payload to read, so the bytes the schema
    // would be read from are absent and the number stated is what no bytes spell: zero.
    cases.push(PayloadCase {
        case: "a token that is not base64 at all",
        token: "not-a-token-this-service-issued".to_string(),
        schema: Some(0),
    });
    cases
}

/// Each listing words the MESSAGE of its own unissued-token refusal: the listings that
/// resume a stored sequence state the operation the call was made against and the wrapping
/// schema read out of the token submitted, and the catalog listing states nothing at all —
/// so one submitted token draws two different sentences depending on which listing refused
/// it.
#[tokio::test]
async fn each_listing_words_its_own_unissued_token_refusal() {
    let (client, listings) = seeded().await;

    for PayloadCase {
        case,
        token,
        schema,
    } in payload_cases()
    {
        for listing in &listings {
            let case = format!("{case} at {}", listing.operation);
            let (status, body) = client
                .call(listing.operation, &request(listing, None, Some(&token)))
                .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (VALIDATION_STATUS, "ValidationException"),
                "case {case:?}: an unissued token must be refused, got {status} with {body}"
            );
            let message = body["Message"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry a Message, got {body}"));
            let expected = match listing.wording {
                Wording::Silent => String::new(),
                Wording::PaginationTokenException => format!(
                    "{PAGINATION_EXCEPTION_PREFIX}{}{PAGINATION_EXCEPTION_INFIX}{}",
                    listing.operation,
                    schema.expect("a stated payload states a schema")
                ),
            };
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// A refused token leaves the sequence it named, and the export it was handed to, exactly
/// as they were: the tokenless call still lists the same page and `GetExport` still reports
/// the export, so refusing a token neither consumes a position nor touches the resource.
#[tokio::test]
async fn a_refused_token_consumes_nothing() {
    let (client, listings) = seeded().await;
    let executions = listings
        .iter()
        .find(|listing| listing.operation == "ListExecutions")
        .expect("the shared table names the executions listing");
    let export_arn = executions
        .selector
        .iter()
        .find(|(member, _)| *member == "ExportArn")
        .map(|(_, arn)| arn.clone())
        .expect("the executions listing selects an export by ARN");

    let before = client
        .ok(executions.operation, &request(executions, None, None))
        .await;
    let reported = client
        .ok("GetExport", &json!({ "ExportArn": export_arn.clone() }))
        .await;

    for PayloadCase { case, token, .. } in payload_cases() {
        refusal(&client, executions, &token).await;
        let after = client
            .ok(executions.operation, &request(executions, None, None))
            .await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused token must leave the tokenless listing unchanged, got {after} against {before}"
        );
        let again = client
            .ok("GetExport", &json!({ "ExportArn": export_arn.clone() }))
            .await;
        assert_eq!(
            again, reported,
            "case {case:?}: a refused token must leave the export unchanged, got {again} against {reported}"
        );
    }
}
