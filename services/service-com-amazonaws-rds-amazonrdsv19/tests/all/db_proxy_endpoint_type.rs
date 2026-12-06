// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the KIND of endpoint every report of a DB proxy endpoint answers with.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, and each request is a real awsQuery form POST carrying the
//! SigV4 credential scope the router keys on. The assertions read the XML the emulator answers
//! with, so a handler that computed nothing could not pass them.
//!
//! The rule under test, asserted over a TABLE spanning the class it generalises over rather
//! than over one request: every answer that carries a DB proxy endpoint reports WHICH KIND of
//! endpoint of its proxy it is — `CUSTOM` for one a caller associated with the proxy ("for
//! Aurora DB clusters, you can associate additional endpoints with the same DB proxy",
//! `DBProxyEndpoint`) and the complementary value for the one RDS created with the proxy ("RDS
//! automatically creates one endpoint for each DB proxy") — so the member is present on every
//! endpoint of every operation that answers one, and it agrees with the `IsDefault` flag beside
//! it ("indicates whether this endpoint is the default endpoint for the associated DB proxy",
//! `DBProxyEndpoint$IsDefault`) for every endpoint in the report.
//!
//! The rows differ along what the rule generalises over: which operation answers the endpoint
//! (`CreateDBProxyEndpoint`, `DescribeDBProxyEndpoints` narrowed and unnarrowed,
//! `ModifyDBProxyEndpoint`, `DeleteDBProxyEndpoint`), whether the endpoint is the proxy's own or
//! one a caller added, how many endpoints one proxy carries, the `TargetRole` each was created
//! with (`smithy_query(query="shape", shape="DBProxyEndpointTargetRole")`: `READ_WRITE |
//! READ_ONLY`, plus the row that names none and takes the documented default), and the
//! `EngineFamily` of the proxy behind them (`smithy_query(query="shape", shape="EngineFamily")`:
//! `MYSQL | POSTGRESQL | SQLSERVER`), so the rows span both the families this emulator opens a
//! listener for and the one it does not.
//!
//! A transition this service owes is waited for by polling a REPORTING call through the poll
//! loop this test target shares (`lifecycle_poll_loops::poll_until`), so the CONDITION is what
//! ends every wait below.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    proxy_endpoint_type, DB_PROXY_ENDPOINT_STATUS_AVAILABLE, DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY,
    DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE, DB_PROXY_ENDPOINT_TYPE_CUSTOM,
    DB_PROXY_ENDPOINT_TYPE_DEFAULT,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts};
use crate::lifecycle_poll_loops::poll_until;

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A report that narrows nothing: every endpoint of the region the request was signed for.
const NO_NARROWING: [(&str, &str); 0] = [];

/// One row of the table: a proxy, and the endpoints a caller adds to it.
struct ProxyCase {
    case: &'static str,
    proxy: &'static str,
    engine_family: &'static str,
    /// Each endpoint `CreateDBProxyEndpoint` adds to that proxy: its `DBProxyEndpointName` and
    /// the `TargetRole` the create asks for, or `None` where it names none.
    added: &'static [(&'static str, Option<&'static str>)],
}

const PROXY_CASES: &[ProxyCase] = &[
    ProxyCase {
        case: "a proxy nobody added an endpoint to",
        proxy: "emu-pet-bare",
        engine_family: "SQLSERVER",
        added: &[],
    },
    ProxyCase {
        case: "a proxy with one added read-only endpoint",
        proxy: "emu-pet-single",
        engine_family: "POSTGRESQL",
        added: &[("emu-pet-single-ro", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY))],
    },
    ProxyCase {
        case: "a proxy with three added endpoints, one of them taking the default role",
        proxy: "emu-pet-trio",
        engine_family: "MYSQL",
        added: &[
            ("emu-pet-trio-a", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE)),
            ("emu-pet-trio-b", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY)),
            ("emu-pet-trio-c", None),
        ],
    },
];

/// `CreateDBProxy` for one row, in one subnet and with no security group of its own.
async fn create_proxy(router: &MultiServiceRouter, row: &ProxyCase) {
    expect_ok(
        row.case,
        call(
            router,
            "CreateDBProxy",
            &[
                ("DBProxyName", row.proxy),
                ("EngineFamily", row.engine_family),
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

/// `CreateDBProxyEndpoint` for one endpoint of one row, answered with the body.
async fn create_endpoint(
    router: &MultiServiceRouter,
    row: &ProxyCase,
    endpoint: &str,
    target_role: Option<&str>,
) -> String {
    let mut params: Vec<(&str, &str)> = vec![
        ("DBProxyName", row.proxy),
        ("DBProxyEndpointName", endpoint),
        ("VpcSubnetIds.member.1", "subnet-0a1b2c3d"),
    ];
    if let Some(role) = target_role {
        params.push(("TargetRole", role));
    }
    expect_ok(row.case, call(router, "CreateDBProxyEndpoint", &params).await)
}

/// `DescribeDBProxyEndpoints` with `params`, answered with the status and the body.
async fn describe_endpoints<N: AsRef<str>, V: AsRef<str>>(
    router: &MultiServiceRouter,
    params: &[(N, V)],
) -> (u16, String) {
    call(router, "DescribeDBProxyEndpoints", params).await
}

/// The endpoints of one row, in the order the report pages on: the proxy's own default
/// endpoint, which carries the proxy's name, and every endpoint added to it, by name ascending.
fn expected_names(row: &ProxyCase) -> Vec<String> {
    let mut names: Vec<String> = vec![row.proxy.to_string()];
    names.extend(row.added.iter().map(|(endpoint, _)| endpoint.to_string()));
    names.sort();
    names
}

/// Whether `name` names the DEFAULT endpoint of `row`'s proxy, which is the one RDS created with
/// the proxy and named after it rather than one a caller added.
fn is_default(row: &ProxyCase, name: &str) -> bool {
    name == row.proxy
}

/// The report of `row`'s proxy, once every endpoint it carries has reached the state the creates
/// owe it: polled through the shared loop, so the CONDITION ends the wait.
async fn settled_report(router: &MultiServiceRouter, row: &ProxyCase, endpoints: usize) -> String {
    let params = [("DBProxyName", row.proxy)];
    let (body, _polls) = poll_until(
        row.case,
        "every endpoint of the proxy",
        || describe_endpoints(router, &params),
        |status, body| {
            status == 200
                && texts(body, "DBProxyEndpointName").len() == endpoints
                && texts(body, "Status")
                    .iter()
                    .all(|reported| reported == DB_PROXY_ENDPOINT_STATUS_AVAILABLE)
        },
    )
    .await;
    body
}

/// Create the proxy of every row and every endpoint those rows add to it, asserting the kind
/// the CREATE answers for each added endpoint: a caller's endpoint is a custom one from the
/// moment it is created, while it is still coming up.
async fn create_the_rows(router: &MultiServiceRouter) {
    for row in PROXY_CASES {
        create_proxy(router, row).await;
    }
    for row in PROXY_CASES {
        for (endpoint, target_role) in row.added {
            let created = create_endpoint(router, row, endpoint, *target_role).await;
            for (element, want) in [
                ("EndpointType", DB_PROXY_ENDPOINT_TYPE_CUSTOM.to_string()),
                ("IsDefault", false.to_string()),
            ] {
                let actual = text(&created, element);
                assert_eq!(
                    actual, want,
                    "case {:?}: the create of {endpoint} expected {element} {want:?}, got \
                     {actual:?} in {created}",
                    row.case
                );
            }
        }
    }
}

#[tokio::test]
async fn every_reported_endpoint_carries_the_kind_of_endpoint_it_is() {
    let router = emulator();
    create_the_rows(&router).await;

    for row in PROXY_CASES {
        let expected = expected_names(row);
        let body = settled_report(&router, row, expected.len()).await;

        // The collection: one `EndpointType` per endpoint, in the report's own order, each the
        // value that says what the `IsDefault` beside it says as a flag.
        let want_types: Vec<String> = expected
            .iter()
            .map(|name| proxy_endpoint_type(is_default(row, name)).to_string())
            .collect();
        let want_defaults: Vec<String> = expected
            .iter()
            .map(|name| is_default(row, name).to_string())
            .collect();
        for (element, want) in [("EndpointType", &want_types), ("IsDefault", &want_defaults)] {
            let actual = texts(&body, element);
            assert_eq!(
                &actual, want,
                "case {:?}: expected {element} {want:?} for {expected:?}, got {actual:?} in \
                 {body}",
                row.case
            );
        }

        // Each endpoint on its own, the proxy's own default one included: a report narrowed to
        // one endpoint carries the same kind the collection reported for it.
        for name in &expected {
            let one = expect_ok(
                row.case,
                describe_endpoints(&router, &[("DBProxyEndpointName", name.as_str())]).await,
            );
            let want = proxy_endpoint_type(is_default(row, name)).to_string();
            let actual = text(&one, "EndpointType");
            assert_eq!(
                actual, want,
                "case {:?}: the report of {name} expected EndpointType {want:?}, got {actual:?} \
                 in {one}",
                row.case
            );
            let reported_default = text(&one, "IsDefault");
            assert_eq!(
                reported_default,
                is_default(row, name).to_string(),
                "case {:?}: the report of {name} must agree with its own EndpointType \
                 {actual:?}: {one}",
                row.case
            );
        }
    }

    // The two values are the ones the member publishes, and the report of a whole region
    // carries nothing else: the default endpoint of each proxy, and a custom one for each
    // endpoint a caller added.
    let all = expect_ok(
        "every endpoint of the region",
        describe_endpoints(&router, &NO_NARROWING).await,
    );
    let reported_types = texts(&all, "EndpointType");
    let defaults = PROXY_CASES.len();
    let customs: usize = PROXY_CASES.iter().map(|row| row.added.len()).sum();
    assert_eq!(
        reported_types.iter().filter(|kind| *kind == DB_PROXY_ENDPOINT_TYPE_DEFAULT).count(),
        defaults,
        "a region's report must carry one default endpoint per proxy, got {reported_types:?} in \
         {all}"
    );
    assert_eq!(
        reported_types.iter().filter(|kind| *kind == DB_PROXY_ENDPOINT_TYPE_CUSTOM).count(),
        customs,
        "a region's report must carry a custom endpoint for each one added, got \
         {reported_types:?} in {all}"
    );
    assert_eq!(
        reported_types.len(),
        defaults + customs,
        "every endpoint of the region must report its kind, got {reported_types:?} in {all}"
    );
}

#[tokio::test]
async fn a_modified_and_a_deleted_endpoint_report_the_kind_they_are() {
    let router = emulator();
    create_the_rows(&router).await;

    for row in PROXY_CASES {
        let Some((endpoint, _)) = row.added.first() else {
            continue;
        };
        // Both calls need a settled endpoint, which is what the report polls for.
        settled_report(&router, row, expected_names(row).len()).await;

        // A change to an endpoint changes neither which proxy it belongs to nor which kind of
        // endpoint of that proxy it is.
        let modified = expect_ok(
            row.case,
            call(
                &router,
                "ModifyDBProxyEndpoint",
                &[
                    ("DBProxyEndpointName", *endpoint),
                    ("VpcSecurityGroupIds.member.1", "sg-0123456789abcdef0"),
                ],
            )
            .await,
        );
        let actual = text(&modified, "EndpointType");
        assert_eq!(
            actual, DB_PROXY_ENDPOINT_TYPE_CUSTOM,
            "case {:?}: the modification of {endpoint} expected EndpointType \
             {DB_PROXY_ENDPOINT_TYPE_CUSTOM:?}, got {actual:?} in {modified}",
            row.case
        );

        // The endpoint the delete was accepted for is answered as it stands, which is still the
        // kind of endpoint it has been all along.
        let deleting = expect_ok(
            row.case,
            call(
                &router,
                "DeleteDBProxyEndpoint",
                &[("DBProxyEndpointName", *endpoint)],
            )
            .await,
        );
        let actual = text(&deleting, "EndpointType");
        assert_eq!(
            actual, DB_PROXY_ENDPOINT_TYPE_CUSTOM,
            "case {:?}: the delete of {endpoint} expected EndpointType \
             {DB_PROXY_ENDPOINT_TYPE_CUSTOM:?}, got {actual:?} in {deleting}",
            row.case
        );

        // Once the removal the delete owes comes due the name reports no endpoint at all, so
        // there is no kind left to report for it either: polled through the shared loop.
        let params = [("DBProxyEndpointName", *endpoint)];
        let (refused, _polls) = poll_until(
            row.case,
            "the deleted endpoint to stop being reported",
            || describe_endpoints(&router, &params),
            |status, _body| status == 404,
        )
        .await;
        expect_error(
            row.case,
            (404, refused),
            404,
            "DBProxyEndpointNotFoundFault",
        );
    }
}
