// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DescribeClientVpnConnections`, driven over the wire the service
//! actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body
//! carries `Action=DescribeClientVpnConnections`, answered with XML (README.md /
//! OPERATIONS.md "Wire protocol"). ec2Query is selected by the `ec2` signing name in the
//! request's SigV4 credential scope, so every call here carries one.
//!
//! The rule under test is that the operation REPORTS THE CONNECTIONS THE STORE HOLDS for the
//! endpoint the request names — every active one, and every one that ended no longer ago than
//! the window this surface reports a terminated connection for — narrowed by the filters the
//! operation documents, paged in connection-id order, and refusing a request that names no
//! endpoint, an endpoint this account holds none of, a filter the operation does not document
//! or a page token this service did not mint.
//!
//! Every table row is a distinct input along what that generalises over: how many connections
//! an endpoint holds, whether a connection carries a user at all, which endpoint holds it,
//! which filter narrows the report and to what, which page size the request asks for, and how
//! long ago a terminated connection ended — the window's own bound and one step past it
//! included. The recorded case — a describe of one endpoint's connections — is ONE row of the
//! reporting table.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use ec2::ops::types::ClientVpnEndpoint;
use ec2::state::{
    CLIENT_VPN_CONNECTION_REPORTING_WINDOW, CLIENT_VPN_CONNECTION_STATUS_ACTIVE,
    ClientVpnConnectionSpec, ComAmazonawsEc2Amazonec2State as Ec2State,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, error_code, error_message, filters};
use super::wire::{Param, child, child_text, document, set_items};

/// The Region every call here is signed for. The Client VPN stores are per account rather
/// than per Region, so the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The ec2Query action under test.
const ACTION: &str = "DescribeClientVpnConnections";

/// EC2's answer to an authorized dry run, the status it carries it on, and its wording.
const DRY_RUN_CODE: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// The sentence EC2 answers `MissingParameter` with for a `@required` member of this surface
/// the request carried no value for, naming the member as the model spells it.
const MISSING_ENDPOINT_MESSAGE: &str =
    "The request must include the ClientVpnEndpointId parameter. Add the required parameter \
     and retry the request.";

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> Param {
    (key.to_string(), value.into())
}

fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One Client VPN endpoint, written the way `CreateClientVpnEndpoint` would, answering the
/// `ClientVpnEndpointId` it was minted with.
fn seed_endpoint(engine: &engine::InMemoryEngine, description: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some(description.to_string()),
            client_cidr_block: Some("10.100.0.0/22".to_string()),
            transport_protocol: Some("udp".to_string()),
            vpn_port: Some(443),
            ..Default::default()
        })
        .unwrap_or_else(|| panic!("the store must take the Client VPN endpoint {description:?}"))
}

/// One client connection of `endpoint_id`, written the way the endpoint's own VPN data plane
/// records one, answering the `ConnectionId` it was minted with.
fn seed_connection(
    engine: &engine::InMemoryEngine,
    endpoint_id: &str,
    username: Option<&str>,
    client_ip: &str,
) -> String {
    let connection = engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_connection(ClientVpnConnectionSpec {
            client_vpn_endpoint_id: endpoint_id.to_string(),
            username: username.map(str::to_string),
            common_name: Some(username.unwrap_or("client.example.com").to_string()),
            client_ip: Some(client_ip.to_string()),
            established_at: Some(SystemTime::now()),
        })
        .unwrap_or_else(|| panic!("the store must take a connection of {endpoint_id}"));
    connection
        .connection_id
        .unwrap_or_else(|| panic!("a stored connection of {endpoint_id} must carry an id"))
}

/// Move the end of `connection_id` `ago` into the past, the way the clock itself would have
/// once that much time had gone by since the connection was terminated.
///
/// Written straight onto the stored record so no test has to wait for a window measured in
/// minutes: the connection ended at that instant, and what this suite asserts is what a
/// reader is told about one that ended then.
fn backdate_end(engine: &engine::InMemoryEngine, connection_id: &str, ago: Duration) {
    let state = engine.state::<Ec2State>();
    let mut store = state.lock();
    let record = store
        .client_vpn_connections
        .get_mut(connection_id)
        .unwrap_or_else(|| panic!("the store must hold the connection {connection_id}"));
    let ended_at = SystemTime::now() - ago;
    record.ended_at = Some(ended_at);
    record.view.connection_end_time = Some(ec2::state::client_vpn_connection_time(ended_at));
}

/// Whether the store still holds a connection under `connection_id` — read without any call,
/// so an assertion on it is about persisted state rather than about a response.
fn stored(engine: &engine::InMemoryEngine, connection_id: &str) -> bool {
    engine
        .state::<Ec2State>()
        .lock()
        .client_vpn_connections
        .contains_key(connection_id)
}

/// One reported client connection, as the XML carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    connection_id: String,
    client_vpn_endpoint_id: Option<String>,
    username: Option<String>,
    client_ip: Option<String>,
    common_name: Option<String>,
    status: Option<String>,
    established_time: Option<String>,
    end_time: Option<String>,
    timestamp: Option<String>,
}

/// One describe call carrying `params`, as its HTTP status and XML body.
async fn describe(router: &MultiServiceRouter, params: &[Param]) -> (u16, String) {
    call(router, REGION, ACTION, params).await
}

/// One describe call that has to be served, answering its body.
async fn served(case: &str, router: &MultiServiceRouter, params: &[Param]) -> String {
    let (status, body) = describe(router, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {ACTION}, got {status} with body {body}"
    );
    body
}

/// The `connections` a successful answer carries, in the order it reported them.
fn reported(case: &str, body: &str) -> Vec<Reported> {
    let parsed = document(case, body);
    set_items(parsed.root_element(), "connections")
        .into_iter()
        .map(|item| Reported {
            connection_id: child_text(item, "connectionId").unwrap_or_default(),
            client_vpn_endpoint_id: child_text(item, "clientVpnEndpointId"),
            username: child_text(item, "username"),
            client_ip: child_text(item, "clientIp"),
            common_name: child_text(item, "commonName"),
            status: child(item, "status").and_then(|status| child_text(status, "code")),
            established_time: child_text(item, "connectionEstablishedTime"),
            end_time: child_text(item, "connectionEndTime"),
            timestamp: child_text(item, "timestamp"),
        })
        .collect()
}

/// The connection ids a successful answer reported, in the order it reported them.
fn reported_ids(case: &str, body: &str) -> Vec<String> {
    reported(case, body)
        .into_iter()
        .map(|connection| connection.connection_id)
        .collect()
}

/// The `nextToken` the answer carries, or `None` when it carries none.
fn next_token(case: &str, body: &str) -> Option<String> {
    let parsed = document(case, body);
    child_text(parsed.root_element(), "nextToken")
}

// ---------------------------------------------------------------------------
// What an endpoint's connections report
// ---------------------------------------------------------------------------

/// The username rows below select on: one holding several connections, one holding a single
/// connection, and one no endpoint has ever seen.
const BUSY_USER: &str = "alice";
const QUIET_USER: &str = "bob";
const UNKNOWN_USER: &str = "carol";

/// One endpoint, the connections on it, and a second endpoint holding one of its own — what
/// makes every assertion below about the endpoint the request NAMED.
struct Seeded {
    endpoint_id: String,
    other_endpoint_id: String,
    /// (username, connection id) for each connection of `endpoint_id`, in seeding order.
    connections: Vec<(Option<String>, String)>,
    /// The connection the other endpoint holds, for the same busy user.
    other_endpoint_connection: String,
}

/// Seed the two endpoints and their connections.
fn seed(engine: &engine::InMemoryEngine) -> Seeded {
    let endpoint_id = seed_endpoint(engine, "the endpoint under test");
    let other_endpoint_id = seed_endpoint(engine, "a second endpoint of the same account");
    let connections = vec![
        (
            Some(BUSY_USER.to_string()),
            seed_connection(engine, &endpoint_id, Some(BUSY_USER), "10.100.0.10"),
        ),
        (
            Some(BUSY_USER.to_string()),
            seed_connection(engine, &endpoint_id, Some(BUSY_USER), "10.100.0.11"),
        ),
        (
            Some(QUIET_USER.to_string()),
            seed_connection(engine, &endpoint_id, Some(QUIET_USER), "10.100.0.20"),
        ),
        (
            None,
            seed_connection(engine, &endpoint_id, None, "10.100.0.30"),
        ),
    ];
    let other_endpoint_connection =
        seed_connection(engine, &other_endpoint_id, Some(BUSY_USER), "10.100.0.40");
    Seeded {
        endpoint_id,
        other_endpoint_id,
        connections,
        other_endpoint_connection,
    }
}

/// RULE: a describe reports every connection the store holds FOR THE ENDPOINT THE REQUEST
/// NAMED, each with the members the store holds for it, and no connection of another
/// endpoint.
#[tokio::test]
async fn reports_every_connection_of_the_endpoint_the_request_names() {
    // Rows differing along how many connections the endpoint holds: an endpoint with several,
    // the second endpoint with exactly one, and an endpoint nobody has connected to.
    enum Which {
        UnderTest,
        Other,
        Untouched,
    }
    let rows: [(&str, Which); 3] = [
        ("an endpoint holding four connections", Which::UnderTest),
        ("an endpoint holding one connection", Which::Other),
        ("an endpoint nobody has connected to", Which::Untouched),
    ];

    for (case, which) in rows {
        let (router, engine) = emulator();
        let seeded = seed(&engine);
        let untouched = seed_endpoint(&engine, "an endpoint nobody has connected to");
        let (endpoint_id, expected) = match &which {
            Which::UnderTest => (
                seeded.endpoint_id.clone(),
                seeded
                    .connections
                    .iter()
                    .map(|(_, connection_id)| connection_id.clone())
                    .collect::<BTreeSet<String>>(),
            ),
            Which::Other => (
                seeded.other_endpoint_id.clone(),
                BTreeSet::from([seeded.other_endpoint_connection.clone()]),
            ),
            Which::Untouched => (untouched, BTreeSet::new()),
        };

        let body = served(case, &router, &[p("ClientVpnEndpointId", &endpoint_id)]).await;
        let connections = reported(case, &body);
        let ids: BTreeSet<String> = connections
            .iter()
            .map(|connection| connection.connection_id.clone())
            .collect();

        assert_eq!(
            ids, expected,
            "case {case:?}: expected the connections the store holds for {endpoint_id}, \
             got body {body}"
        );
        assert_eq!(
            next_token(case, &body),
            None,
            "case {case:?}: expected no nextToken for a report that fits in one page, \
             got body {body}"
        );
        for connection in &connections {
            assert_eq!(
                connection.client_vpn_endpoint_id.as_deref(),
                Some(endpoint_id.as_str()),
                "case {case:?}: expected every reported connection to carry the endpoint it \
                 belongs to, got {connection:?}"
            );
            assert_eq!(
                connection.status.as_deref(),
                Some(CLIENT_VPN_CONNECTION_STATUS_ACTIVE),
                "case {case:?}: expected a connection nothing has terminated to be reported \
                 active, got {connection:?}"
            );
            assert_eq!(
                connection.end_time, None,
                "case {case:?}: expected no connectionEndTime on a connection that is still \
                 up, got {connection:?}"
            );
            assert!(
                connection.client_ip.is_some()
                    && connection.common_name.is_some()
                    && connection.established_time.is_some()
                    && connection.timestamp.is_some(),
                "case {case:?}: expected the stored members of the connection to be reported, \
                 got {connection:?}"
            );
        }
        // The one connection the store holds no user for is reported WITHOUT a username, and
        // the ones it does are reported with theirs.
        if matches!(&which, Which::UnderTest) {
            let mut expected_users: Vec<Option<String>> = seeded
                .connections
                .iter()
                .map(|(username, _)| username.clone())
                .collect();
            expected_users.sort();
            let mut reported_users: Vec<Option<String>> = connections
                .iter()
                .map(|connection| connection.username.clone())
                .collect();
            reported_users.sort();
            assert_eq!(
                reported_users, expected_users,
                "case {case:?}: expected the user of each connection to be reported, and none \
                 for the one authenticated by certificate, got body {body}"
            );
        }
    }
}

/// RULE: a describe reports the same connections however often it is called — reading an
/// endpoint's connections changes nothing a later caller sees.
#[tokio::test]
async fn reporting_connections_changes_nothing_a_later_caller_sees() {
    let case = "two identical describes of the same endpoint";
    let (router, engine) = emulator();
    let seeded = seed(&engine);
    let params = [p("ClientVpnEndpointId", &seeded.endpoint_id)];

    let first = reported(case, &served(case, &router, &params).await);
    let second = reported(case, &served(case, &router, &params).await);

    let ids = |connections: &[Reported]| -> Vec<String> {
        connections
            .iter()
            .map(|connection| connection.connection_id.clone())
            .collect()
    };
    assert_eq!(
        ids(&first),
        ids(&second),
        "case {case:?}: expected the second describe to report what the first did, got \
         {first:?} then {second:?}"
    );
    let statuses = |connections: &[Reported]| -> Vec<Option<String>> {
        connections
            .iter()
            .map(|connection| connection.status.clone())
            .collect()
    };
    assert_eq!(
        statuses(&first),
        statuses(&second),
        "case {case:?}: expected no status to have moved because the report was read, got \
         {first:?} then {second:?}"
    );
}

// ---------------------------------------------------------------------------
// The filters the operation documents
// ---------------------------------------------------------------------------

/// One row of the filter table: what the case is, the `Filters` entries it sends (each a
/// filter name and its values), and the connections the report must then carry.
type FilterRow = (
    &'static str,
    Vec<(&'static str, Vec<String>)>,
    BTreeSet<String>,
);

/// RULE: `connection-id` and `username` each narrow the report to the connections OF THE
/// ENDPOINT NAMED whose member matches one of the filter's values, and several filters are
/// joined with AND.
#[tokio::test]
async fn narrows_the_report_by_the_filters_the_operation_documents() {
    let (router, engine) = emulator();
    let seeded = seed(&engine);
    let busy_first = seeded.connections[0].1.clone();
    let busy_second = seeded.connections[1].1.clone();
    let quiet = seeded.connections[2].1.clone();
    let certificate = seeded.connections[3].1.clone();

    // Rows differing along which documented filter narrows the report, how many values it
    // carries, how many connections it selects, and whether the two are combined.
    let rows: Vec<FilterRow> = vec![
        (
            "connection-id naming one connection of the endpoint",
            vec![("connection-id", vec![busy_first.clone()])],
            BTreeSet::from([busy_first.clone()]),
        ),
        (
            "connection-id naming two of them",
            vec![(
                "connection-id",
                vec![busy_first.clone(), quiet.clone()],
            )],
            BTreeSet::from([busy_first.clone(), quiet.clone()]),
        ),
        (
            "connection-id naming a connection of ANOTHER endpoint",
            vec![(
                "connection-id",
                vec![seeded.other_endpoint_connection.clone()],
            )],
            BTreeSet::new(),
        ),
        (
            "username holding several connections",
            vec![("username", vec![BUSY_USER.to_string()])],
            BTreeSet::from([busy_first.clone(), busy_second.clone()]),
        ),
        (
            "username holding exactly one",
            vec![("username", vec![QUIET_USER.to_string()])],
            BTreeSet::from([quiet.clone()]),
        ),
        (
            "username this endpoint has never seen",
            vec![("username", vec![UNKNOWN_USER.to_string()])],
            BTreeSet::new(),
        ),
        (
            "two usernames at once",
            vec![(
                "username",
                vec![BUSY_USER.to_string(), QUIET_USER.to_string()],
            )],
            BTreeSet::from([busy_first.clone(), busy_second.clone(), quiet.clone()]),
        ),
        (
            "connection-id and username that agree",
            vec![
                ("connection-id", vec![busy_second.clone()]),
                ("username", vec![BUSY_USER.to_string()]),
            ],
            BTreeSet::from([busy_second.clone()]),
        ),
        (
            "connection-id and username that disagree, joined with AND",
            vec![
                ("connection-id", vec![busy_second.clone()]),
                ("username", vec![QUIET_USER.to_string()]),
            ],
            BTreeSet::new(),
        ),
        (
            "username against the connection authenticated by certificate, which carries none",
            vec![("username", vec![certificate.clone()])],
            BTreeSet::new(),
        ),
        (
            "connection-id naming that certificate connection",
            vec![("connection-id", vec![certificate.clone()])],
            BTreeSet::from([certificate.clone()]),
        ),
    ];

    for (case, entries, expected) in rows {
        let mut params = vec![p("ClientVpnEndpointId", &seeded.endpoint_id)];
        let borrowed: Vec<(&str, Vec<&str>)> = entries
            .iter()
            .map(|(name, values)| (*name, values.iter().map(String::as_str).collect()))
            .collect();
        let entries: Vec<(&str, &[&str])> = borrowed
            .iter()
            .map(|(name, values)| (*name, values.as_slice()))
            .collect();
        params.extend(filters(&entries));

        let body = served(case, &router, &params).await;
        let ids: BTreeSet<String> = reported_ids(case, &body).into_iter().collect();

        assert_eq!(
            ids, expected,
            "case {case:?}: expected the filtered report to carry exactly those connections, \
             got body {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// Paging
// ---------------------------------------------------------------------------

/// How many connections the paging table seeds on one endpoint: more than the smallest page
/// the model publishes (`DescribeClientVpnConnectionsMaxResults`, `range 5..1000`), so a page
/// size at that floor leaves several pages to walk.
const PAGED_CONNECTIONS: usize = 12;

/// RULE: a report is paged in connection-id order — each page carries at most `MaxResults`
/// connections, a `nextToken` only while another follows, and walking the tokens visits every
/// connection of the endpoint exactly once.
#[tokio::test]
async fn pages_the_report_in_connection_id_order() {
    // Rows differing along the page size: the published floor, a size that does not divide
    // the total, one page exactly, and the default a request that names none gets.
    let rows: [(&str, Option<i32>); 5] = [
        ("the smallest page the model publishes", Some(5)),
        ("a page size that does not divide the total", Some(7)),
        ("a page that holds every connection exactly", Some(12)),
        ("the largest page the model publishes", Some(1000)),
        ("no page size at all", None),
    ];

    for (case, max_results) in rows {
        let (router, engine) = emulator();
        let endpoint_id = seed_endpoint(&engine, "the paged endpoint");
        let other_endpoint_id = seed_endpoint(&engine, "an endpoint the pages must not reach");
        let mut seeded: Vec<String> = Vec::new();
        for index in 0..PAGED_CONNECTIONS {
            seeded.push(seed_connection(
                &engine,
                &endpoint_id,
                Some(BUSY_USER),
                &format!("10.100.1.{index}"),
            ));
        }
        seed_connection(
            &engine,
            &other_endpoint_id,
            Some(BUSY_USER),
            "10.100.2.1",
        );
        seeded.sort();
        let limit = max_results.map_or(PAGED_CONNECTIONS, |size| {
            usize::try_from(size).unwrap_or(PAGED_CONNECTIONS)
        });

        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let mut params = vec![p("ClientVpnEndpointId", &endpoint_id)];
            if let Some(size) = max_results {
                params.push(p("MaxResults", size.to_string()));
            }
            if let Some(cursor) = token.as_deref() {
                params.push(p("NextToken", cursor));
            }
            let body = served(case, &router, &params).await;
            let page = reported_ids(case, &body);
            assert!(
                page.len() <= limit,
                "case {case:?}: expected at most {limit} connections in a page, got {} in \
                 body {body}",
                page.len()
            );
            walked.extend(page);
            token = next_token(case, &body);
            pages += 1;
            assert!(
                pages <= PAGED_CONNECTIONS + 1,
                "case {case:?}: expected the walk to end, got {pages} pages and token \
                 {token:?}"
            );
            if token.is_none() {
                break;
            }
        }

        let mut sorted = walked.clone();
        sorted.sort();
        assert_eq!(
            sorted, seeded,
            "case {case:?}: expected the walk to visit every connection of the endpoint \
             exactly once, got {walked:?}"
        );
        let mut ordered = walked.clone();
        ordered.sort();
        assert_eq!(
            walked, ordered,
            "case {case:?}: expected the pages to be reported in connection-id order, got \
             {walked:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The window a terminated connection is reported for
// ---------------------------------------------------------------------------

/// RULE: a connection that ended no longer ago than the reported window is still part of the
/// endpoint's report; one that ended further back than that is no longer a connection of the
/// endpoint at all, so nothing reports it and the store no longer holds it.
#[tokio::test]
async fn reports_a_terminated_connection_only_inside_the_window() {
    // Rows differing along how long ago the connection ended: the moment it ended, inside the
    // window, the window's own bound, and one step and far past it.
    let window = CLIENT_VPN_CONNECTION_REPORTING_WINDOW;
    let rows: [(&str, Duration, bool); 5] = [
        ("ended a moment ago", Duration::from_secs(0), true),
        ("ended well inside the window", window / 2, true),
        (
            "ended one second short of the window",
            window - Duration::from_secs(1),
            true,
        ),
        (
            "ended one second past the window",
            window + Duration::from_secs(1),
            false,
        ),
        ("ended far past the window", window * 3, false),
    ];

    for (case, ago, still_reported) in rows {
        let (router, engine) = emulator();
        let endpoint_id = seed_endpoint(&engine, "the endpoint under test");
        let ended = seed_connection(&engine, &endpoint_id, Some(BUSY_USER), "10.100.0.10");
        let still_up = seed_connection(&engine, &endpoint_id, Some(QUIET_USER), "10.100.0.20");
        backdate_end(&engine, &ended, ago);

        let body = served(case, &router, &[p("ClientVpnEndpointId", &endpoint_id)]).await;
        let ids: BTreeSet<String> = reported_ids(case, &body).into_iter().collect();

        assert_eq!(
            ids.contains(&ended),
            still_reported,
            "case {case:?}: expected a connection that ended {ago:?} ago to be reported: \
             {still_reported}, got body {body}"
        );
        assert_eq!(
            stored(&engine, &ended),
            still_reported,
            "case {case:?}: expected the store to hold the connection that ended {ago:?} \
             ago: {still_reported}"
        );
        assert!(
            ids.contains(&still_up),
            "case {case:?}: expected the connection that is still up to be reported whatever \
             became of the other, got body {body}"
        );
        if still_reported {
            let ended_connection = reported(case, &body)
                .into_iter()
                .find(|connection| connection.connection_id == ended)
                .unwrap_or_else(|| panic!("case {case:?}: the reported connection must be read"));
            assert!(
                ended_connection.end_time.is_some(),
                "case {case:?}: expected the end of a terminated connection to be reported, \
                 got {ended_connection:?}"
            );
        }
    }
}

/// RULE: a connection a terminate moved out of `active` is reported with the status and the
/// end time that write left on it — the report reads the store the writer wrote.
#[tokio::test]
async fn a_terminated_connection_round_trips_through_the_report() {
    let case = "terminate one connection, then describe the endpoint";
    let (router, engine) = emulator();
    let seeded = seed(&engine);
    let terminated = seeded.connections[0].1.clone();
    let untouched = seeded.connections[2].1.clone();

    let (status, body) = call(
        &router,
        REGION,
        "TerminateClientVpnConnections",
        &[
            p("ClientVpnEndpointId", &seeded.endpoint_id),
            p("ConnectionId", &terminated),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the terminate to be served, got {status} with body {body}"
    );

    let body = served(case, &router, &[p("ClientVpnEndpointId", &seeded.endpoint_id)]).await;
    let connections = reported(case, &body);
    let reported_terminated = connections
        .iter()
        .find(|connection| connection.connection_id == terminated)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the terminated connection must still be reported: {body}")
        });

    assert_ne!(
        reported_terminated.status.as_deref(),
        Some(CLIENT_VPN_CONNECTION_STATUS_ACTIVE),
        "case {case:?}: expected the terminated connection to have left active, got \
         {reported_terminated:?}"
    );
    assert!(
        reported_terminated.end_time.is_some(),
        "case {case:?}: expected the end time the terminate stamped to be reported, got \
         {reported_terminated:?}"
    );
    let reported_untouched = connections
        .iter()
        .find(|connection| connection.connection_id == untouched)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the connection nothing terminated must be reported: {body}")
        });
    assert_eq!(
        reported_untouched.status.as_deref(),
        Some(CLIENT_VPN_CONNECTION_STATUS_ACTIVE),
        "case {case:?}: expected the other connections to stay active, got \
         {reported_untouched:?}"
    );
}

/// RULE: a page token names a position in the report OF THE ENDPOINT it was minted for, so
/// presenting it back against another endpoint is refused rather than resuming inside a report
/// it never described — while presenting it back against its own endpoint resumes the walk.
#[tokio::test]
async fn a_page_token_resumes_only_the_report_it_was_minted_for() {
    let case = "a token minted for one endpoint, presented back against another";
    let (router, engine) = emulator();
    let mine = seed_endpoint(&engine, "the endpoint the token belongs to");
    let theirs = seed_endpoint(&engine, "another endpoint of the same account");
    let mut seeded: Vec<String> = Vec::new();
    for index in 0..6 {
        seeded.push(seed_connection(
            &engine,
            &mine,
            Some(BUSY_USER),
            &format!("10.100.3.{index}"),
        ));
        seed_connection(
            &engine,
            &theirs,
            Some(BUSY_USER),
            &format!("10.100.4.{index}"),
        );
    }
    seeded.sort();

    let first = served(
        case,
        &router,
        &[p("ClientVpnEndpointId", &mine), p("MaxResults", "5")],
    )
    .await;
    let token = next_token(case, &first).unwrap_or_else(|| {
        panic!("case {case:?}: a page short of the endpoint's connections must carry a token: {first}")
    });

    let (status, body) = describe(
        &router,
        &[
            p("ClientVpnEndpointId", &theirs),
            p("NextToken", token.clone()),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the token of another endpoint to be refused, got {status} \
         with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidPaginationToken",
        "case {case:?}: expected the InvalidPaginationToken code, got body {body}"
    );

    let resumed = served(
        case,
        &router,
        &[p("ClientVpnEndpointId", &mine), p("NextToken", token)],
    )
    .await;
    let mut walked = reported_ids(case, &first);
    walked.extend(reported_ids(case, &resumed));
    assert_eq!(
        walked, seeded,
        "case {case:?}: expected the token to resume its own report where the first page \
         ended, got {walked:?}"
    );
}

// ---------------------------------------------------------------------------
// What the operation refuses
// ---------------------------------------------------------------------------

/// RULE: a request this operation cannot serve is refused with the EC2 code for what is wrong
/// with it — a required parameter left out, an endpoint this account does not hold, a filter
/// the operation does not document, or a page token this service did not mint — and an
/// authorized dry run reports that outcome instead of a report.
#[tokio::test]
async fn refuses_a_request_it_cannot_serve() {
    let (router, engine) = emulator();
    let seeded = seed(&engine);

    // Rows differing along WHAT is wrong with the request.
    let rows: [(&str, Vec<Param>, u16, &str, &str); 7] = [
        (
            "no ClientVpnEndpointId at all",
            vec![],
            400,
            "MissingParameter",
            MISSING_ENDPOINT_MESSAGE,
        ),
        (
            "a ClientVpnEndpointId the request sent empty",
            vec![p("ClientVpnEndpointId", "")],
            400,
            "MissingParameter",
            MISSING_ENDPOINT_MESSAGE,
        ),
        (
            "an endpoint id this account holds no endpoint for",
            vec![p("ClientVpnEndpointId", "cvpn-endpoint-0123456789abcdef0")],
            400,
            "InvalidClientVpnEndpointId.NotFound",
            "Endpoint cvpn-endpoint-0123456789abcdef0 does not exist",
        ),
        (
            "a value that is not a Client VPN endpoint id at all",
            vec![p("ClientVpnEndpointId", "vpc-0123456789abcdef0")],
            400,
            "InvalidClientVpnEndpointId.NotFound",
            "Endpoint vpc-0123456789abcdef0 does not exist",
        ),
        (
            "a filter this operation does not document",
            {
                let mut params = vec![p("ClientVpnEndpointId", &seeded.endpoint_id)];
                params.extend(filters(&[("client-ip", &["10.100.0.10"])]));
                params
            },
            400,
            "InvalidFilter",
            "Filter name must be one of [connection-id, username]",
        ),
        (
            "a page token this service did not mint",
            vec![
                p("ClientVpnEndpointId", &seeded.endpoint_id),
                p("NextToken", "not-a-token-this-service-issued"),
            ],
            400,
            "InvalidPaginationToken",
            "The passed pagination token is invalid",
        ),
        (
            "an authorized dry run",
            vec![
                p("ClientVpnEndpointId", &seeded.endpoint_id),
                p("DryRun", "true"),
            ],
            DRY_RUN_STATUS,
            DRY_RUN_CODE,
            DRY_RUN_MESSAGE,
        ),
    ];

    for (case, params, expected_status, expected_code, expected_message) in rows {
        let (status, body) = describe(&router, &params).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected the {expected_code} code, got body {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_message,
            "case {case:?}: expected EC2's own sentence for that code, got body {body}"
        );
        // A refused request reads nothing and writes nothing: every connection the store held
        // is still there.
        for (_, connection_id) in &seeded.connections {
            assert!(
                stored(&engine, connection_id),
                "case {case:?}: expected the refusal to leave the connection \
                 {connection_id} stored"
            );
        }
    }
}
