// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHEN each stage of the lifecycle of an endpoint a caller ADDS to an
//! RDS proxy becomes observable, and for the whole chain a client drives with a poll loop:
//! create -> `available` -> rename -> `available` -> delete -> not found.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper this
//! test target has, as a real awsQuery form POST carrying the SigV4 credential scope the router
//! keys on. The assertions read the XML the emulator answers with, so a handler that computed
//! nothing could not pass them.
//!
//! The rule under test: a resource this service provisions INTO another one reaches its
//! terminal status one span after THAT resource became ready — the instant RECORDED on the
//! source's own record — not one span after the call that asked for it, so the span is charged
//! once per DEPENDENCY LEVEL and never once per call (`crate::state::provisioning_to`). An
//! endpoint added to a proxy that is already up is therefore reported `available` by the FIRST
//! `DescribeDBProxyEndpoints` after the create, while the create itself still answers the
//! `creating` it stored: a client that has polled the proxy ready does not pay a second poll
//! interval for the endpoint hanging off it, and the whole documented lifecycle settles inside a
//! bounded client budget. This is the same rule `cluster_endpoint_provisioning_span.rs` pins for
//! a custom endpoint of a DB cluster; the levels a caller drives ON a settled endpoint — the
//! rename and the delete — are each charged from the call that started them, which is what
//! leaves a polling client the transient `modifying` and `deleting` to see.
//!
//! The rows span what the rule generalises over: each `EngineFamily` a proxy can carry,
//! including the one family this emulator speaks no wire for (so the rows cover endpoints that
//! published a listener of their own and endpoints that published a DNS-form address), every
//! `TargetRole` plus the row that names none and takes the documented default, every
//! `EndpointNetworkType` plus the row that names none, one through three subnets, and more than
//! one endpoint on one proxy.
//!
//! Nothing here waits out a span of wall-clock: every wait is the shared poll loop
//! ([`crate::lifecycle_poll_loops::poll_until`]), which re-reads a REPORTING call until the
//! condition the case needs holds.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    db_proxy_endpoint_not_found_message, DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
    DB_PROXY_ENDPOINT_STATUS_CREATING, DB_PROXY_ENDPOINT_STATUS_DELETING,
    DB_PROXY_ENDPOINT_STATUS_MODIFYING, DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY,
    DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE, DB_PROXY_STATUS_AVAILABLE, NETWORK_TYPE_IPV4,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, subtrees, text, texts};
use crate::lifecycle_poll_loops::poll_until;

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// The subnets the proxies and endpoints below are placed in, in the order the rows take them.
const SUBNETS: [&str; 3] = [
    "subnet-0a1b2c3d",
    "subnet-1b2c3d4e",
    "subnet-2c3d4e5f6a7b8c9d0",
];

/// One proxy this suite adds endpoints to.
struct ProxyFixture {
    /// The `DBProxyName` the fixture's proxy is created under.
    proxy: &'static str,
    /// Its `EngineFamily` (`smithy_query(query="shape", shape="EngineFamily")`: `MYSQL |
    /// POSTGRESQL | SQLSERVER`).
    engine_family: &'static str,
}

/// Every family a proxy can carry: the two whose wire this emulator speaks, so their endpoints
/// publish a listener of their own, and the one it does not, whose endpoints publish the
/// DNS-form address RDS gives a proxy endpoint.
const FIXTURES: &[ProxyFixture] = &[
    ProxyFixture {
        proxy: "emu-pxspan-mysql",
        engine_family: "MYSQL",
    },
    ProxyFixture {
        proxy: "emu-pxspan-postgres",
        engine_family: "POSTGRESQL",
    },
    ProxyFixture {
        proxy: "emu-pxspan-sqlserver",
        engine_family: "SQLSERVER",
    },
];

/// `CreateDBProxy` for `proxy`, polled until it reports itself ready to handle requests — the
/// state a client is in when it adds an endpoint to a proxy.
async fn a_settled_proxy(router: &MultiServiceRouter, case: &str, proxy: &str, family: &str) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBProxy",
            &[
                ("DBProxyName", proxy),
                ("EngineFamily", family),
                ("RoleArn", PROXY_ROLE_ARN),
                ("VpcSubnetIds.member.1", SUBNETS[0]),
                // What `DefaultAuthScheme` requires of a create that asks for no end-to-end
                // IAM authentication: one authentication setting of the `SECRETS` scheme.
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.IAMAuth", "DISABLED"),
            ],
        )
        .await,
    );
    let params = [("DBProxyName", proxy.to_string())];
    poll_until(
        case,
        "the proxy reaching available",
        || call(router, "DescribeDBProxies", &params),
        |status, body| status == 200 && text(body, "Status") == DB_PROXY_STATUS_AVAILABLE,
    )
    .await;
}

/// `CreateDBProxyEndpoint` named `endpoint` on `proxy`, with the role, subnets and network type
/// the caller states.
async fn create_endpoint(
    router: &MultiServiceRouter,
    proxy: &str,
    endpoint: &str,
    target_role: Option<&str>,
    subnets: &[&str],
    network_type: Option<&str>,
) -> (u16, String) {
    let mut params: Vec<(String, String)> = vec![
        ("DBProxyName".to_string(), proxy.to_string()),
        ("DBProxyEndpointName".to_string(), endpoint.to_string()),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        params.push((
            format!("VpcSubnetIds.member.{}", index + 1),
            (*subnet).to_string(),
        ));
    }
    if let Some(role) = target_role {
        params.push(("TargetRole".to_string(), role.to_string()));
    }
    if let Some(network_type) = network_type {
        params.push(("EndpointNetworkType".to_string(), network_type.to_string()));
    }
    call(router, "CreateDBProxyEndpoint", &params).await
}

/// `DescribeDBProxyEndpoints` narrowed to one endpoint, as the HTTP status and the body.
async fn read_endpoint(router: &MultiServiceRouter, endpoint: &str) -> (u16, String) {
    call(
        router,
        "DescribeDBProxyEndpoints",
        &[("DBProxyEndpointName", endpoint)],
    )
    .await
}

/// ONE read of `endpoint` — the FIRST read a client makes after a call, which is what the rule
/// is about — asserted to report that one endpoint and nothing else, answered with its report.
async fn read_endpoint_once(router: &MultiServiceRouter, case: &str, endpoint: &str) -> String {
    let body = expect_ok(case, read_endpoint(router, endpoint).await);
    let reported = texts(&body, "DBProxyEndpointName");
    assert_eq!(
        reported,
        vec![endpoint.to_string()],
        "case {case:?}: a report narrowed to {endpoint} carries that one endpoint, got {body}"
    );
    body
}

/// Settle the PROXY's own span: an endpoint added to it and polled to `available` can only
/// report that once the instant one span after the proxy became ready has passed, so every later
/// endpoint of the same proxy is due the moment its create is accepted.
///
/// This is what makes the first-read assertion a statement about the SPAN and not about how fast
/// the host runs: it waits for a condition, never for a duration.
async fn past_the_proxys_span(router: &MultiServiceRouter, case: &str, proxy: &str) {
    let endpoint = format!("{proxy}-span");
    expect_ok(
        case,
        create_endpoint(router, proxy, &endpoint, None, &[SUBNETS[0]], None).await,
    );
    poll_until(
        case,
        "the first endpoint of the proxy reaching available",
        || read_endpoint(router, &endpoint),
        |status, body| status == 200 && text(body, "Status") == DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
    )
    .await;
}

/// Add `endpoint` to a proxy whose own span has elapsed and assert the create answers the
/// transient status it stored while the FIRST read after it reports the endpoint `available`,
/// answering with that read.
async fn available_to_the_first_read(
    router: &MultiServiceRouter,
    case: &str,
    proxy: &str,
    endpoint: &str,
    target_role: Option<&str>,
    subnets: &[&str],
    network_type: Option<&str>,
) -> String {
    let created = expect_ok(
        case,
        create_endpoint(router, proxy, endpoint, target_role, subnets, network_type).await,
    );
    let answered = text(&created, "Status");
    assert_eq!(
        answered, DB_PROXY_ENDPOINT_STATUS_CREATING,
        "case {case:?}: an accepted create answers the status it stored, expected \
         {DB_PROXY_ENDPOINT_STATUS_CREATING:?}, got {answered:?} in {created}"
    );
    let reported = read_endpoint_once(router, case, endpoint).await;
    let status = text(&reported, "Status");
    assert_eq!(
        status, DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
        "case {case:?}: an endpoint added to a proxy that is already up is available to the \
         first read after the create, expected {DB_PROXY_ENDPOINT_STATUS_AVAILABLE:?}, got \
         {status:?} in {reported}"
    );
    reported
}

/// One row of the first-read table: an endpoint added to one of [`FIXTURES`].
struct Row {
    case: &'static str,
    /// Which fixture the endpoint is added to.
    fixture: usize,
    endpoint: &'static str,
    /// `TargetRole`, or `None` for the row that names none and takes the documented default.
    target_role: Option<&'static str>,
    /// How many of [`SUBNETS`] the endpoint is placed in.
    subnets: usize,
    /// `EndpointNetworkType`, or `None` for the row that names none and takes its default.
    network_type: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a read-only endpoint of a MySQL proxy in one subnet",
        fixture: 0,
        endpoint: "emu-pxspan-my-readonly",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY),
        subnets: 1,
        network_type: None,
    },
    Row {
        case: "a second endpoint of that same proxy, read/write in two subnets",
        fixture: 0,
        endpoint: "emu-pxspan-my-readwrite",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE),
        subnets: 2,
        network_type: Some("DUAL"),
    },
    Row {
        case: "an endpoint of a PostgreSQL proxy with the role left out, in three subnets",
        fixture: 1,
        endpoint: "emu-pxspan-pg-default-role",
        target_role: None,
        subnets: 3,
        network_type: Some("IPV6"),
    },
    Row {
        case: "a read-only endpoint of a SQL Server proxy, whose wire this emulator does not \
               speak",
        fixture: 2,
        endpoint: "emu-pxspan-ss-readonly",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY),
        subnets: 2,
        network_type: Some("IPV4"),
    },
];

#[tokio::test]
async fn an_endpoint_added_to_a_settled_proxy_is_available_to_the_first_read_after_its_create() {
    let router = emulator();
    for fixture in FIXTURES {
        a_settled_proxy(&router, fixture.proxy, fixture.proxy, fixture.engine_family).await;
        past_the_proxys_span(&router, fixture.proxy, fixture.proxy).await;
    }

    for row in ROWS {
        let fixture = &FIXTURES[row.fixture];
        let reported = available_to_the_first_read(
            &router,
            row.case,
            fixture.proxy,
            row.endpoint,
            row.target_role,
            &SUBNETS[..row.subnets],
            row.network_type,
        )
        .await;
        // The endpoint that read reported is the one the row asked for, so the status above is
        // this endpoint's and not another's — and it carries what the request stated about it.
        for (member, expected) in [
            ("DBProxyEndpointName", row.endpoint.to_string()),
            ("DBProxyName", fixture.proxy.to_string()),
            (
                "TargetRole",
                row.target_role
                    .unwrap_or(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE)
                    .to_string(),
            ),
            (
                "EndpointNetworkType",
                row.network_type.unwrap_or(NETWORK_TYPE_IPV4).to_string(),
            ),
            // "Indicates whether this endpoint is the default endpoint for the associated DB
            // proxy": this one exists because a caller created it, so it is not.
            ("IsDefault", "false".to_string()),
        ] {
            let actual = text(&reported, member);
            assert_eq!(
                actual, expected,
                "case {:?}: expected {member} {expected:?}, got {actual:?} in {reported}",
                row.case
            );
        }
        let placed_in = subtrees(&reported, "VpcSubnetIds")
            .first()
            .map(|list| texts(list, "member"))
            .unwrap_or_default();
        assert_eq!(
            placed_in,
            &SUBNETS[..row.subnets],
            "case {:?}: expected the endpoint to report the subnets it was placed in, got \
             {placed_in:?} in {reported}",
            row.case
        );
    }
}

/// The address a proxy publishes for itself, read off `DescribeDBProxies`.
async fn proxy_endpoint_address(router: &MultiServiceRouter, case: &str, proxy: &str) -> String {
    let body = expect_ok(
        case,
        call(router, "DescribeDBProxies", &[("DBProxyName", proxy)]).await,
    );
    let address = text(&body, "Endpoint");
    assert!(
        !address.is_empty(),
        "case {case:?}: the proxy must publish an endpoint of its own, got {body}"
    );
    address
}

/// The whole lifecycle of one row's endpoint, driven the way a client drives it: with a poll
/// loop over reporting calls and nothing else between the stages.
async fn drive_the_lifecycle(router: &MultiServiceRouter, fixture: &ProxyFixture, endpoint: &str) {
    let case = fixture.proxy;
    a_settled_proxy(router, case, fixture.proxy, fixture.engine_family).await;
    past_the_proxys_span(router, case, fixture.proxy).await;

    // 1. The endpoint is added read-only and is available to the first read after the create.
    let reported = available_to_the_first_read(
        router,
        case,
        fixture.proxy,
        endpoint,
        Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY),
        &SUBNETS[..2],
        None,
    )
    .await;

    // 2. It is an address of its OWN: a session that arrives on it is served in the read-only
    //    role this endpoint has, which an address shared with the proxy's own default endpoint
    //    could not express — so the two differ, and only the proxy's own one is the default.
    let added_address = text(&reported, "Endpoint");
    let proxy_address = proxy_endpoint_address(router, case, fixture.proxy).await;
    assert_ne!(
        added_address, proxy_address,
        "case {case:?}: an endpoint a caller added must publish its own address, not the one \
         the proxy publishes ({proxy_address:?}), got {reported}"
    );
    let default_endpoint = read_endpoint_once(router, case, fixture.proxy).await;
    assert_eq!(
        text(&default_endpoint, "IsDefault"),
        "true",
        "case {case:?}: the endpoint RDS creates with the proxy is the default one, got \
         {default_endpoint}"
    );
    assert_eq!(
        text(&default_endpoint, "Endpoint"),
        proxy_address,
        "case {case:?}: the default endpoint publishes the proxy's own address, got \
         {default_endpoint}"
    );

    // 3. The rename is accepted and answers the transient status it stored, under the new name.
    let renamed = format!("{endpoint}-renamed");
    let modified = expect_ok(
        case,
        call(
            router,
            "ModifyDBProxyEndpoint",
            &[
                ("DBProxyEndpointName", endpoint),
                ("NewDBProxyEndpointName", renamed.as_str()),
            ],
        )
        .await,
    );
    for (member, expected) in [
        ("DBProxyEndpointName", renamed.clone()),
        ("Status", DB_PROXY_ENDPOINT_STATUS_MODIFYING.to_string()),
        // No member of this operation states the role, so the rename leaves it alone.
        (
            "TargetRole",
            DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY.to_string(),
        ),
    ] {
        let actual = text(&modified, member);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the rename to answer {member} {expected:?}, got {actual:?} \
             in {modified}"
        );
    }

    // 4. A polling client reads it back `available` under the NEW name, and the old name
    //    resolves no endpoint at all.
    let (settled, _polls) = poll_until(
        case,
        "the renamed endpoint reaching available",
        || read_endpoint(router, &renamed),
        |status, body| status == 200 && text(body, "Status") == DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
    )
    .await;
    assert_eq!(
        text(&settled, "DBProxyEndpointName"),
        renamed,
        "case {case:?}: the settled endpoint carries the name the rename gave it, got {settled}"
    );
    let under_the_old_name = expect_error(
        case,
        read_endpoint(router, endpoint).await,
        404,
        "DBProxyEndpointNotFoundFault",
    );
    assert_eq!(
        text(&under_the_old_name, "Message"),
        db_proxy_endpoint_not_found_message(endpoint),
        "case {case:?}: the name the rename released resolves no endpoint, got \
         {under_the_old_name}"
    );

    // 5. The delete is accepted and answers `deleting`.
    let deleting = expect_ok(
        case,
        call(
            router,
            "DeleteDBProxyEndpoint",
            &[("DBProxyEndpointName", renamed.as_str())],
        )
        .await,
    );
    assert_eq!(
        text(&deleting, "Status"),
        DB_PROXY_ENDPOINT_STATUS_DELETING,
        "case {case:?}: an accepted delete answers the status it stored, got {deleting}"
    );

    // 6. And the completion signal the client polls for arrives: the endpoint ceases to
    //    resolve, which is the modelled 404 fault worded for the name the request carried.
    let (gone, _polls) = poll_until(
        case,
        "the deleted endpoint ceasing to resolve",
        || read_endpoint(router, &renamed),
        |status, _body| status == 404,
    )
    .await;
    for (member, expected) in [
        ("Code", "DBProxyEndpointNotFoundFault".to_string()),
        ("Message", db_proxy_endpoint_not_found_message(&renamed)),
    ] {
        let actual = text(&gone, member);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the not-found refusal to carry {member} {expected:?}, got \
             {actual:?} in {gone}"
        );
    }

    // 7. The proxy and its own endpoint are untouched by all of it: only the endpoint the
    //    caller added left the service.
    let after = proxy_endpoint_address(router, case, fixture.proxy).await;
    assert_eq!(
        after, proxy_address,
        "case {case:?}: the proxy keeps the address it published, got {after:?}"
    );
    let default_after = read_endpoint_once(router, case, fixture.proxy).await;
    assert_eq!(
        text(&default_after, "Status"),
        DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
        "case {case:?}: the proxy's own endpoint still handles requests, got {default_after}"
    );
}

#[tokio::test]
async fn the_whole_lifecycle_of_an_added_endpoint_settles_for_a_polling_client() {
    let router = emulator();
    // One family whose wire this emulator speaks and one it does not: the chain is the same for
    // both, which is what makes it a statement about the lifecycle rather than about the wire.
    for (fixture, endpoint) in [
        (
            ProxyFixture {
                proxy: "emu-pxlife-mysql",
                engine_family: "MYSQL",
            },
            "emu-pxlife-my-readonly",
        ),
        (
            ProxyFixture {
                proxy: "emu-pxlife-sqlserver",
                engine_family: "SQLSERVER",
            },
            "emu-pxlife-ss-readonly",
        ),
    ] {
        drive_the_lifecycle(&router, &fixture, endpoint).await;
    }
}
