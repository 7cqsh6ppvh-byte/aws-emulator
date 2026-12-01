// SPDX-License-Identifier: CC0-1.0

//! The WIRE FORM of the instants a paginated API-destination listing reports, read off the
//! response bytes themselves, end to end (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`.
//!
//! The RULE asserted here: `ApiDestination$CreationTime` and `ApiDestination$LastModifiedTime`
//! target the `Timestamp` shape and this service speaks `awsJson1_1`, whose encoding for one
//! is an epoch-seconds NUMBER whose fractional part states no more than a millisecond — so
//! the number WRITTEN for every element of every page carries at most three fractional
//! digits, whatever remainder the host clock's reading landed on, and it is the same number
//! the minting call and a `Describe` of that destination write, because a listing is a
//! projection of the stored instant rather than a fresh reading.
//!
//! Why the bytes and not the parsed value: the rule is about what this service SERIALIZES, so
//! each assertion reads the number out of the response text as written, before any parse can
//! re-render it.
//!
//! The rows span the class rather than the one recorded case: the page size differs (one
//! entry a page, two, three, one short of the whole set, the whole set, a limit past the
//! number stored, and no limit at all), so every entry is asserted in first, middle and last
//! position of a page and over a walk of one page and of many; the set holds more
//! destinations than any single recorded listing; and one destination is UPDATED, so the
//! listing is asserted over an instant the service re-stamped as well as over the ones it
//! minted. The listings narrowed by the OTHER selections this operation admits are walked
//! through the same harness by `api_destination_listing_instant_resolution`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_destination_update::{emulator, given_connection, given_destination};

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The most fractional digits a reported instant may carry: a millisecond is the finest
/// remainder an epoch-seconds timestamp states, and three digits is what one takes.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// The instant members every element of an `ApiDestinationResponseList` carries. Source:
/// `smithy_query(query="shape",shape="ApiDestination")` — `CreationTime` and
/// `LastModifiedTime`, both `Timestamp`.
pub(crate) const INSTANT_MEMBERS: [&str; 2] = ["CreationTime", "LastModifiedTime"];

/// The prefix the listed destinations share, so one `NamePrefix` selects exactly them.
const PREFIX: &str = "listed-instant";

/// The destinations the walk below pages through, in the NAME ORDER the listing reports them
/// in — more of them than any one page of the rows below holds.
const SUFFIXES: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

/// A bound on a walk, so a page token that never clears fails the row rather than looping: a
/// page carries at least one entry, so no correct walk of a destination set either suite
/// stores takes more turns than this. It is a property of the HELPER rather than of one
/// suite's fixture set, which is why it is stated here and not derived from [`SUFFIXES`].
const MAX_PAGES_WALKED: usize = 64;

/// One `awsJson1_1` call to this service, answered as the status and the response BYTES as
/// text: the rule is about what was written, so nothing re-renders the number first.
async fn events_text(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/events/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, text)
}

/// One call that must answer 200, as the parsed answer beside the bytes it was written as.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> (Value, String) {
    let (status, text) = events_text(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} answered {status} {text}"
    );
    let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: {operation} answered a body that is not JSON ({error}): {text}")
    });
    (parsed, text)
}

/// Every number `text` writes for `member`, as the TEXT it was written with.
fn rendered_numbers(text: &str, member: &str) -> Vec<String> {
    let needle = format!("\"{member}\":");
    text.match_indices(&needle)
        .map(|(at, _)| {
            text[at + needle.len()..]
                .chars()
                .take_while(|written| {
                    written.is_ascii_digit() || matches!(written, '.' | '-' | '+' | 'e' | 'E')
                })
                .collect::<String>()
        })
        .collect()
}

/// How many fractional digits the number `written` carries.
fn fractional_digits(written: &str) -> usize {
    written
        .split_once('.')
        .map_or(0, |(_whole, fraction)| fraction.len())
}

/// RULE over the bytes of one answer: it writes `expected` numbers for each instant member,
/// each an epoch-seconds number stating no more than a millisecond.
fn assert_written_instants(case: &str, text: &str, expected: usize) {
    for member in INSTANT_MEMBERS {
        let written = rendered_numbers(text, member);
        assert_eq!(
            written.len(),
            expected,
            "case {case:?}: expected {expected} {member} number(s) on the wire, got {written:?} \
             in {text}"
        );
        for number in &written {
            assert!(
                fractional_digits(number) <= MAX_FRACTIONAL_DIGITS,
                "case {case:?}: expected {member} at no more than millisecond resolution \
                 ({MAX_FRACTIONAL_DIGITS} fractional digits), got {number}"
            );
            let seconds = number.parse::<f64>().unwrap_or_else(|error| {
                panic!("case {case:?}: {member} is not a number ({error}): {number}")
            });
            assert!(
                seconds > 0.0 && seconds.is_finite(),
                "case {case:?}: expected {member} to be an instant after the epoch, got {number}"
            );
        }
    }
}

/// The `Name` an entry reports.
pub(crate) fn name_of(case: &str, entry: &Value) -> String {
    entry["Name"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a listed destination reports no Name: {entry}"))
        .to_string()
}

/// Walk the whole listing the members of `filter` select, with `limit` as the page size
/// (`None` for no `Limit` at all), asserting the rule on the bytes of every page; answers
/// every entry the walk reported, in the order the pages reported them.
pub(crate) async fn walked_listing(
    router: &MultiServiceRouter,
    case: &str,
    filter: &Value,
    limit: Option<usize>,
) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // A bound on the walk, so a token that never clears is a failure rather than a loop.
    for page_number in 1..=MAX_PAGES_WALKED {
        let mut request = filter.clone();
        if let Some(limit) = limit {
            request["Limit"] = json!(limit);
        }
        if let Some(resume_from) = &token {
            request["NextToken"] = json!(resume_from);
        }
        let case = format!("{case}, page {page_number}");
        let (page, text) = served(router, &case, "ListApiDestinations", &request).await;
        let listed = page["ApiDestinations"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !listed.is_empty(),
            "case {case:?}: expected a page to carry at least one destination, got {page}"
        );
        if let Some(limit) = limit {
            assert!(
                listed.len() <= limit,
                "case {case:?}: expected no more than {limit} entries a page, got {}",
                listed.len()
            );
        }
        assert_written_instants(&case, &text, listed.len());
        entries.extend(listed);
        match page["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return entries,
        }
    }
    panic!("case {case:?}: the walk never reached a page that answers no NextToken");
}

/// Every element of every page of a paginated API-destination listing writes both of its
/// instants as an epoch-seconds number of at most millisecond resolution, and writes the
/// same number the minting call and a `Describe` of that destination write.
#[tokio::test]
async fn every_listed_destination_writes_its_instants_to_the_millisecond() {
    let router = emulator();
    let connection = given_connection(&router, "listed-instant-connection", false).await;

    // The destinations, with the instants their creates wrote kept per name.
    let mut minted: Vec<(String, Value)> = Vec::new();
    for suffix in SUFFIXES {
        let name = format!("{PREFIX}-{suffix}");
        let created = given_destination(&router, &name, &connection).await;
        minted.push((name, created));
    }
    let names: Vec<String> = minted.iter().map(|(name, _)| name.clone()).collect();

    // (the case, the page size the walk asks for)
    let rows: [(&str, Option<usize>); 7] = [
        ("one entry a page", Some(1)),
        ("two entries a page", Some(2)),
        ("three entries a page", Some(3)),
        ("one short of the whole set a page", Some(SUFFIXES.len() - 1)),
        ("the whole set in one page", Some(SUFFIXES.len())),
        ("a limit past the number stored", Some(100)),
        ("no limit at all", None),
    ];

    for (case, limit) in rows {
        let entries = walked_listing(&router, case, &json!({ "NamePrefix": PREFIX }), limit).await;
        let listed: Vec<String> = entries.iter().map(|entry| name_of(case, entry)).collect();
        assert_eq!(
            listed, names,
            "case {case:?}: expected the walk to report every destination once in name order"
        );
        for entry in &entries {
            let name = name_of(case, entry);
            let (_, created) = minted
                .iter()
                .find(|(minted_name, _)| *minted_name == name)
                .unwrap_or_else(|| panic!("case {case:?}: {name} was never created"));
            for member in INSTANT_MEMBERS {
                assert_eq!(
                    entry[member], created[member],
                    "case {case:?}: expected {name}'s {member} to be the instant the create \
                     answered ({}), got {entry}",
                    created[member]
                );
            }
        }
    }

    // The same stored instant through the single-destination read: same number, same form.
    for (name, created) in &minted {
        let (described, text) = served(
            &router,
            name,
            "DescribeApiDestination",
            &json!({ "Name": name }),
        )
        .await;
        assert_written_instants(name, &text, 1);
        for member in INSTANT_MEMBERS {
            assert_eq!(
                described[member], created[member],
                "case {name:?}: expected a read to report the instant the create answered ({}), \
                 got {described}",
                created[member]
            );
        }
    }
}

/// An UPDATE re-stamps `LastModifiedTime`, and the re-stamped instant is written to the same
/// resolution — by the update itself and by the listing that reports it afterwards — while
/// `CreationTime` keeps the number the create wrote.
#[tokio::test]
async fn an_updated_destination_writes_its_restamped_instant_to_the_millisecond() {
    let router = emulator();
    let connection = given_connection(&router, "restamped-connection", false).await;
    let name = format!("{PREFIX}-updated");
    let created = given_destination(&router, &name, &connection).await;

    let (updated, text) = served(
        &router,
        "UpdateApiDestination",
        "UpdateApiDestination",
        &json!({ "Name": &name, "Description": "the re-stamped destination" }),
    )
    .await;
    assert_written_instants("UpdateApiDestination", &text, 1);
    assert_eq!(
        updated["CreationTime"], created["CreationTime"],
        "case \"UpdateApiDestination\": an update must not move CreationTime ({}), got {updated}",
        created["CreationTime"]
    );
    let stamped = updated["LastModifiedTime"].as_f64().unwrap_or_else(|| {
        panic!("case \"UpdateApiDestination\": expected a LastModifiedTime, got {updated}")
    });
    let minted = created["LastModifiedTime"].as_f64().unwrap_or_else(|| {
        panic!("case \"UpdateApiDestination\": expected a LastModifiedTime, got {created}")
    });
    assert!(
        stamped >= minted,
        "case \"UpdateApiDestination\": expected the re-stamped LastModifiedTime at or after \
         the minted one ({minted}), got {stamped}"
    );

    let entries = walked_listing(
        &router,
        "the listing after an update",
        &json!({ "NamePrefix": PREFIX }),
        Some(1),
    )
    .await;
    assert_eq!(
        entries.len(),
        1,
        "case \"the listing after an update\": expected the one updated destination, got \
         {entries:?}"
    );
    for member in INSTANT_MEMBERS {
        assert_eq!(
            entries[0][member], updated[member],
            "case \"the listing after an update\": expected {member} to be the instant the \
             update answered ({}), got {}",
            updated[member], entries[0]
        );
    }
}
