// SPDX-License-Identifier: CC0-1.0

//! The WIRE FORM of the instants the global-endpoint and partner-event-source report paths
//! write, read off the response bytes themselves, end to end (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`.
//!
//! The RULE asserted here: every timestamp member of this model targets the `Timestamp`
//! shape and this service speaks `awsJson1_1`, whose encoding for one is an epoch-seconds
//! NUMBER whose fractional part states no more than a millisecond — so WHEREVER an
//! operation of this service reports an instant, the number it writes is plain decimal
//! epoch seconds carrying at most three fractional digits, whatever remainder the host
//! clock's reading landed on, and the number an element of a listing writes is the one the
//! single-resource read writes, because both project the one stored instant through the one
//! shared formatter.
//!
//! Why these paths: the rule holds for every reported instant of this service, and the
//! instants of the resources the suites beside this one drive (a connection, an API
//! destination, an event bus, an archive, a replay) are asserted by
//! `control_plane_timestamp_resolution` and `api_destination_listing_instant_wire_form`.
//! The two report paths left are the ones covered here — `Endpoint$CreationTime` /
//! `Endpoint$LastModifiedTime` and `EventSource$CreationTime` / `EventSource$ExpirationTime`
//! (source: `smithy_query(query="shape",shape="Endpoint")` and
//! `smithy_query(query="shape",shape="EventSource")`) — reported by `DescribeEndpoint`,
//! `ListEndpoints`, `DescribeEventSource` and `ListEventSources`.
//!
//! Why the bytes and not the parsed value: the rule is about what this service SERIALIZES,
//! so each assertion reads the number out of the response text as written, before any parse
//! can re-render it.
//!
//! The rows span the class rather than one case: three endpoints differing along their
//! description, replication state, role, bus pair and health check, and four partner event
//! sources differing along the form of the partner namespace and the number of segments the
//! source name carries; each set is read singly and walked over pages of one entry, two
//! entries and the whole set at once, so an entry is asserted in first, middle and last
//! position of a page. One endpoint is UPDATED as well, so an instant the service
//! RE-STAMPED is asserted beside the ones it minted, and a source's `ExpirationTime` — an
//! instant DERIVED from the stored one rather than read from the clock — is asserted
//! through the same rule.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::ComAmazonawsEventbridgeAwseventsState;
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for, and so the home Region of every endpoint
/// and the Region segment of every ARN these rows build.
const REGION: &str = "us-west-2";

/// The Region the endpoints below fail over to.
const SECONDARY_REGION: &str = "eu-central-1";

/// The most fractional digits a reported instant may carry: a millisecond is the finest
/// remainder an epoch-seconds timestamp states, and three digits is what one takes.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// The instant members an endpoint reports. Source:
/// `smithy_query(query="shape",shape="Endpoint")` — `CreationTime` and `LastModifiedTime`,
/// both `Timestamp`.
const ENDPOINT_INSTANTS: [&str; 2] = ["CreationTime", "LastModifiedTime"];

/// The instant members a partner event source reports. Source:
/// `smithy_query(query="shape",shape="EventSource")` — `CreationTime` and `ExpirationTime`,
/// both `Timestamp`.
const EVENT_SOURCE_INSTANTS: [&str; 2] = ["CreationTime", "ExpirationTime"];

/// The name prefix the endpoints below share, so one `NamePrefix` selects exactly them.
const ENDPOINT_PREFIX: &str = "instant-endpoint";

/// The namespace prefix every partner event source name starts with, which is the prefix
/// the customer-side listing narrows on (`EventSourceNamePrefix` admits `/` and `.`).
const PARTNER_PREFIX: &str = "aws.partner/";

/// A bound on a page walk, so a token that never clears fails the row rather than looping:
/// a page carries at least one entry, so no correct walk of either set below takes more
/// turns than this.
const MAX_PAGES_WALKED: usize = 32;

/// The emulator: one router carrying only this service over one shared engine, plus that
/// engine, so the partner registration AWS keeps outside this API can be installed.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// One `awsJson1_1` call to this service, answered as the status and the response BYTES as
/// text: the rule is about what was written, so nothing re-renders the number first.
async fn events_text(emulator: &Emulator, operation: &str, body: &Value) -> (u16, String) {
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
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(&response.into_body()).to_string();
    (status, text)
}

/// One call that must answer 200, as the parsed answer beside the bytes it was written as.
async fn served(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> (Value, String) {
    let (status, text) = events_text(emulator, operation, body).await;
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
fn written_numbers(text: &str, member: &str) -> Vec<String> {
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

/// RULE over ONE written instant: plain decimal epoch seconds after the epoch, whose
/// fractional part states no more than a millisecond.
fn assert_written_instant(case: &str, member: &str, written: &str) {
    let (whole, fraction) = written
        .split_once('.')
        .map_or((written, ""), |(whole, fraction)| (whole, fraction));
    assert!(
        !whole.is_empty() && whole.chars().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected {member} as plain epoch seconds after the epoch, got {written:?}"
    );
    assert!(
        fraction.chars().all(|digit| digit.is_ascii_digit())
            && fraction.len() <= MAX_FRACTIONAL_DIGITS,
        "case {case:?}: expected {member} at no more than millisecond resolution \
         ({MAX_FRACTIONAL_DIGITS} fractional digits), got {written:?}"
    );
    let seconds = written.parse::<f64>().unwrap_or_else(|error| {
        panic!("case {case:?}: {member} is not a number ({error}): {written:?}")
    });
    assert!(
        seconds > 0.0 && seconds.is_finite(),
        "case {case:?}: expected {member} to be an instant after the epoch, got {written:?}"
    );
}

/// RULE over the bytes of one answer: it writes `expected` numbers for each of `members`,
/// each one an instant stating no more than a millisecond.
fn assert_written_instants(case: &str, text: &str, members: &[&str], expected: usize) {
    for member in members {
        let written = written_numbers(text, member);
        assert_eq!(
            written.len(),
            expected,
            "case {case:?}: expected {expected} {member} number(s) on the wire, got \
             {written:?} in {text}"
        );
        for number in &written {
            assert_written_instant(case, member, number);
        }
    }
}

/// RULE over one entry of a listing: it reports, for each of `members`, the very value the
/// single-resource read reported — one stored instant, projected once.
fn assert_same_instants(case: &str, entry: &Value, read: &Value, members: &[&str]) {
    for member in members {
        assert!(
            !entry[*member].is_null(),
            "case {case:?}: expected a {member} on the listed entry, got {entry}"
        );
        assert_eq!(
            entry[*member], read[*member],
            "case {case:?}: expected the listed {member} to be the instant the read reports \
             ({}), got {entry}",
            read[*member]
        );
    }
}

/// The ARN of the bus `name` in `region`, in the `NonPartnerEventBusArn` form
/// `EndpointEventBus$EventBusArn` is modelled with.
fn bus_arn(region: &str, name: &str) -> String {
    format!(
        "arn:aws:events:{region}:{}:event-bus/{name}",
        engine::emulator_account_id()
    )
}

/// The ARN of a Route 53 health check, in the form `Primary$HealthCheck` is modelled with
/// (`^arn:aws([a-z]|\-)*:route53:::healthcheck/[\-a-z0-9]+$`).
fn health_check_arn(id: &str) -> String {
    format!("arn:aws:route53:::healthcheck/{id}")
}

/// The ARN of an IAM role, in the form `CreateEndpoint$RoleArn` is modelled with.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// One endpoint of the table below.
struct EndpointCase {
    /// The suffix of the endpoint's name, which decides where it sits in the listing's name
    /// order.
    suffix: &'static str,
    /// The bus name the endpoint's pair carries, in both Regions.
    bus: &'static str,
    /// The health check id its failover policy watches.
    health_check: &'static str,
    /// The members of the `CreateEndpoint` request beside the ones every row carries.
    extra: Value,
}

/// The endpoints the rows below report, differing along their description, replication
/// state, role, bus pair and health check.
fn endpoint_cases() -> Vec<EndpointCase> {
    vec![
        EndpointCase {
            suffix: "a",
            bus: "orders",
            health_check: "abcdef0123456789",
            extra: json!({ "RoleArn": role_arn("endpoint-replication") }),
        },
        EndpointCase {
            suffix: "b",
            bus: "shipments.v2",
            health_check: "0123456789abcdef",
            extra: json!({
                "Description": "the shipments global endpoint",
                "ReplicationConfig": { "State": "DISABLED" },
            }),
        },
        EndpointCase {
            suffix: "c",
            bus: "bus-with-hyphens",
            health_check: "health-check-7",
            extra: json!({
                "Description": "",
                "ReplicationConfig": { "State": "ENABLED" },
                "RoleArn": role_arn("replication/path+role"),
            }),
        },
    ]
}

/// Create the endpoint `case` describes; answers its name.
async fn given_endpoint(emulator: &Emulator, case: &EndpointCase) -> String {
    let name = format!("{ENDPOINT_PREFIX}-{}", case.suffix);
    let mut request = json!({
        "Name": &name,
        "RoutingConfig": {
            "FailoverConfig": {
                "Primary": { "HealthCheck": health_check_arn(case.health_check) },
                "Secondary": { "Route": SECONDARY_REGION },
            },
        },
        "EventBuses": [
            { "EventBusArn": bus_arn(REGION, case.bus) },
            { "EventBusArn": bus_arn(SECONDARY_REGION, case.bus) },
        ],
    });
    if let Some(extra) = case.extra.as_object() {
        for (member, value) in extra {
            request[member] = value.clone();
        }
    }
    served(emulator, &name, "CreateEndpoint", &request).await;
    name
}

/// The `Name` an entry reports.
fn name_of(case: &str, entry: &Value) -> String {
    entry["Name"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: an entry reports no Name: {entry}"))
        .to_string()
}

/// Walk a whole listing, asserting the rule on the bytes of every page; answers every entry
/// the walk reported, in the order the pages reported them.
///
/// `page_size` is the member this listing takes its page size under (`ListEndpoints` takes
/// `MaxResults`, `ListEventSources` takes `Limit`) and the size itself, or `None` for a call
/// that asks for no page size at all.
async fn walked_listing(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    list: &str,
    members: &[&str],
    filter: &Value,
    page_size: Option<(&str, usize)>,
) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    for page_number in 1..=MAX_PAGES_WALKED {
        let mut request = filter.clone();
        if let Some((member, size)) = page_size {
            request[member] = json!(size);
        }
        if let Some(resume_from) = &token {
            request["NextToken"] = json!(resume_from);
        }
        let case = format!("{case}, page {page_number}");
        let (page, text) = served(emulator, &case, operation, &request).await;
        let listed = page[list].as_array().cloned().unwrap_or_default();
        assert!(
            !listed.is_empty(),
            "case {case:?}: expected a page to carry at least one entry, got {page}"
        );
        if let Some((_, size)) = page_size {
            assert!(
                listed.len() <= size,
                "case {case:?}: expected no more than {size} entries a page, got {}",
                listed.len()
            );
        }
        assert_written_instants(&case, &text, members, listed.len());
        entries.extend(listed);
        match page["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return entries,
        }
    }
    panic!("case {case:?}: the walk never reached a page that answers no NextToken");
}

/// `DescribeEndpoint` and every element of every page of `ListEndpoints` write both of an
/// endpoint's instants as an epoch-seconds number of at most millisecond resolution, and the
/// listing writes the number the read writes.
#[tokio::test]
async fn every_reported_endpoint_writes_its_instants_to_the_millisecond() {
    let emulator = emulator();
    let cases = endpoint_cases();
    let mut names: Vec<String> = Vec::new();
    for case in &cases {
        names.push(given_endpoint(&emulator, case).await);
    }

    // The single-resource read: the instants the create stored, as that read writes them.
    let mut read_back: Vec<(String, Value)> = Vec::new();
    for name in &names {
        let (described, text) =
            served(&emulator, name, "DescribeEndpoint", &json!({ "Name": name })).await;
        assert_written_instants(name, &text, &ENDPOINT_INSTANTS, 1);
        read_back.push((name.clone(), described));
    }

    // (the case, the page size the walk asks for)
    let rows: [(&str, Option<(&str, usize)>); 4] = [
        ("one endpoint a page", Some(("MaxResults", 1))),
        ("two endpoints a page", Some(("MaxResults", 2))),
        ("the whole set in one page", Some(("MaxResults", 100))),
        ("no page size at all", None),
    ];
    for (case, page_size) in rows {
        let entries = walked_listing(
            &emulator,
            case,
            "ListEndpoints",
            "Endpoints",
            &ENDPOINT_INSTANTS,
            &json!({ "NamePrefix": ENDPOINT_PREFIX }),
            page_size,
        )
        .await;
        let listed: Vec<String> = entries.iter().map(|entry| name_of(case, entry)).collect();
        assert_eq!(
            listed, names,
            "case {case:?}: expected the walk to report every endpoint once in name order"
        );
        for entry in &entries {
            let name = name_of(case, entry);
            let (_, read) = read_back
                .iter()
                .find(|(read_name, _)| *read_name == name)
                .unwrap_or_else(|| panic!("case {case:?}: {name} was never created"));
            assert_same_instants(&format!("{case}: {name}"), entry, read, &ENDPOINT_INSTANTS);
        }
    }

    // An UPDATE re-stamps `LastModifiedTime`: the re-stamped instant is written to the same
    // resolution, by the read and by the listing, and `CreationTime` keeps its value.
    let updated_name = names[0].clone();
    served(
        &emulator,
        "UpdateEndpoint",
        "UpdateEndpoint",
        &json!({ "Name": &updated_name, "Description": "the re-stamped endpoint" }),
    )
    .await;
    let (restamped, text) = served(
        &emulator,
        "DescribeEndpoint after an update",
        "DescribeEndpoint",
        &json!({ "Name": &updated_name }),
    )
    .await;
    assert_written_instants(
        "DescribeEndpoint after an update",
        &text,
        &ENDPOINT_INSTANTS,
        1,
    );
    let minted = read_back
        .iter()
        .find(|(name, _)| *name == updated_name)
        .map(|(_, read)| read.clone())
        .unwrap_or_default();
    assert_eq!(
        restamped["CreationTime"], minted["CreationTime"],
        "case \"DescribeEndpoint after an update\": an update must not move CreationTime \
         ({}), got {restamped}",
        minted["CreationTime"]
    );
    let entries = walked_listing(
        &emulator,
        "the listing after an update",
        "ListEndpoints",
        "Endpoints",
        &ENDPOINT_INSTANTS,
        &json!({ "NamePrefix": &updated_name }),
        Some(("MaxResults", 1)),
    )
    .await;
    assert_eq!(
        entries.len(),
        1,
        "case \"the listing after an update\": expected the one updated endpoint, got {entries:?}"
    );
    assert_same_instants(
        "the listing after an update",
        &entries[0],
        &restamped,
        &ENDPOINT_INSTANTS,
    );
}

/// One partner event source of the table below: the namespace's partner and the whole source
/// name.
struct SourceCase {
    partner: &'static str,
    name: &'static str,
}

/// The sources the rows below report, differing along the form of the partner segment and
/// along how many segments follow it — two, which is the fewest `EventSourceName`'s modelled
/// pattern `^aws\.partner(/[\.\-_A-Za-z0-9]+){2,}$` admits, three and four.
fn source_cases() -> Vec<SourceCase> {
    vec![
        SourceCase {
            partner: "acme-analytics",
            name: "aws.partner/acme-analytics/orders/created",
        },
        SourceCase {
            partner: "example.com",
            name: "aws.partner/example.com/stream",
        },
        SourceCase {
            partner: "my_saas.io",
            name: "aws.partner/my_saas.io/tickets/opened",
        },
        SourceCase {
            partner: "saas42",
            name: "aws.partner/saas42/eu/orders/created",
        },
    ]
}

/// `DescribeEventSource` and every element of every page of `ListEventSources` write both of
/// a shared source's instants as an epoch-seconds number of at most millisecond resolution —
/// `ExpirationTime`, which the service DERIVES from the stored instant, included — and the
/// listing writes the numbers the read writes.
#[tokio::test]
async fn every_reported_event_source_writes_its_instants_to_the_millisecond() {
    let emulator = emulator();
    let cases = source_cases();
    let account = engine::emulator_account_id();
    for case in &cases {
        // The registration that makes this account the namespace's SaaS partner happens
        // outside EventBridge in AWS, so it is written into the store the handlers read.
        emulator
            .engine
            .state::<ComAmazonawsEventbridgeAwseventsState>()
            .lock()
            .register_partner_namespace(&format!("aws.partner/{}", case.partner));
        served(
            &emulator,
            case.name,
            "CreatePartnerEventSource",
            &json!({ "Name": case.name, "Account": account }),
        )
        .await;
    }

    // The single-resource read, and the window the source has left while it waits to be
    // matched with a bus: an instant DERIVED from the stored one, reported to the same
    // resolution and after it.
    let mut read_back: Vec<(String, Value)> = Vec::new();
    for case in &cases {
        let (described, text) = served(
            &emulator,
            case.name,
            "DescribeEventSource",
            &json!({ "Name": case.name }),
        )
        .await;
        assert_written_instants(case.name, &text, &EVENT_SOURCE_INSTANTS, 1);
        let created = described["CreationTime"].as_f64().unwrap_or_default();
        let expires = described["ExpirationTime"].as_f64().unwrap_or_default();
        assert!(
            expires > created,
            "case {:?}: expected the pending window to end after the instant the source was \
             created ({created}), got {expires}",
            case.name
        );
        read_back.push((case.name.to_string(), described));
    }

    // (the case, the page size the walk asks for)
    let rows: [(&str, Option<(&str, usize)>); 4] = [
        ("one source a page", Some(("Limit", 1))),
        ("two sources a page", Some(("Limit", 2))),
        ("the whole set in one page", Some(("Limit", 100))),
        ("no page size at all", None),
    ];
    for (case, page_size) in rows {
        let entries = walked_listing(
            &emulator,
            case,
            "ListEventSources",
            "EventSources",
            &EVENT_SOURCE_INSTANTS,
            &json!({ "NamePrefix": PARTNER_PREFIX }),
            page_size,
        )
        .await;
        let listed: Vec<String> = entries.iter().map(|entry| name_of(case, entry)).collect();
        let expected: Vec<String> = cases.iter().map(|case| case.name.to_string()).collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the walk to report every shared source once in name order"
        );
        for entry in &entries {
            let name = name_of(case, entry);
            let (_, read) = read_back
                .iter()
                .find(|(read_name, _)| *read_name == name)
                .unwrap_or_else(|| panic!("case {case:?}: {name} was never created"));
            assert_same_instants(
                &format!("{case}: {name}"),
                entry,
                read,
                &EVENT_SOURCE_INSTANTS,
            );
        }
    }
}
