// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `ModifyDBProxyEndpoint`.
//!
//! Every call goes over the wire: the service is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, and each request is a real awsQuery form POST carrying the
//! SigV4 credential scope the router keys on. The assertions read the XML the emulator answers
//! with, so a handler that computed nothing could not pass them.
//!
//! The rule under test, asserted over a TABLE spanning the class it generalises over rather
//! than over one request: an accepted modification of a DB proxy endpoint applies the settings
//! the request STATES to the endpoint a caller added — "changes the settings for an existing DB
//! proxy endpoint" — and leaves every setting it does not state as it was, so the endpoint is
//! reported from then on under the name `NewDBProxyEndpointName` gave it, with the groups
//! `VpcSecurityGroupIds` replaced the old ones with, at the address it already published, and
//! reporting `modifying` until the transition this service owes it comes due; while a name that
//! resolves no endpoint, a proxy's DEFAULT endpoint, a rename onto a name already taken, an
//! endpoint that is not yet or no longer there to change, and a proxy on its way out are each
//! refused with the fault the model declares for that cause.
//!
//! A transition this service owes is waited for by polling a REPORTING call through the poll
//! loop this test target shares (`lifecycle_poll_loops::poll_until`), so the CONDITION is what
//! ends every wait below.

use std::sync::Arc;

use service_com_amazonaws_rds_amazonrdsv19::state::{
    db_proxy_default_endpoint_unmodifiable_message, db_proxy_endpoint_already_deleting_message,
    db_proxy_endpoint_already_exists_message, db_proxy_endpoint_not_found_message,
    db_proxy_endpoint_unsupported_state_message, db_proxy_unsupported_state_message,
    DB_PROXY_ENDPOINT_STATUS_AVAILABLE, DB_PROXY_ENDPOINT_STATUS_CREATING,
    DB_PROXY_ENDPOINT_STATUS_DELETING, DB_PROXY_ENDPOINT_STATUS_MODIFYING,
    DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY, DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE,
    DB_PROXY_STATUS_DELETING, NETWORK_TYPE_IPV4,
};
use service_common::dialable_data_planes::DialablePlanes;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, call_in, emulator, emulator_with_engine, expect_error, expect_ok, subtrees, text, texts,
    REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A region other than [`REGION`], for the row that asks whether a modification reaches across
/// regions. RDS is regional, so an endpoint of one region is no endpoint of another.
const OTHER_REGION: &str = "eu-central-1";

/// One row of the modification table: the proxy the endpoint hangs off, what the endpoint was
/// created with, and what the modification states about it.
struct ModificationCase {
    case: &'static str,
    /// The proxy the endpoint is added to, created by [`create_proxy`] for this row.
    proxy: &'static str,
    /// `EngineFamily` of that proxy (`smithy_query(query="shape", shape="EngineFamily")`:
    /// `MYSQL | POSTGRESQL | SQLSERVER`).
    engine_family: &'static str,
    /// `DBProxyEndpointName` the endpoint is created under.
    endpoint: &'static str,
    /// The `TargetRole` the create asked for, or `None` where it named none and the endpoint
    /// took that member's documented default ("The default is READ_WRITE"). No member of
    /// `ModifyDBProxyEndpoint` states a role, so the modification must leave it alone.
    target_role: Option<&'static str>,
    /// `VpcSubnetIds` the endpoint was placed in, which no member of this operation states
    /// either.
    subnets: &'static [&'static str],
    /// `VpcSecurityGroupIds` the endpoint was created with.
    created_groups: &'static [&'static str],
    /// `EndpointNetworkType` the create asked for, or `None` for that member's default
    /// ("Default: IPV4").
    network_type: Option<&'static str>,
    /// `NewDBProxyEndpointName` the modification states, or `None` where it states none and
    /// the endpoint keeps the name it has.
    new_name: Option<&'static str>,
    /// `VpcSecurityGroupIds` the modification states, or `None` where it states none and the
    /// endpoint keeps the groups it belonged to.
    new_groups: Option<&'static [&'static str]>,
}

impl ModificationCase {
    /// The name the endpoint is reported under once the modification has been applied.
    fn name_after(&self) -> &'static str {
        self.new_name.unwrap_or(self.endpoint)
    }

    /// The groups the endpoint belongs to once the modification has been applied.
    fn groups_after(&self) -> &'static [&'static str] {
        self.new_groups.unwrap_or(self.created_groups)
    }

    /// The role the endpoint serves, which this operation states nothing about.
    fn role(&self) -> &'static str {
        self.target_role
            .unwrap_or(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE)
    }

    /// The network the endpoint was placed on, which this operation states nothing about.
    fn network(&self) -> &'static str {
        self.network_type.unwrap_or(NETWORK_TYPE_IPV4)
    }
}

/// The rows differ along everything the modification reads off the request and everything it
/// must leave alone: which of the two modifiable settings the request states (the name only,
/// the groups only, both, neither), how many groups replace how many — one group replaced by
/// three, none replaced by none, two replaced by one — the `TargetRole` the endpoint serves
/// (`smithy_query(query="shape", shape="DBProxyEndpointTargetRole")`: `READ_WRITE |
/// READ_ONLY`, plus the row that named none and took the default), the `EndpointNetworkType` it
/// was placed on (`smithy_query(query="shape", shape="EndpointNetworkType")`: `IPV4 | IPV6 |
/// DUAL`), how many subnets it was placed in, and the `EngineFamily` of the proxy behind it —
/// including the one family this emulator speaks no wire for, so the rows span endpoints that
/// published a listener of their own and endpoints that published a DNS-form address.
const MODIFICATION_CASES: &[ModificationCase] = &[
    ModificationCase {
        case: "a MySQL endpoint renamed, with its groups left alone",
        proxy: "emu-pxm-mysql",
        engine_family: "MYSQL",
        endpoint: "emu-pxm-readwrite",
        target_role: None,
        subnets: &["subnet-0a1b2c3d"],
        created_groups: &["sg-0a1b2c3d"],
        network_type: None,
        new_name: Some("emu-pxm-renamed"),
        new_groups: None,
    },
    ModificationCase {
        case: "a read-only endpoint of the same proxy whose groups are replaced",
        proxy: "emu-pxm-mysql",
        engine_family: "MYSQL",
        endpoint: "emu-pxm-readonly",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_ONLY),
        subnets: &["subnet-0a1b2c3d", "subnet-1b2c3d4e"],
        created_groups: &[],
        network_type: Some("IPV6"),
        new_name: None,
        new_groups: Some(&["sg-1b2c3d4e", "sg-2c3d4e5f", "sg-3d4e5f6a"]),
    },
    ModificationCase {
        case: "a PostgreSQL endpoint renamed and placed in another group",
        proxy: "emu-pxm-postgres",
        engine_family: "POSTGRESQL",
        endpoint: "emu-pxm-postgres-endpoint",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE),
        subnets: &["subnet-0a1b2c3d", "subnet-1b2c3d4e"],
        created_groups: &["sg-0a1b2c3d", "sg-1b2c3d4e"],
        network_type: Some("DUAL"),
        new_name: Some("emu-pxm-postgres-renamed"),
        new_groups: Some(&["sg-9f8e7d6c"]),
    },
    ModificationCase {
        case: "an endpoint of a SQL Server proxy, whose modification states neither setting",
        proxy: "emu-pxm-sqlserver",
        engine_family: "SQLSERVER",
        endpoint: "emu-pxm-sqlserver-endpoint",
        target_role: Some(DB_PROXY_ENDPOINT_TARGET_ROLE_READ_WRITE),
        subnets: &[
            "subnet-0a1b2c3d",
            "subnet-1b2c3d4e",
            "subnet-2c3d4e5f6a7b8c9d0",
        ],
        created_groups: &["sg-0a1b2c3d"],
        network_type: Some("IPV4"),
        new_name: None,
        new_groups: None,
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

/// `CreateDBProxyEndpoint` for one row, answered with the status and the body.
async fn create_endpoint(router: &MultiServiceRouter, row: &ModificationCase) -> (u16, String) {
    let mut params: Vec<(String, String)> = vec![
        ("DBProxyName".to_string(), row.proxy.to_string()),
        (
            "DBProxyEndpointName".to_string(),
            row.endpoint.to_string(),
        ),
    ];
    for (index, subnet) in row.subnets.iter().enumerate() {
        params.push((
            format!("VpcSubnetIds.member.{}", index + 1),
            (*subnet).to_string(),
        ));
    }
    for (index, group) in row.created_groups.iter().enumerate() {
        params.push((
            format!("VpcSecurityGroupIds.member.{}", index + 1),
            (*group).to_string(),
        ));
    }
    if let Some(role) = row.target_role {
        params.push(("TargetRole".to_string(), role.to_string()));
    }
    if let Some(network_type) = row.network_type {
        params.push(("EndpointNetworkType".to_string(), network_type.to_string()));
    }
    call(router, "CreateDBProxyEndpoint", &params).await
}

/// `ModifyDBProxyEndpoint` for one row, answered with the status and the body.
async fn modify_endpoint(router: &MultiServiceRouter, row: &ModificationCase) -> (u16, String) {
    let mut params: Vec<(String, String)> = vec![(
        "DBProxyEndpointName".to_string(),
        row.endpoint.to_string(),
    )];
    if let Some(new_name) = row.new_name {
        params.push((
            "NewDBProxyEndpointName".to_string(),
            new_name.to_string(),
        ));
    }
    if let Some(groups) = row.new_groups {
        for (index, group) in groups.iter().enumerate() {
            params.push((
                format!("VpcSecurityGroupIds.member.{}", index + 1),
                (*group).to_string(),
            ));
        }
    }
    call(router, "ModifyDBProxyEndpoint", &params).await
}

/// `DescribeDBProxyEndpoints` with `params`, answered with the status and the body.
async fn describe_endpoints<N: AsRef<str>, V: AsRef<str>>(
    router: &MultiServiceRouter,
    params: &[(N, V)],
) -> (u16, String) {
    call(router, "DescribeDBProxyEndpoints", params).await
}

/// The report of the one endpoint `endpoint`, asserted to be served.
async fn report_endpoint(router: &MultiServiceRouter, case: &str, endpoint: &str) -> String {
    expect_ok(
        case,
        describe_endpoints(router, &[("DBProxyEndpointName", endpoint)]).await,
    )
}

/// Poll the report of `endpoint` until it reports `available` — what the create and the
/// modification each owe it.
async fn poll_until_available(router: &MultiServiceRouter, case: &str, endpoint: &str) -> String {
    let params = [("DBProxyEndpointName", endpoint)];
    poll_until(
        case,
        "the proxy endpoint",
        || describe_endpoints(router, &params),
        |status, body| {
            status == 200 && text(body, "Status") == DB_PROXY_ENDPOINT_STATUS_AVAILABLE
        },
    )
    .await
    .0
}

/// The ids one `<member>` list of a report carries, in the order it reports them.
fn reported_ids(body: &str, member: &str) -> Vec<String> {
    subtrees(body, member)
        .first()
        .map(|list| texts(list, "member"))
        .unwrap_or_default()
}

/// The `host` and `port` of a published `host:port` authority, for an endpoint this emulator
/// opened a listener of its own for, and `None` for the DNS-form address a family whose wire
/// it does not speak publishes.
fn authority_of(published: &str) -> Option<(String, u16)> {
    let (host, port) = published.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

/// Whether this emulator still answers at `published`: the address an added endpoint publishes
/// is the address of its own listener, so a rename that dropped that listener would leave the
/// published address answering nothing.
fn still_answers(engine: &Arc<engine::InMemoryEngine>, published: &str) -> bool {
    let Some((host, port)) = authority_of(published) else {
        return false;
    };
    DialablePlanes::of(&**engine)
        .and_then(|planes| planes.dialable(&host, port))
        .is_some()
}

/// Every member the endpoint of one row must report once the modification has been applied,
/// whichever call reported it: what the request stated, and what it left alone.
fn assert_members(
    case: &str,
    body: &str,
    row: &ModificationCase,
    created_date: &str,
    address: &str,
) {
    for (element, expected) in [
        ("DBProxyEndpointName", row.name_after().to_string()),
        ("DBProxyName", row.proxy.to_string()),
        // "The Amazon Resource Name (ARN) for the DB proxy endpoint" names the endpoint, so a
        // renamed endpoint reports the ARN of the name it now has.
        (
            "DBProxyEndpointArn",
            format!(
                "arn:aws:rds:{REGION}:{ACCOUNT}:db-proxy-endpoint:{}",
                row.name_after()
            ),
        ),
        ("TargetRole", row.role().to_string()),
        ("EndpointNetworkType", row.network().to_string()),
        ("IsDefault", "false".to_string()),
        // "The date and time when the DB proxy endpoint was FIRST created": a modification
        // does not create the endpoint, so the instant stays as it was.
        ("CreatedDate", created_date.to_string()),
        // The address is the endpoint's own listener's, which a rename does not re-mint: a
        // client connected to it keeps being served.
        ("Endpoint", address.to_string()),
    ] {
        let actual = text(body, element);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {element} {expected:?}, got {actual:?} in {body}"
        );
    }
    for (member, expected) in [
        ("VpcSubnetIds", row.subnets),
        ("VpcSecurityGroupIds", row.groups_after()),
    ] {
        let actual = reported_ids(body, member);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {member} {expected:?}, got {actual:?} in {body}"
        );
    }
}

/// Stand every row's proxy up, once each.
async fn create_the_rows_proxies(router: &MultiServiceRouter) {
    let mut created: Vec<&str> = Vec::new();
    for row in MODIFICATION_CASES {
        if created.contains(&row.proxy) {
            continue;
        }
        create_proxy(router, row.case, row.proxy, row.engine_family).await;
        created.push(row.proxy);
    }
}

#[tokio::test]
async fn a_modification_applies_what_it_states_and_leaves_the_rest() {
    let (router, engine) = emulator_with_engine();
    create_the_rows_proxies(&router).await;

    for row in MODIFICATION_CASES {
        expect_ok(row.case, create_endpoint(&router, row).await);
        let before = poll_until_available(&router, row.case, row.endpoint).await;
        let created_date = text(&before, "CreatedDate");
        let address = text(&before, "Endpoint");
        assert!(
            !created_date.is_empty() && !address.is_empty(),
            "case {:?}: expected the created endpoint to report when it was created and the \
             address it publishes, got {before}",
            row.case
        );

        // The modification is ACCEPTED, and answers the endpoint with the settings it stated
        // applied and every other setting as it was.
        let modified = expect_ok(row.case, modify_endpoint(&router, row).await);
        let status = text(&modified, "Status");
        assert_eq!(
            status, DB_PROXY_ENDPOINT_STATUS_MODIFYING,
            "case {:?}: expected the endpoint to report it is applying the change, got \
             {status:?} in {modified}",
            row.case
        );
        assert_members(row.case, &modified, row, &created_date, &address);

        // The listener the endpoint published is still the one that address names, so a client
        // holding it keeps being served — which is what makes the unchanged address above an
        // address rather than a string.
        if authority_of(&address).is_some() {
            assert!(
                still_answers(&engine, &address),
                "case {:?}: expected this emulator to keep answering at the address the \
                 endpoint published, got {address:?}",
                row.case
            );
        }

        // ROUND TRIP: once the transition the modification owes has come due, the endpoint
        // reports `available` again and the report answers what the modification did, member
        // for member, under the name it now has.
        let read_back = poll_until_available(&router, row.case, row.name_after()).await;
        assert_members(row.case, &read_back, row, &created_date, &address);

        // A rename leaves NOTHING behind under the old name, and the proxy reports the
        // endpoint under the name it now has.
        if row.new_name.is_some() {
            let refused = expect_error(
                row.case,
                describe_endpoints(&router, &[("DBProxyEndpointName", row.endpoint)]).await,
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
        }
        let of_the_proxy = expect_ok(
            row.case,
            describe_endpoints(&router, &[("DBProxyName", row.proxy)]).await,
        );
        let reported = texts(&of_the_proxy, "DBProxyEndpointName");
        assert!(
            reported.iter().any(|name| name == row.name_after())
                && (row.new_name.is_none()
                    || !reported.iter().any(|name| name == row.endpoint)),
            "case {:?}: expected the proxy to report the endpoint as {:?} and under no other \
             name, got {reported:?} in {of_the_proxy}",
            row.case,
            row.name_after()
        );
    }
}

#[tokio::test]
async fn a_rename_that_restates_the_endpoints_own_name_changes_no_name() {
    let router = emulator();
    let row = &MODIFICATION_CASES[0];
    create_proxy(&router, row.case, row.proxy, row.engine_family).await;
    expect_ok(row.case, create_endpoint(&router, row).await);
    poll_until_available(&router, row.case, row.endpoint).await;

    // "The new identifier for the DBProxyEndpoint": a request restating the name the endpoint
    // already has renames nothing, so the endpoint is still reported under it.
    let modified = expect_ok(
        row.case,
        call(
            &router,
            "ModifyDBProxyEndpoint",
            &[
                ("DBProxyEndpointName", row.endpoint),
                ("NewDBProxyEndpointName", row.endpoint),
            ],
        )
        .await,
    );
    let reported = text(&modified, "DBProxyEndpointName");
    assert_eq!(
        reported, row.endpoint,
        "expected the endpoint to keep the name it has, got {reported:?} in {modified}"
    );
    let read_back = report_endpoint(&router, row.case, row.endpoint).await;
    let groups = reported_ids(&read_back, "VpcSecurityGroupIds");
    assert_eq!(
        groups, row.created_groups,
        "a modification that states no group must leave the endpoint's groups as they were, \
         got {groups:?} in {read_back}"
    );
}

/// One row of the refusal table: the request the modification refuses, and the failure it
/// answers.
struct RefusalCase {
    case: &'static str,
    /// The whole request beyond `Action`, so a row can name an endpoint that is no endpoint of
    /// its own or a name already taken.
    params: &'static [(&'static str, &'static str)],
    status: u16,
    code: &'static str,
}

#[tokio::test]
async fn the_modification_refuses_every_name_it_can_neither_resolve_nor_take() {
    let router = emulator();
    let row = &MODIFICATION_CASES[0];
    let sibling = &MODIFICATION_CASES[1];
    create_proxy(&router, row.case, row.proxy, row.engine_family).await;
    for created in [row, sibling] {
        expect_ok(created.case, create_endpoint(&router, created).await);
        poll_until_available(&router, created.case, created.endpoint).await;
    }

    // The rows span every way a modification can name something it cannot change.
    let refusals: &[RefusalCase] = &[
        RefusalCase {
            case: "a name that resolves no endpoint at all",
            params: &[("DBProxyEndpointName", "emu-pxm-absent")],
            status: 404,
            code: "DBProxyEndpointNotFoundFault",
        },
        RefusalCase {
            case: "the endpoint RDS created with the proxy, under the proxy's own name",
            params: &[("DBProxyEndpointName", "emu-pxm-mysql")],
            status: 400,
            code: "InvalidDBProxyEndpointStateFault",
        },
        RefusalCase {
            case: "a rename onto the name another endpoint holds",
            params: &[
                ("DBProxyEndpointName", "emu-pxm-readwrite"),
                ("NewDBProxyEndpointName", "emu-pxm-readonly"),
            ],
            status: 400,
            code: "DBProxyEndpointAlreadyExistsFault",
        },
        RefusalCase {
            case: "a rename onto the name of the endpoint RDS created with the proxy",
            params: &[
                ("DBProxyEndpointName", "emu-pxm-readwrite"),
                ("NewDBProxyEndpointName", "emu-pxm-mysql"),
            ],
            status: 400,
            code: "DBProxyEndpointAlreadyExistsFault",
        },
    ];
    for refusal in refusals {
        expect_error(
            refusal.case,
            call(&router, "ModifyDBProxyEndpoint", refusal.params).await,
            refusal.status,
            refusal.code,
        );
    }

    // Each refusal is worded as Amazon RDS words that fault, with the names the REQUEST carried
    // as the sentences' only variable parts.
    for (case, params, expected) in [
        (
            "a name that resolves no endpoint at all",
            vec![("DBProxyEndpointName", "emu-pxm-absent")],
            db_proxy_endpoint_not_found_message("emu-pxm-absent"),
        ),
        (
            "the endpoint RDS created with the proxy",
            vec![("DBProxyEndpointName", row.proxy)],
            db_proxy_default_endpoint_unmodifiable_message(row.proxy, row.proxy),
        ),
        (
            "a rename onto the name another endpoint holds",
            vec![
                ("DBProxyEndpointName", row.endpoint),
                ("NewDBProxyEndpointName", sibling.endpoint),
            ],
            db_proxy_endpoint_already_exists_message(sibling.endpoint),
        ),
    ] {
        let refused = call(&router, "ModifyDBProxyEndpoint", &params).await.1;
        let actual = text(&refused, "Message");
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?} in {refused}"
        );
    }

    // RDS is regional: an endpoint of another region is no endpoint of the region a request is
    // signed for, and the modification signed for that other region changed nothing here.
    let elsewhere = call_in(
        &router,
        OTHER_REGION,
        "ModifyDBProxyEndpoint",
        &[
            ("DBProxyEndpointName", row.endpoint),
            ("NewDBProxyEndpointName", "emu-pxm-elsewhere"),
        ],
    )
    .await;
    expect_error(
        "the name of an endpoint of another region",
        elsewhere,
        404,
        "DBProxyEndpointNotFoundFault",
    );

    // Nothing of a refused modification reaches the store: both endpoints are still reported
    // under the names and with the groups they were created with, and the name the refused
    // rename asked for resolves nothing.
    for created in [row, sibling] {
        let body = report_endpoint(&router, created.case, created.endpoint).await;
        let groups = reported_ids(&body, "VpcSecurityGroupIds");
        assert_eq!(
            groups, created.created_groups,
            "case {:?}: a refused modification must leave the endpoint's groups as they were, \
             got {groups:?} in {body}",
            created.case
        );
    }
    expect_error(
        "the name the refused rename asked for",
        describe_endpoints(&router, &[("DBProxyEndpointName", "emu-pxm-elsewhere")]).await,
        404,
        "DBProxyEndpointNotFoundFault",
    );
    let default_endpoint = report_endpoint(&router, "the proxy's default endpoint", row.proxy).await;
    let is_default = text(&default_endpoint, "IsDefault");
    assert_eq!(
        is_default, "true",
        "a refused modification must leave the proxy's default endpoint where it was, got \
         {is_default:?} in {default_endpoint}"
    );
}

#[tokio::test]
async fn an_endpoint_that_is_not_there_to_change_takes_no_modification() {
    let router = emulator();
    // The row whose modification states no new name: this test drives the STATE a
    // modification is refused for, so the endpoint is addressed under one name throughout.
    let row = &MODIFICATION_CASES[1];
    create_proxy(&router, row.case, row.proxy, row.engine_family).await;

    // An endpoint that is still being brought up has no settled endpoint for a change to be
    // applied to: "other values indicate that you must wait for the endpoint to be ready"
    // (`DBProxyEndpoint$Status`). Whether this run sees that refusal or an accepted
    // modification depends only on whether the transition the create owes had already come
    // due, and the acceptance is the SAME rule: a settled endpoint takes the change.
    expect_ok(row.case, create_endpoint(&router, row).await);
    let (status, answered) = modify_endpoint(&router, row).await;
    let code = text(&answered, "Code");
    let message = text(&answered, "Message");
    let coming_up_refusal = status == 400
        && code == "InvalidDBProxyEndpointStateFault"
        && message
            == db_proxy_endpoint_unsupported_state_message(
                row.endpoint,
                DB_PROXY_ENDPOINT_STATUS_CREATING,
            );
    let applied = status == 200 && text(&answered, "Status") == DB_PROXY_ENDPOINT_STATUS_MODIFYING;
    assert!(
        coming_up_refusal || applied,
        "case {:?}: an endpoint still coming up takes no modification of its own, got {status} \
         with {answered}",
        row.case
    );
    let settled = poll_until_available(&router, row.case, row.name_after()).await;
    let named = text(&settled, "DBProxyEndpointName");
    assert_eq!(
        named,
        row.name_after(),
        "case {:?}: expected the endpoint to settle under {:?}, got {named:?} in {settled}",
        row.case,
        row.name_after()
    );

    // An endpoint whose own delete has been accepted has nothing left for a modification to
    // change — as the state fault while it is still on its way out, and as the not-found fault
    // once the removal this service owes has taken it away.
    expect_ok(
        row.case,
        call(
            &router,
            "DeleteDBProxyEndpoint",
            &[("DBProxyEndpointName", row.name_after())],
        )
        .await,
    );
    let (status, refused) = call(
        &router,
        "ModifyDBProxyEndpoint",
        &[
            ("DBProxyEndpointName", row.name_after()),
            ("VpcSecurityGroupIds.member.1", "sg-4e5f6a7b"),
        ],
    )
    .await;
    let code = text(&refused, "Code");
    let message = text(&refused, "Message");
    let leaving_refusal = status == 400
        && code == "InvalidDBProxyEndpointStateFault"
        && message
            == db_proxy_endpoint_already_deleting_message(
                row.name_after(),
                DB_PROXY_ENDPOINT_STATUS_DELETING,
            );
    let gone_refusal = status == 404
        && code == "DBProxyEndpointNotFoundFault"
        && message == db_proxy_endpoint_not_found_message(row.name_after());
    assert!(
        leaving_refusal || gone_refusal,
        "case {:?}: an endpoint on its way out takes no modification, got {status} with \
         {refused}",
        row.case
    );
}

#[tokio::test]
async fn an_endpoint_of_a_proxy_on_its_way_out_takes_no_modification() {
    let router = emulator();
    let row = &MODIFICATION_CASES[2];
    create_proxy(&router, row.case, row.proxy, row.engine_family).await;
    expect_ok(row.case, create_endpoint(&router, row).await);
    poll_until_available(&router, row.case, row.endpoint).await;

    // An endpoint is another address of ONE proxy, so a proxy whose delete has been accepted
    // takes its endpoints with it: "the requested operation can't be performed while the proxy
    // is in this state". Once the proxy is gone its endpoints are gone too, which is the
    // endpoint's own not-found fault.
    expect_ok(
        row.case,
        call(&router, "DeleteDBProxy", &[("DBProxyName", row.proxy)]).await,
    );
    let (status, refused) = modify_endpoint(&router, row).await;
    let code = text(&refused, "Code");
    let message = text(&refused, "Message");
    let proxy_refusal = status == 400
        && code == "InvalidDBProxyStateFault"
        && message == db_proxy_unsupported_state_message(row.proxy, DB_PROXY_STATUS_DELETING);
    let gone_refusal = status == 404
        && code == "DBProxyEndpointNotFoundFault"
        && message == db_proxy_endpoint_not_found_message(row.endpoint);
    assert!(
        proxy_refusal || gone_refusal,
        "case {:?}: an endpoint of a proxy on its way out takes no modification, got {status} \
         with {refused}",
        row.case
    );

    // And the proxy's removal still carries the endpoint away, under the name it still has.
    let gone_params = [("DBProxyEndpointName", row.endpoint)];
    poll_until(
        row.case,
        "the endpoint of the removed proxy",
        || describe_endpoints(&router, &gone_params),
        |status, _| status == 404,
    )
    .await;
}
