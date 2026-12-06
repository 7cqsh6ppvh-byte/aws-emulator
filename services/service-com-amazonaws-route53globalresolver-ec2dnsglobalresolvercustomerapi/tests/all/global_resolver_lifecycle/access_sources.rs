// SPDX-License-Identifier: CC0-1.0

//! The access source resource — `CreateAccessSource` and `ListAccessSources` — driven
//! end-to-end over this service's own `restJson1` wire through the parent suite's emulator.
//!
//! The rules, each asserted over a table that spans the class rather than one shape:
//!
//! 1. ROUND TRIP. A create is answered out of the stored record, and the get and the list
//!    report the same record: the range, the family, the protocol, the endpoint and the
//!    segment the request named, with the members it named none of carrying their modelled
//!    defaults.
//! 2. FILTERS. A page is narrowed by the members the listed item is spelled with — several
//!    keys narrow it, several values of one key widen it — and a key naming no such member is
//!    the modelled 400.
//! 3. PAGES. `maxResults` bounds a page and `nextToken` resumes after it, so walking the
//!    pages of a view reports every source once; a page smaller than one item and a token
//!    this service never issued are the modelled 400.
//! 4. REFUSALS. A parent id that names nothing is this service's own 404, and a member this
//!    service cannot store — a range that is not one, a protocol or a family outside the
//!    model's set — is the modelled 400 naming the member.
//! 5. IDEMPOTENCY. A replayed `clientToken` answers with the one source it minted, and the
//!    same token with different parameters is the modelled 409.
//! 6. LIFECYCLE. The clock alone turns a CREATING source OPERATIONAL, and the list reports
//!    the status it has reached.
//! 7. TAGS. An access source is addressed by its own ARN through the tag family.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{Answer, Emulator, ACCOUNT_ID, REGION, SIGNING_NAME};

/// A Cloud WAN core network ARN of the form the endpoint member's `@pattern` accepts, so a
/// source can name an endpoint of this resolver.
const CORE_NETWORK_ARN: &str =
    "arn:aws:networkmanager::000000000000:core-network/core-network-0123456789abcdef0";

/// How long a poll waits for a transition the clock owes before giving up. Generous: the test
/// looks again for the CONDITION rather than timing the emulator.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How long one poll pauses before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(20);

impl Emulator {
    async fn create_source(&self, body: Value) -> Answer {
        self.call("POST", "/access-sources", Some(body)).await
    }

    async fn list_sources(&self, query: &str) -> Answer {
        self.call("GET", &format!("/access-sources{query}"), None)
            .await
    }

    async fn get_source(&self, id: &str) -> Answer {
        self.call("GET", &format!("/access-sources/{id}"), None)
            .await
    }

    /// A Global Resolver and a DNS View under it, for a test to define access sources on.
    async fn view_for(&self, name: &str) -> (String, String) {
        let resolver = self
            .create_resolver(json!({ "name": format!("{name}-resolver"), "regions": [REGION] }))
            .await;
        assert_eq!(
            resolver.status, 200,
            "case {name:?}: setup must mint a resolver, got {} with {}",
            resolver.status, resolver.body
        );
        let resolver_id = resolver.text("id");
        let view = self
            .create_view(&resolver_id, json!({ "name": format!("{name}-view") }))
            .await;
        assert_eq!(
            view.status, 200,
            "case {name:?}: setup must mint a DNS view, got {} with {}",
            view.status, view.body
        );
        (resolver_id, view.text("id"))
    }

    /// A core network endpoint of `resolver_id`, so a source can name one.
    async fn endpoint_for(&self, resolver_id: &str, label: &str) -> String {
        let answer = self
            .call(
                "POST",
                "/core-network-endpoints",
                Some(json!({
                    "coreNetworkArn": CORE_NETWORK_ARN,
                    "globalResolverId": resolver_id,
                    "ipAddresses": [{
                        "ipv4Address": "10.0.0.1",
                        "dnsLabel": label,
                        "regionScope": "ALL",
                    }],
                })),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: setup must mint a core network endpoint, got {} with {}",
            answer.status, answer.body
        );
        answer.text("id")
    }

    /// The items one list page reports.
    async fn sources_listed(&self, query: &str) -> Vec<Value> {
        let answer = self.list_sources(query).await;
        assert_eq!(
            answer.status, 200,
            "query {query:?}: expected the list to be served, got {} with {}",
            answer.status, answer.body
        );
        answer
            .member("accessSources")
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The ids one list page reports, in the order it reported them.
    async fn source_ids(&self, query: &str) -> Vec<String> {
        self.sources_listed(query)
            .await
            .into_iter()
            .map(|item| item["id"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

/// The member a reported item carries for `name`, as JSON.
fn reported(item: &Value, name: &str) -> Value {
    item.get(name).cloned().unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_created_access_source_reads_back_out_of_every_route_that_reports_it() {
    let emulator = Emulator::new();
    let (resolver_id, view_id) = emulator.view_for("round-trip").await;
    let endpoint_id = emulator.endpoint_for(&resolver_id, "cwan-a").await;

    // Rows span what a create generalises over: the protocol, the address family, the form of
    // the range (an IPv4 block, an IPv6 block, none at all), whether the source is named, and
    // whether it names a core network endpoint and a segment of it.
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "an IPv4 range over DNS on port 53",
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "ipAddressType": "IPV4",
                "cidr": "52.94.0.0/16",
                "name": "office-range",
            }),
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "ipAddressType": "IPV4",
                "cidr": "52.94.0.0/16",
                "name": "office-range",
                "coreNetworkEndpointId": Value::Null,
                "segment": Value::Null,
            }),
        ),
        (
            "an IPv6 range over DNS over TLS",
            json!({
                "dnsViewId": view_id,
                "protocol": "DOT",
                "ipAddressType": "IPV6",
                "cidr": "2001:db8::/32",
            }),
            json!({
                "dnsViewId": view_id,
                "protocol": "DOT",
                "ipAddressType": "IPV6",
                "cidr": "2001:db8::/32",
                "name": Value::Null,
                "coreNetworkEndpointId": Value::Null,
                "segment": Value::Null,
            }),
        ),
        (
            "a single host over DNS over HTTPS",
            json!({
                "dnsViewId": view_id,
                "protocol": "DOH",
                "ipAddressType": "IPV4",
                "cidr": "192.0.2.1/32",
                "name": "one-host",
            }),
            json!({
                "dnsViewId": view_id,
                "protocol": "DOH",
                "ipAddressType": "IPV4",
                "cidr": "192.0.2.1/32",
                "name": "one-host",
                "coreNetworkEndpointId": Value::Null,
                "segment": Value::Null,
            }),
        ),
        (
            "a core network endpoint and the segment the queries arrive on",
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "ipAddressType": "NONE",
                "coreNetworkEndpointId": endpoint_id,
                "segment": "production",
                "name": "cwan-source",
            }),
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "ipAddressType": "NONE",
                // The member's own `@default`: a source that names no range reports the
                // empty string rather than no member.
                "cidr": "",
                "coreNetworkEndpointId": endpoint_id,
                "segment": "production",
                "name": "cwan-source",
            }),
        ),
        (
            "neither a family nor a range named",
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
            }),
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                // `CreateAccessSourceInput$ipAddressType` declares a `@default` of IPV4.
                "ipAddressType": "IPV4",
                "cidr": "",
                "name": Value::Null,
                "coreNetworkEndpointId": Value::Null,
                "segment": Value::Null,
            }),
        ),
    ];

    for (case, body, expected) in rows {
        let created = emulator.create_source(body).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the create to be served, got {} with {}",
            created.status, created.body
        );
        let id = created.text("id");
        assert!(
            id.starts_with("as-"),
            "case {case:?}: expected an id this service mints, got {id:?}"
        );
        assert_eq!(
            created.text("arn"),
            format!("arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:access-source/{id}"),
            "case {case:?}: expected the ARN this service builds, got {:?}",
            created.text("arn")
        );
        assert_eq!(
            created.text("status"),
            "CREATING",
            "case {case:?}: a freshly minted source is still being provisioned, got {:?}",
            created.text("status")
        );
        let expected_members = expected.as_object().cloned().unwrap_or_default();
        for (member, value) in &expected_members {
            assert_eq!(
                created.member(member),
                value,
                "case {case:?}: expected the create to report {member} as {value}, got {}",
                created.member(member)
            );
        }

        // The get answers the same record the create did.
        let fetched = emulator.get_source(&id).await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?}: expected the get to be served, got {} with {}",
            fetched.status, fetched.body
        );
        for (member, value) in &expected_members {
            assert_eq!(
                fetched.member(member),
                value,
                "case {case:?}: expected the get to report the stored {member} as {value}, got \
                 {}",
                fetched.member(member)
            );
        }
        for member in ["id", "arn", "createdAt"] {
            assert_eq!(
                fetched.member(member),
                created.member(member),
                "case {case:?}: expected the get to report the stored {member}, got {}",
                fetched.member(member)
            );
        }

        // The list answers the same record the create did: the one source this id names.
        let listed = emulator.sources_listed(&format!("?id={id}")).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected the list to report the one source, got {listed:?}"
        );
        for (member, value) in &expected_members {
            assert_eq!(
                &reported(&listed[0], member),
                value,
                "case {case:?}: expected the list to report the stored {member}, got {}",
                reported(&listed[0], member)
            );
        }
        for member in ["id", "arn", "createdAt"] {
            assert_eq!(
                reported(&listed[0], member),
                created.member(member).clone(),
                "case {case:?}: expected the list to report the stored {member}, got {}",
                reported(&listed[0], member)
            );
        }
    }
}

#[tokio::test]
async fn the_list_narrows_by_the_members_an_access_source_is_spelled_with() {
    let emulator = Emulator::new();
    let (resolver_id, first_view) = emulator.view_for("filters").await;
    let second = emulator
        .create_view(&resolver_id, json!({ "name": "second-view" }))
        .await;
    assert_eq!(
        second.status, 200,
        "setup must mint a second DNS view, got {} with {}",
        second.status, second.body
    );
    let second_view = second.text("id");
    let endpoint_id = emulator.endpoint_for(&resolver_id, "cwan-filter").await;

    let one = emulator
        .create_source(json!({
            "dnsViewId": first_view,
            "protocol": "DO53",
            "ipAddressType": "IPV4",
            "cidr": "52.94.0.0/16",
            "name": "alpha",
        }))
        .await;
    let two = emulator
        .create_source(json!({
            "dnsViewId": first_view,
            "protocol": "DOH",
            "ipAddressType": "IPV6",
            "cidr": "2001:db8::/32",
            "name": "beta",
        }))
        .await;
    let three = emulator
        .create_source(json!({
            "dnsViewId": second_view,
            "protocol": "DOT",
            "ipAddressType": "NONE",
            "coreNetworkEndpointId": endpoint_id,
            "segment": "staging",
        }))
        .await;
    for (case, answer) in [("one", &one), ("two", &two), ("three", &three)] {
        assert_eq!(
            answer.status, 200,
            "case {case:?}: setup must mint a source, got {} with {}",
            answer.status, answer.body
        );
    }
    let (one, two, three) = (one.text("id"), two.text("id"), three.text("id"));

    // Rows: one per member a source can be selected by, plus the two ways several keys and
    // several values compose.
    let rows: Vec<(&str, String, Vec<&String>)> = vec![
        ("no filter at all", String::new(), vec![&one, &two, &three]),
        ("by id", format!("?id={two}"), vec![&two]),
        (
            "by arn",
            format!("?arn=arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:access-source/{three}"),
            vec![&three],
        ),
        (
            "by the parent view",
            format!("?dnsViewId={first_view}"),
            vec![&one, &two],
        ),
        ("by protocol", "?protocol=DOH".to_string(), vec![&two]),
        (
            "by address family",
            "?ipAddressType=IPV4".to_string(),
            vec![&one],
        ),
        ("by range", "?cidr=2001:db8::/32".to_string(), vec![&two]),
        ("by name", "?name=alpha".to_string(), vec![&one]),
        ("by segment", "?segment=staging".to_string(), vec![&three]),
        (
            "by core network endpoint",
            format!("?coreNetworkEndpointId={endpoint_id}"),
            vec![&three],
        ),
        (
            "two values of one key widen the page",
            "?protocol=DO53&protocol=DOT".to_string(),
            vec![&one, &three],
        ),
        (
            "two keys narrow it",
            format!("?dnsViewId={first_view}&protocol=DOH"),
            vec![&two],
        ),
        (
            "a value no source holds reports nothing",
            "?name=nobody".to_string(),
            vec![],
        ),
        (
            "the empty value selects the sources that hold none",
            "?cidr=".to_string(),
            vec![&three],
        ),
    ];

    for (case, query, expected) in rows {
        let expected: BTreeSet<String> = expected.into_iter().cloned().collect();
        let actual: BTreeSet<String> = emulator.source_ids(&query).await.into_iter().collect();
        assert_eq!(
            actual, expected,
            "case {case:?} ({query:?}): expected {expected:?}, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn a_filter_key_no_member_of_the_listed_item_is_spelled_with_is_refused() {
    let emulator = Emulator::new();

    // Rows: a member of ANOTHER list's item, a member of this one spelled differently, a
    // member of this item that is not a single string, and a key that names nothing at all.
    for (case, query, key) in [
        (
            "a member of the core network endpoint item",
            "?globalResolverId=gr-000000000001",
            "globalResolverId",
        ),
        ("this item's member, miscased", "?Name=alpha", "Name"),
        ("a timestamp member", "?createdAt=2026-01-01", "createdAt"),
        ("a key that names nothing", "?bogus=1", "bogus"),
    ] {
        let answer = emulator.list_sources(query).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected the modelled 400, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {case:?}: expected the modelled error, got {:?}",
            answer.error_type
        );
        let message = answer.text("message");
        assert!(
            message.contains(key) && message.contains("can be filtered by"),
            "case {case:?}: expected the refusal to name the key and the members, got \
             {message:?}"
        );
    }
}

#[tokio::test]
async fn walking_the_pages_of_a_view_reports_every_source_once() {
    let emulator = Emulator::new();
    let (_, view_id) = emulator.view_for("pages").await;

    let mut minted: Vec<String> = Vec::new();
    for index in 0..5u32 {
        let answer = emulator
            .create_source(json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "cidr": format!("52.{index}.0.0/16"),
            }))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {index}: setup must mint a source, got {} with {}",
            answer.status, answer.body
        );
        minted.push(answer.text("id"));
    }
    // The ids this service mints order by creation, which is the order a page resumes in.
    minted.sort();

    // Rows: a page of one item, of two, of exactly the whole set, and of more than it holds.
    for size in [1usize, 2, 5, 50] {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // One extra round than the pages needed, so a token that never clears is caught.
        for _ in 0..=minted.len() {
            let query = match &token {
                Some(token) => format!("?max_results={size}&next_token={token}"),
                None => format!("?max_results={size}"),
            };
            let answer = emulator.list_sources(&query).await;
            assert_eq!(
                answer.status, 200,
                "case {size}: expected the page to be served, got {} with {}",
                answer.status, answer.body
            );
            let page: Vec<String> = answer
                .member("accessSources")
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|item| item["id"].as_str().unwrap_or_default().to_string())
                .collect();
            assert!(
                page.len() <= size,
                "case {size}: expected at most {size} items in a page, got {}",
                page.len()
            );
            walked.extend(page);
            token = answer
                .member("nextToken")
                .as_str()
                .map(|token| token.to_string());
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            token, None,
            "case {size}: expected the last page to carry no resume token, got {token:?}"
        );
        assert_eq!(
            walked, minted,
            "case {size}: expected every source once, in id order, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_page_this_service_cannot_serve_is_the_modelled_400() {
    let emulator = Emulator::new();

    // Rows: a page smaller than one item, a page size that is not an integer, and tokens this
    // service never issued — one of another shape, one of another resource's family.
    for (case, query, member) in [
        ("a page of no items", "?max_results=0", "maxResults"),
        ("a negative page", "?max_results=-1", "maxResults"),
        ("a page size that is not a number", "?max_results=many", "maxResults"),
        ("a token of another shape", "?next_token=nope", "nextToken"),
        (
            "a token of another resource's family",
            "?next_token=cnep-000000000001",
            "nextToken",
        ),
    ] {
        let answer = emulator.list_sources(query).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected the modelled 400, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {case:?}: expected the modelled error, got {:?}",
            answer.error_type
        );
        let message = answer.text("message");
        assert!(
            message.starts_with(&format!("{member}: ")),
            "case {case:?}: expected the refusal to name {member}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_create_this_service_cannot_serve_is_the_modelled_refusal() {
    let emulator = Emulator::new();
    let (_, view_id) = emulator.view_for("refusals").await;

    // Rows: a parent that names nothing, a reference that names nothing, the members this
    // service reads itself (the range's grammar), and the two enum members the framework's
    // own pre-handler walk refuses before the handler runs.
    let rows: Vec<(&str, Value, u16, &str, &str)> = vec![
        (
            "a DNS view that names nothing",
            json!({ "dnsViewId": "dnsv-ffffffffffff", "protocol": "DO53" }),
            404,
            "ResourceNotFoundException",
            "[GR-ERR00309] No DnsView found with the ID: dnsv-ffffffffffff",
        ),
        (
            "a core network endpoint that names nothing",
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "coreNetworkEndpointId": "cnep-ffffffffffff",
            }),
            404,
            "ResourceNotFoundException",
            "[GR-ERR00309] No CoreNetworkEndpoint found with the ID: cnep-ffffffffffff",
        ),
        (
            "a range with no prefix length",
            json!({ "dnsViewId": view_id, "protocol": "DO53", "cidr": "10.0.0.0" }),
            400,
            "ValidationException",
            "cidr: ",
        ),
        (
            "a range whose prefix is wider than its family",
            json!({ "dnsViewId": view_id, "protocol": "DO53", "cidr": "10.0.0.0/33" }),
            400,
            "ValidationException",
            "cidr: ",
        ),
        (
            "a range that is not an address at all",
            json!({ "dnsViewId": view_id, "protocol": "DO53", "cidr": "office/8" }),
            400,
            "ValidationException",
            "cidr: ",
        ),
        (
            "a protocol outside the model's set",
            json!({ "dnsViewId": view_id, "protocol": "DOQ" }),
            400,
            "ValidationException",
            "at 'protocol' failed to satisfy constraint: Member must satisfy enum value set: \
             [DO53, DOH, DOT]",
        ),
        (
            "an address family outside the model's set",
            json!({
                "dnsViewId": view_id,
                "protocol": "DO53",
                "ipAddressType": "DUAL_STACK",
            }),
            400,
            "ValidationException",
            "at 'ipAddressType' failed to satisfy constraint: Member must satisfy enum value \
             set: [IPV4, IPV6, NONE]",
        ),
    ];

    for (case, body, status, error_type, message) in rows {
        let answer = emulator.create_source(body).await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status}, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, error_type,
            "case {case:?}: expected {error_type}, got {:?}",
            answer.error_type
        );
        assert!(
            answer.text("message").contains(message),
            "case {case:?}: expected a message stating {message:?}, got {:?}",
            answer.text("message")
        );
    }

    // A refused create persists nothing: the list still reports no source at all.
    let listed = emulator.sources_listed("").await;
    assert!(
        listed.is_empty(),
        "expected a refused create to store nothing, got {listed:?}"
    );

    // And an id that names no source is this service's own 404 on the read, too.
    let fetched = emulator.get_source("as-ffffffffffff").await;
    assert_eq!(
        fetched.status, 404,
        "expected the modelled 404 for an id that names nothing, got {} with {}",
        fetched.status, fetched.body
    );
    assert_eq!(
        fetched.text("message"),
        "[GR-ERR00309] No AccessSource found with the ID: as-ffffffffffff",
        "expected this service's not-found wording, got {:?}",
        fetched.text("message")
    );
    assert_eq!(
        fetched.text("resourceType"),
        "AccessSource",
        "expected the refusal to state the kind, got {:?}",
        fetched.text("resourceType")
    );
    assert_eq!(
        fetched.text("resourceId"),
        "as-ffffffffffff",
        "expected the refusal to state the id, got {:?}",
        fetched.text("resourceId")
    );
}

#[tokio::test]
async fn a_replayed_client_token_answers_with_the_one_source_it_minted() {
    let emulator = Emulator::new();
    let (_, view_id) = emulator.view_for("idempotency").await;
    let asked = json!({
        "dnsViewId": view_id,
        "protocol": "DO53",
        "ipAddressType": "IPV4",
        "cidr": "52.94.0.0/16",
        "clientToken": "a-token-of-this-caller",
    });

    let first = emulator.create_source(asked.clone()).await;
    assert_eq!(
        first.status, 200,
        "expected the first create to be served, got {} with {}",
        first.status, first.body
    );
    let id = first.text("id");

    // Rows: the same request replayed, and the same token asking for a different source.
    let replay = emulator.create_source(asked.clone()).await;
    assert_eq!(
        replay.status, 200,
        "expected the replay to be served, got {} with {}",
        replay.status, replay.body
    );
    assert_eq!(
        replay.text("id"),
        id,
        "expected the replay to answer with the source the token minted, got {:?}",
        replay.text("id")
    );
    assert_eq!(
        emulator.source_ids("").await,
        vec![id.clone()],
        "expected the replay to have minted nothing new"
    );

    let mut different = asked.as_object().cloned().unwrap_or_default();
    different.insert("cidr".to_string(), json!("192.0.2.0/24"));
    let conflict = emulator.create_source(Value::Object(different)).await;
    assert_eq!(
        conflict.status, 409,
        "expected the modelled 409 for a token reused with other parameters, got {} with {}",
        conflict.status, conflict.body
    );
    assert_eq!(
        conflict.error_type, "ConflictException",
        "expected the modelled error, got {:?}",
        conflict.error_type
    );
    assert_eq!(
        emulator.source_ids("").await,
        vec![id],
        "expected the refused create to have minted nothing"
    );
}

#[tokio::test]
async fn the_clock_alone_turns_a_creating_source_operational() {
    let emulator = Emulator::new();
    let (_, view_id) = emulator.view_for("lifecycle").await;

    let created = emulator
        .create_source(json!({
            "dnsViewId": view_id,
            "protocol": "DO53",
            "cidr": "52.94.0.0/16",
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "expected the create to be served, got {} with {}",
        created.status, created.body
    );
    let id = created.text("id");
    assert_eq!(
        created.text("status"),
        "CREATING",
        "expected a freshly minted source to be provisioning, got {:?}",
        created.text("status")
    );

    // The transition is owed by the CLOCK, so the test looks again for the condition rather
    // than waiting a fixed span. Nothing but the passage of time happens in between.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let status = loop {
        let items = emulator.sources_listed(&format!("?id={id}")).await;
        let status = items
            .first()
            .map(|item| reported(item, "status"))
            .unwrap_or(Value::Null);
        if status == json!("OPERATIONAL") || Instant::now() >= deadline {
            break status;
        }
        std::thread::sleep(POLL_PAUSE);
    };
    assert_eq!(
        status,
        json!("OPERATIONAL"),
        "expected the clock to have made the source operational, got {status}"
    );

    // And the status it has reached is what the list selects it by.
    assert_eq!(
        emulator.source_ids("?status=OPERATIONAL").await,
        vec![id],
        "expected the list to select the source by the status it reached"
    );
    assert!(
        emulator.source_ids("?status=DELETING").await.is_empty(),
        "expected no source in a status none has reached"
    );
}

#[tokio::test]
async fn an_access_source_is_addressed_by_its_own_arn_through_the_tag_family() {
    let emulator = Emulator::new();
    let (_, view_id) = emulator.view_for("tags").await;

    let created = emulator
        .create_source(json!({
            "dnsViewId": view_id,
            "protocol": "DO53",
            "cidr": "52.94.0.0/16",
            "tags": { "created-with": "a-tag" },
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "expected the create to be served, got {} with {}",
        created.status, created.body
    );
    let arn = created.text("arn");

    // Rows: the tags the create carried, one added through the tag family, and one removed.
    let listed = emulator.list_tags(&arn).await;
    assert_eq!(
        listed.member("tags"),
        &json!({ "created-with": "a-tag" }),
        "expected the tags the create carried, got {}",
        listed.member("tags")
    );

    let tagged = emulator.tag(&arn, json!({ "added": "later" })).await;
    assert_eq!(
        tagged.status, 200,
        "expected the tag call to be served, got {} with {}",
        tagged.status, tagged.body
    );
    assert_eq!(
        emulator.list_tags(&arn).await.member("tags"),
        &json!({ "created-with": "a-tag", "added": "later" }),
        "expected both tags on the source"
    );

    let untagged = emulator.untag(&arn, &["created-with"]).await;
    assert_eq!(
        untagged.status, 200,
        "expected the untag call to be served, got {} with {}",
        untagged.status, untagged.body
    );
    assert_eq!(
        emulator.list_tags(&arn).await.member("tags"),
        &json!({ "added": "later" }),
        "expected the removed tag to be gone"
    );
}
