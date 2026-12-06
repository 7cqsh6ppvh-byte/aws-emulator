// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the COLLECTION `DescribeDBProxyEndpoints` reports.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly
//! as the production router mounts it, and each request is a real awsQuery form POST
//! carrying the SigV4 credential scope the router keys on. The assertions read the XML the
//! emulator answers with, so a handler that computed nothing could not pass them.
//!
//! The rule under test, asserted over a TABLE spanning the class it generalises over rather
//! than over one request: the report projects the endpoints a proxy ACTUALLY holds — the
//! default endpoint RDS creates with it ("RDS automatically creates one endpoint for each DB
//! proxy", `DBProxyEndpoint`) together with every endpoint a caller added to it ("you can
//! associate additional endpoints with the same DB proxy. These endpoints can be read/write
//! or read-only") — so a proxy carrying N added endpoints is reported with N + 1 of them,
//! `DBProxyEndpointName` narrows the report to whichever of them it names, and the modelled
//! not-found faults answer only a name that resolves NOTHING, never one the store holds.
//!
//! The rows differ along what the rule generalises over: how many endpoints one proxy
//! carries (none, one, two and three added, so the count the report must answer with is one
//! through four), the `TargetRole` each was created with
//! (`smithy_query(query="shape", shape="DBProxyEndpointTargetRole")`: `READ_WRITE |
//! READ_ONLY`, plus the row that names none and takes the documented default), and the
//! `EngineFamily` of the proxy behind them (`smithy_query(query="shape",
//! shape="EngineFamily")`: `MYSQL | POSTGRESQL | SQLSERVER`), so the rows span both the
//! families this emulator opens a listener for and the one it does not.
//!
//! A transition this service owes is waited for by polling a REPORTING call through the poll
//! loop this test target shares (`lifecycle_poll_loops::poll_until`), so the CONDITION is
//! what ends every wait below.

use service_com_amazonaws_rds_amazonrdsv19::state::{
    db_proxy_endpoint_not_found_message, db_proxy_not_found_message,
    DB_PROXY_ENDPOINT_STATUS_AVAILABLE, DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY,
    DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, text, texts, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A report that narrows nothing: every endpoint of the region the request was signed for.
const NO_NARROWING: [(&str, &str); 0] = [];

/// One row of the table: a proxy, and the endpoints a caller adds to it.
struct ProxyCase {
    case: &'static str,
    proxy: &'static str,
    engine_family: &'static str,
    /// Each endpoint `CreateDBProxyEndpoint` adds to that proxy: its `DBProxyEndpointName`
    /// and the `TargetRole` the create asks for, or `None` where it names none — in which
    /// case the endpoint reports that member's documented default ("The default is
    /// READ_WRITE").
    added: &'static [(&'static str, Option<&'static str>)],
}

const PROXY_CASES: &[ProxyCase] = &[
    ProxyCase {
        case: "a proxy nobody added an endpoint to",
        proxy: "emu-pec-bare",
        engine_family: "SQLSERVER",
        added: &[],
    },
    ProxyCase {
        case: "a proxy with one added read/write endpoint",
        proxy: "emu-pec-single",
        engine_family: "MYSQL",
        added: &[("emu-pec-single-rw", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE))],
    },
    ProxyCase {
        case: "a proxy with two added endpoints, one of each role",
        proxy: "emu-pec-pair",
        engine_family: "POSTGRESQL",
        added: &[
            ("emu-pec-pair-ro", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY)),
            ("emu-pec-pair-rw", None),
        ],
    },
    ProxyCase {
        case: "a proxy with three added endpoints",
        proxy: "emu-pec-trio",
        engine_family: "MYSQL",
        added: &[
            ("emu-pec-trio-a", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY)),
            ("emu-pec-trio-b", Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE)),
            ("emu-pec-trio-c", None),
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

/// `CreateDBProxyEndpoint` for one endpoint of one row.
async fn create_endpoint(
    router: &MultiServiceRouter,
    row: &ProxyCase,
    endpoint: &str,
    target_role: Option<&str>,
) {
    let mut params: Vec<(&str, &str)> = vec![
        ("DBProxyName", row.proxy),
        ("DBProxyEndpointName", endpoint),
        ("VpcSubnetIds.member.1", "subnet-0a1b2c3d"),
    ];
    if let Some(role) = target_role {
        params.push(("TargetRole", role));
    }
    expect_ok(
        row.case,
        call(router, "CreateDBProxyEndpoint", &params).await,
    );
}

/// `DescribeDBProxyEndpoints` with `params`, answered with the status and the body.
async fn describe_endpoints<N: AsRef<str>, V: AsRef<str>>(
    router: &MultiServiceRouter,
    params: &[(N, V)],
) -> (u16, String) {
    call(router, "DescribeDBProxyEndpoints", params).await
}

/// Create the proxy of every row and every endpoint those rows add to it.
async fn create_the_rows(router: &MultiServiceRouter) {
    for row in PROXY_CASES {
        create_proxy(router, row).await;
    }
    for row in PROXY_CASES {
        for (endpoint, target_role) in row.added {
            create_endpoint(router, row, endpoint, *target_role).await;
        }
    }
}

/// The endpoints of one row, in the order the report pages on: the proxy's own default
/// endpoint, which carries the proxy's name, and every endpoint added to it, by name
/// ascending.
fn expected_names(row: &ProxyCase) -> Vec<String> {
    let mut names: Vec<String> = vec![row.proxy.to_string()];
    names.extend(row.added.iter().map(|(endpoint, _)| endpoint.to_string()));
    names.sort();
    names
}

/// Whether `name` names the DEFAULT endpoint of `row`'s proxy, which is the one RDS created
/// with the proxy and named after it rather than one a caller added.
fn is_default(row: &ProxyCase, name: &str) -> bool {
    name == row.proxy
}

/// The `TargetRole` the endpoint `name` of `row` must report: "default DB proxy endpoints
/// always have read/write capability" for the proxy's own, and for an added one the role its
/// create asked for or the default that member documents.
fn expected_role(row: &ProxyCase, name: &str) -> &'static str {
    if is_default(row, name) {
        return DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE;
    }
    row.added
        .iter()
        .find(|(endpoint, _)| *endpoint == name)
        .and_then(|(_, target_role)| *target_role)
        .unwrap_or(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE)
}

/// The report of `row`'s proxy, once every endpoint it carries has reached the state the
/// creates owe it: polled through the shared loop, so the CONDITION ends the wait.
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

#[tokio::test]
async fn a_proxy_reports_every_endpoint_it_carries_not_only_its_default_one() {
    let router = emulator();
    create_the_rows(&router).await;

    for row in PROXY_CASES {
        let expected = expected_names(row);
        let body = settled_report(&router, row, expected.len()).await;

        // The whole collection, not one synthesized member: a proxy carrying N added
        // endpoints reports N + 1.
        let reported = texts(&body, "DBProxyEndpointName");
        assert_eq!(
            reported, expected,
            "case {:?}: expected the default endpoint and every added one, got {reported:?} \
             in {body}",
            row.case
        );
        for (element, expected_values) in [
            (
                "DBProxyName",
                vec![row.proxy.to_string(); expected.len()],
            ),
            (
                "IsDefault",
                expected
                    .iter()
                    .map(|name| is_default(row, name).to_string())
                    .collect::<Vec<String>>(),
            ),
            (
                "TargetRole",
                expected
                    .iter()
                    .map(|name| expected_role(row, name).to_string())
                    .collect::<Vec<String>>(),
            ),
        ] {
            let actual = texts(&body, element);
            assert_eq!(
                actual, expected_values,
                "case {:?}: expected {element} {expected_values:?}, got {actual:?} in {body}",
                row.case
            );
        }
        assert_eq!(
            optional_text(&body, "Marker"),
            None,
            "case {:?}: one proxy's endpoints fit in one page, so no Marker is due: {body}",
            row.case
        );

        // "The name of a DB proxy endpoint to describe": every endpoint the collection holds
        // is resolvable on its own and with the proxy it belongs to named beside it — an
        // endpoint the store holds is never the not-found fault.
        for name in &expected {
            for (narrowing, params) in [
                (
                    "the endpoint named on its own",
                    vec![("DBProxyEndpointName", name.as_str())],
                ),
                (
                    "the endpoint of the named proxy",
                    vec![
                        ("DBProxyName", row.proxy),
                        ("DBProxyEndpointName", name.as_str()),
                    ],
                ),
            ] {
                let one = expect_ok(row.case, describe_endpoints(&router, &params).await);
                assert_eq!(
                    texts(&one, "DBProxyEndpointName"),
                    vec![name.clone()],
                    "case {:?}: {narrowing} must report that endpoint alone: {one}",
                    row.case
                );
                for (element, want) in [
                    ("DBProxyName", row.proxy.to_string()),
                    ("IsDefault", is_default(row, name).to_string()),
                    ("TargetRole", expected_role(row, name).to_string()),
                    (
                        "DBProxyEndpointArn",
                        format!("arn:aws:rds:{REGION}:{ACCOUNT}:db-proxy-endpoint:{name}"),
                    ),
                ] {
                    let actual = text(&one, element);
                    assert_eq!(
                        actual, want,
                        "case {:?}: {narrowing} expected {element} {want:?}, got {actual:?} \
                         in {one}",
                        row.case
                    );
                }
                assert!(
                    !text(&one, "Endpoint").is_empty(),
                    "case {:?}: {narrowing} must publish the address a client connects to: \
                     {one}",
                    row.case
                );
            }
        }
    }

    // "If you omit this parameter, the output includes information about all DB proxy
    // endpoints associated with all your DB proxies": every endpoint of every proxy of the
    // region, by name ascending.
    let mut every: Vec<String> = PROXY_CASES.iter().flat_map(expected_names).collect();
    every.sort();
    let all = expect_ok(
        "every endpoint of the region",
        describe_endpoints(&router, &NO_NARROWING).await,
    );
    let reported = texts(&all, "DBProxyEndpointName");
    assert_eq!(
        reported, every,
        "a report that names no proxy must carry every endpoint of every proxy, got \
         {reported:?} in {all}"
    );

    // A report is a READ: asking twice answers the same collection.
    let again = expect_ok(
        "a repeated report",
        describe_endpoints(&router, &NO_NARROWING).await,
    );
    assert_eq!(
        texts(&again, "DBProxyEndpointName"),
        reported,
        "a report must change nothing a later caller sees: {all} then {again}"
    );
}

/// One row of the refusal table: a request narrowing the report to a name, and the fault it
/// answers because that name resolves nothing.
struct RefusalCase {
    case: &'static str,
    params: &'static [(&'static str, &'static str)],
    code: &'static str,
    /// The name the refusal's sentence names, and which message template words it.
    named: &'static str,
}

#[tokio::test]
async fn the_report_refuses_only_a_name_that_resolves_no_endpoint() {
    let router = emulator();
    create_the_rows(&router).await;

    // The rows span every way a narrowing can resolve nothing while the store holds several
    // endpoints: a name no endpoint has, a name that belongs to ANOTHER proxy's endpoint, a
    // proxy's own name narrowed to another proxy, and a proxy name no proxy has.
    let refusals: &[RefusalCase] = &[
        RefusalCase {
            case: "an endpoint name no endpoint of the region has",
            params: &[("DBProxyEndpointName", "emu-pec-absent")],
            code: "DBProxyEndpointNotFoundFault",
            named: "emu-pec-absent",
        },
        RefusalCase {
            case: "an added endpoint of another proxy than the one named",
            params: &[
                ("DBProxyName", "emu-pec-single"),
                ("DBProxyEndpointName", "emu-pec-trio-a"),
            ],
            code: "DBProxyEndpointNotFoundFault",
            named: "emu-pec-trio-a",
        },
        RefusalCase {
            case: "the default endpoint of another proxy than the one named",
            params: &[
                ("DBProxyName", "emu-pec-pair"),
                ("DBProxyEndpointName", "emu-pec-trio"),
            ],
            code: "DBProxyEndpointNotFoundFault",
            named: "emu-pec-trio",
        },
        RefusalCase {
            case: "a proxy name no proxy of the region has",
            params: &[("DBProxyName", "emu-pec-absent")],
            code: "DBProxyNotFoundFault",
            named: "emu-pec-absent",
        },
    ];
    for row in refusals {
        let refused = expect_error(
            row.case,
            describe_endpoints(&router, row.params).await,
            404,
            row.code,
        );
        let expected_message = match row.code {
            "DBProxyNotFoundFault" => db_proxy_not_found_message(row.named),
            _ => db_proxy_endpoint_not_found_message(row.named),
        };
        let actual = text(&refused, "Message");
        assert_eq!(
            actual, expected_message,
            "case {:?}: expected {expected_message:?}, got {actual:?} in {refused}",
            row.case
        );
    }

    // A refusal takes nothing away: every endpoint the store held before it is still
    // reported afterwards.
    let mut every: Vec<String> = PROXY_CASES.iter().flat_map(expected_names).collect();
    every.sort();
    let all = expect_ok(
        "the report after the refusals",
        describe_endpoints(&router, &NO_NARROWING).await,
    );
    let reported = texts(&all, "DBProxyEndpointName");
    assert_eq!(
        reported, every,
        "a refused narrowing must leave the collection untouched, got {reported:?} in {all}"
    );
}
