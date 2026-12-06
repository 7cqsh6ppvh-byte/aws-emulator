// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteDBProxyEndpoint`.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, and each request is a real awsQuery form POST carrying the
//! SigV4 credential scope the router keys on. The assertions read the XML the emulator answers
//! with, so a handler that computed nothing could not pass them.
//!
//! The rule under test, asserted over a TABLE spanning the class it generalises over rather
//! than over one request: an accepted delete of a DB proxy endpoint takes the endpoint a caller
//! ADDED out of the service — "deletes a DBProxyEndpoint. Doing so removes the ability to
//! access the DB proxy using the endpoint that you defined" — so the delete answers the
//! endpoint as it stands with `deleting`, the name resolves no endpoint once the removal this
//! service owes comes due, and the proxy, its own default endpoint and the proxy's other
//! endpoints are left as they were; while a name that resolves no endpoint at all, the
//! proxy's DEFAULT endpoint — the one "RDS automatically creates ... for each DB proxy", which
//! leaves with the proxy rather than on its own — and an endpoint already on its way out are
//! each refused with the fault the model declares for that cause.
//!
//! A transition this service owes is waited for by polling a REPORTING call through the poll
//! loop this test target shares (`lifecycle_poll_loops::poll_until`), so the CONDITION is what
//! ends every wait below.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    db_proxy_default_endpoint_message, db_proxy_endpoint_already_deleting_message,
    db_proxy_endpoint_not_found_message, DB_PROXY_ENDPOINT_STATUS_AVAILABLE,
    DB_PROXY_ENDPOINT_STATUS_CREATING, DB_PROXY_ENDPOINT_STATUS_DELETING,
    DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY, DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE,
    NETWORK_TYPE_IPV4,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, call_in, emulator, expect_error, expect_ok, subtrees, text, texts, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A region other than [`REGION`], for the row that asks whether a delete reaches across
/// regions. RDS is regional, so an endpoint of one region is no endpoint of another.
const OTHER_REGION: &str = "eu-central-1";

/// One row of the retirement table: the proxy the endpoints hang off, the endpoint the delete
/// takes away, and the endpoint of the same proxy that must be left where it was.
struct RetirementCase {
    case: &'static str,
    /// The proxy both endpoints are added to, created by [`create_proxy`] for this row.
    proxy: &'static str,
    /// `EngineFamily` of that proxy (`smithy_query(query="shape", shape="EngineFamily")`:
    /// `MYSQL | POSTGRESQL | SQLSERVER`).
    engine_family: &'static str,
    /// `DBProxyEndpointName` of the endpoint this row deletes.
    endpoint: &'static str,
    /// Another endpoint of the SAME proxy, which the delete must leave alone.
    sibling: &'static str,
    /// The `TargetRole` the deleted endpoint was created with, or `None` where the create
    /// named none and the endpoint took that member's documented default ("The default is
    /// READ_WRITE").
    target_role: Option<&'static str>,
    /// `VpcSubnetIds` the deleted endpoint was placed in.
    subnets: &'static [&'static str],
    /// `EndpointNetworkType` the create asked for, or `None` for that member's default
    /// ("Default: IPV4").
    network_type: Option<&'static str>,
    /// Whether the delete is issued while the endpoint is still COMING UP, rather than once
    /// it has reached `available`: "a status of `available` means the endpoint is ready to
    /// handle requests" (`DBProxyEndpoint$Status`), and a delete does not need it to be ready.
    delete_while_coming_up: bool,
}

/// The rows differ along everything the delete could have been keyed to and must not be: the
/// `TargetRole` the endpoint serves (`smithy_query(query="shape",
/// shape="DBProxyEndpointTargetRole")`: `READ_WRITE | READ_ONLY`, plus the row that named none
/// and took the default), the `EndpointNetworkType` it was placed on
/// (`smithy_query(query="shape", shape="EndpointNetworkType")`: `IPV4 | IPV6 | DUAL`), how many
/// subnets it was placed in, the `EngineFamily` of the proxy behind it — including the one
/// family this emulator speaks no wire for, so the rows span endpoints that published a
/// listener of their own and endpoints that published a DNS-form address — and the STATUS the
/// endpoint is in when the delete arrives, which is `creating` for one row and `available` for
/// the rest.
const RETIREMENT_CASES: &[RetirementCase] = &[
    RetirementCase {
        case: "a MySQL proxy endpoint with the role and network type left out",
        proxy: "emu-pxr-mysql",
        engine_family: "MYSQL",
        endpoint: "emu-pxr-readwrite",
        sibling: "emu-pxr-kept",
        target_role: None,
        subnets: &["subnet-0a1b2c3d"],
        network_type: None,
        delete_while_coming_up: false,
    },
    RetirementCase {
        case: "a read-only PostgreSQL proxy endpoint deleted while it is still coming up",
        proxy: "emu-pxr-postgres",
        engine_family: "POSTGRESQL",
        endpoint: "emu-pxr-readonly",
        sibling: "emu-pxr-postgres-kept",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY),
        subnets: &["subnet-0a1b2c3d", "subnet-1b2c3d4e"],
        network_type: Some("IPV6"),
        delete_while_coming_up: true,
    },
    RetirementCase {
        case: "an endpoint of a SQL Server proxy, whose wire this emulator does not speak",
        proxy: "emu-pxr-sqlserver",
        engine_family: "SQLSERVER",
        endpoint: "emu-pxr-sqlserver-endpoint",
        sibling: "emu-pxr-sqlserver-kept",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE),
        subnets: &[
            "subnet-0a1b2c3d",
            "subnet-1b2c3d4e",
            "subnet-2c3d4e5f6a7b8c9d0",
        ],
        network_type: Some("DUAL"),
        delete_while_coming_up: false,
    },
];

/// `CreateDBProxy` for `proxy`, in one subnet and with no security group of its own.
async fn create_proxy(router: &MultiServiceRouter, case: &str, proxy: &str, family: &str) {
    expect_ok(
        case,
        call(
            router,
            "CreateDBProxy",
            &[
                ("DBProxyName", proxy),
                ("EngineFamily", family),
                ("RoleArn", PROXY_ROLE_ARN),
                ("VpcSubnetIds.member.1", "subnet-0a1b2c3d"),
                // What `DefaultAuthScheme` requires of a create that asks for no end-to-end
                // IAM authentication: one authentication setting of the `SECRETS` scheme.
                ("Auth.member.1.AuthScheme", "SECRETS"),
                ("Auth.member.1.IAMAuth", "DISABLED"),
            ],
        )
        .await,
    );
}

/// `CreateDBProxyEndpoint` named `endpoint` on `proxy`, answered with the status and the body.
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

/// `DescribeDBProxyEndpoints` with `params`, answered with the status and the body.
async fn describe_endpoints<N: AsRef<str>, V: AsRef<str>>(
    router: &MultiServiceRouter,
    params: &[(N, V)],
) -> (u16, String) {
    call(router, "DescribeDBProxyEndpoints", params).await
}

/// `DeleteDBProxyEndpoint` for `endpoint`, answered with the status and the body.
async fn delete_endpoint(router: &MultiServiceRouter, endpoint: &str) -> (u16, String) {
    call(
        router,
        "DeleteDBProxyEndpoint",
        &[("DBProxyEndpointName", endpoint)],
    )
    .await
}

/// Stand the proxy and both endpoints of one row up, with the deleted endpoint in the status
/// that row's delete arrives in.
async fn stand_up(router: &MultiServiceRouter, row: &RetirementCase) {
    create_proxy(router, row.case, row.proxy, row.engine_family).await;
    expect_ok(
        row.case,
        create_endpoint(
            router,
            row.proxy,
            row.endpoint,
            row.target_role,
            row.subnets,
            row.network_type,
        )
        .await,
    );
    expect_ok(
        row.case,
        create_endpoint(router, row.proxy, row.sibling, None, &["subnet-0a1b2c3d"], None).await,
    );
    if row.delete_while_coming_up {
        // The create answers `creating`, so this row's delete arrives while the endpoint is
        // still being brought up — nothing is waited for.
        return;
    }
    for endpoint in [row.endpoint, row.sibling] {
        let params = [("DBProxyEndpointName", endpoint)];
        poll_until(
            row.case,
            "the created proxy endpoint",
            || describe_endpoints(router, &params),
            |status, body| {
                status == 200 && text(body, "Status") == DB_PROXY_ENDPOINT_STATUS_AVAILABLE
            },
        )
        .await;
    }
}

#[tokio::test]
async fn an_accepted_delete_takes_the_added_endpoint_out_of_the_service() {
    let router = emulator();
    for row in RETIREMENT_CASES {
        stand_up(&router, row).await;

        // The delete is ACCEPTED, and answers the endpoint as it stands: every member the
        // report of that endpoint carried, with the status it is leaving in.
        let body = expect_ok(row.case, delete_endpoint(&router, row.endpoint).await);
        for (element, expected) in [
            ("DBProxyEndpointName", row.endpoint.to_string()),
            ("DBProxyName", row.proxy.to_string()),
            (
                "DBProxyEndpointArn",
                format!(
                    "arn:aws:rds:{REGION}:{ACCOUNT}:db-proxy-endpoint:{}",
                    row.endpoint
                ),
            ),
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
            // proxy": this one existed because a caller created it, so it is not.
            ("IsDefault", "false".to_string()),
            // The endpoint is on its way out from here on, whichever status it was in when
            // the delete arrived.
            ("Status", DB_PROXY_ENDPOINT_STATUS_DELETING.to_string()),
        ] {
            let actual = text(&body, element);
            assert_eq!(
                actual, expected,
                "case {:?}: expected {element} {expected:?}, got {actual:?} in {body}",
                row.case
            );
        }
        let subnets = subtrees(&body, "VpcSubnetIds")
            .first()
            .map(|list| texts(list, "member"))
            .unwrap_or_default();
        assert_eq!(
            subnets, row.subnets,
            "case {:?}: expected the deleted endpoint to report the subnets it was placed in \
             {:?}, got {subnets:?} in {body}",
            row.case, row.subnets
        );

        // A read of the endpoint reports the same thing the delete answered, until the removal
        // this service owes has come due and taken the record away.
        let (status, reported) =
            describe_endpoints(&router, &[("DBProxyEndpointName", row.endpoint)]).await;
        assert!(
            (status == 200 && text(&reported, "Status") == DB_PROXY_ENDPOINT_STATUS_DELETING)
                || status == 404,
            "case {:?}: an endpoint whose delete was accepted must report \
             {DB_PROXY_ENDPOINT_STATUS_DELETING:?} until it is gone, got {status} with \
             {reported}",
            row.case
        );

        // Once that removal is due the name resolves no endpoint at all: the signal a client
        // polls for.
        let gone_params = [("DBProxyEndpointName", row.endpoint)];
        poll_until(
            row.case,
            "the deleted proxy endpoint",
            || describe_endpoints(&router, &gone_params),
            |status, _| status == 404,
        )
        .await;
        let refused = expect_error(
            row.case,
            describe_endpoints(&router, &gone_params).await,
            404,
            "DBProxyEndpointNotFoundFault",
        );
        let expected = db_proxy_endpoint_not_found_message(row.endpoint);
        let actual = text(&refused, "Message");
        assert_eq!(
            actual, expected,
            "case {:?}: expected {expected:?}, got {actual:?} in {refused}",
            row.case
        );

        // And nothing ELSE of that proxy moved: the proxy still answers, it still publishes
        // the default endpoint RDS created with it, and the endpoint the delete did not name
        // is still there.
        let body = expect_ok(
            row.case,
            describe_endpoints(&router, &[("DBProxyName", row.proxy)]).await,
        );
        let mut expected = vec![row.proxy.to_string(), row.sibling.to_string()];
        expected.sort();
        let reported = texts(&body, "DBProxyEndpointName");
        assert_eq!(
            reported, expected,
            "case {:?}: expected the proxy's remaining endpoints {expected:?}, got {reported:?} \
             in {body}",
            row.case
        );
        let sibling = expect_ok(
            row.case,
            describe_endpoints(&router, &[("DBProxyEndpointName", row.sibling)]).await,
        );
        let status = text(&sibling, "Status");
        assert!(
            [
                DB_PROXY_ENDPOINT_STATUS_CREATING,
                DB_PROXY_ENDPOINT_STATUS_AVAILABLE
            ]
            .contains(&status.as_str()),
            "case {:?}: an endpoint the delete did not name must be left as it was, got \
             {status:?} in {sibling}",
            row.case
        );
    }
}

#[tokio::test]
async fn the_delete_refuses_every_name_that_resolves_no_endpoint_of_its_own() {
    let router = emulator();
    let row = &RETIREMENT_CASES[0];
    stand_up(&router, row).await;

    // "The DB proxy endpoint doesn't exist": a name no endpoint of this region is stored
    // under, and the name of an endpoint of ANOTHER region, since RDS is regional.
    for (case, region, named) in [
        ("a name that was never created", REGION, "emu-pxr-absent"),
        (
            "the name of an endpoint of another region",
            OTHER_REGION,
            row.endpoint,
        ),
    ] {
        let response = call_in(
            &router,
            region,
            "DeleteDBProxyEndpoint",
            &[("DBProxyEndpointName", named)],
        )
        .await;
        let refused = expect_error(case, response, 404, "DBProxyEndpointNotFoundFault");
        let expected = db_proxy_endpoint_not_found_message(named);
        let actual = text(&refused, "Message");
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?} in {refused}"
        );
    }

    // The endpoint of another region was not touched by the delete signed for it.
    let body = expect_ok(
        "the endpoint of the region that was not addressed",
        describe_endpoints(&router, &[("DBProxyEndpointName", row.endpoint)]).await,
    );
    let reported = text(&body, "DBProxyEndpointName");
    assert_eq!(
        reported, row.endpoint,
        "a delete signed for another region must leave this region's endpoint where it was, \
         got {reported:?} in {body}"
    );

    // "RDS automatically creates one endpoint for each DB proxy" under the proxy's own name:
    // that endpoint is the proxy's address rather than a resource a caller created, so it is
    // not a caller's to take away.
    let refused = expect_error(
        "the proxy's default endpoint",
        delete_endpoint(&router, row.proxy).await,
        400,
        "InvalidDBProxyEndpointStateFault",
    );
    let expected = db_proxy_default_endpoint_message(row.proxy, row.proxy);
    let actual = text(&refused, "Message");
    assert_eq!(
        actual, expected,
        "expected {expected:?}, got {actual:?} in {refused}"
    );
    let body = expect_ok(
        "the proxy's default endpoint",
        describe_endpoints(&router, &[("DBProxyEndpointName", row.proxy)]).await,
    );
    let reported = text(&body, "IsDefault");
    assert_eq!(
        reported, "true",
        "a refused delete must leave the proxy's default endpoint where it was, got \
         {reported:?} in {body}"
    );
}

#[tokio::test]
async fn an_endpoint_is_never_taken_away_twice() {
    let router = emulator();
    let row = &RETIREMENT_CASES[0];
    stand_up(&router, row).await;
    expect_ok(row.case, delete_endpoint(&router, row.endpoint).await);

    // "You can't perform this operation while the DB proxy endpoint is in a particular state":
    // a second delete has nothing left to accept, so it is refused — as the state fault while
    // the endpoint is still on its way out, and as the not-found fault once the removal this
    // service owes has taken it away. Which of the two a given run sees depends only on
    // whether that removal already came due, and NEITHER is a second acceptance.
    let (status, refused) = delete_endpoint(&router, row.endpoint).await;
    let code = text(&refused, "Code");
    let message = text(&refused, "Message");
    let state_refusal = status == 400
        && code == "InvalidDBProxyEndpointStateFault"
        && message
            == db_proxy_endpoint_already_deleting_message(
                row.endpoint,
                DB_PROXY_ENDPOINT_STATUS_DELETING,
            );
    let gone_refusal = status == 404
        && code == "DBProxyEndpointNotFoundFault"
        && message == db_proxy_endpoint_not_found_message(row.endpoint);
    assert!(
        state_refusal || gone_refusal,
        "case {:?}: a second delete of one endpoint must be refused, got {status} with \
         {refused}",
        row.case
    );

    // The proxy and the endpoint the deletes did not name are still there either way.
    let body = expect_ok(
        row.case,
        describe_endpoints(&router, &[("DBProxyEndpointName", row.sibling)]).await,
    );
    let reported = text(&body, "DBProxyEndpointName");
    assert_eq!(
        reported, row.sibling,
        "case {:?}: expected the endpoint the delete did not name to be left where it was, got \
         {reported:?} in {body}",
        row.case
    );
}

#[tokio::test]
async fn an_endpoint_of_a_proxy_on_its_way_out_is_not_a_callers_to_delete() {
    let router = emulator();
    let row = &RETIREMENT_CASES[0];
    stand_up(&router, row).await;

    // A proxy's delete takes its endpoints with it, so each of them is already leaving: there
    // is nothing left for a delete of one of them to accept. Once the proxy is gone its
    // endpoints are gone too, which is the not-found fault.
    expect_ok(
        row.case,
        call(&router, "DeleteDBProxy", &[("DBProxyName", row.proxy)]).await,
    );
    let (status, refused) = delete_endpoint(&router, row.endpoint).await;
    let code = text(&refused, "Code");
    let message = text(&refused, "Message");
    let state_refusal = status == 400
        && code == "InvalidDBProxyEndpointStateFault"
        && message
            == db_proxy_endpoint_already_deleting_message(
                row.endpoint,
                DB_PROXY_ENDPOINT_STATUS_DELETING,
            );
    let gone_refusal = status == 404
        && code == "DBProxyEndpointNotFoundFault"
        && message == db_proxy_endpoint_not_found_message(row.endpoint);
    assert!(
        state_refusal || gone_refusal,
        "case {:?}: an endpoint of a proxy on its way out takes no delete of its own, got \
         {status} with {refused}",
        row.case
    );

    // And the proxy's removal still carries every endpoint of it away, as it did before.
    let kept_params = [("DBProxyEndpointName", row.sibling)];
    poll_until(
        row.case,
        "the endpoints of the removed proxy",
        || describe_endpoints(&router, &kept_params),
        |status, _| status == 404,
    )
    .await;
}
