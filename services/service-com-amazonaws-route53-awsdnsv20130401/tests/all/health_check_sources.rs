// SPDX-License-Identifier: CC0-1.0

//! The health check SOURCE a private health check is probed from: its lifecycle, the
//! configuration it is created with, the tags it carries, and the gate a health check naming
//! one is held to.
//!
//! The rule under test: a health check source is a RESOURCE of the account, created
//! asynchronously from a VPC of the account's Amazon EC2 inventory and reported by its own
//! reads until a delete has finished with it — "Route 53 creates a health check source
//! asynchronously, and the initial `HealthCheckSourceStatus` is `CREATE_PENDING`. Call
//! `GetHealthCheckSource` until the status is `CREATE_COMPLETED` before you create health
//! checks that use the source" — and a health check reaches a private endpoint only from a
//! source that is ready to use.
//!
//! One source and one health check are ONE row of each class, so the tables below span it:
//! configurations differing in the number of subnets and of security groups, caller
//! references repeated with the same and with a different configuration, the four ways a
//! configuration can fail to name a usable source, and the five `EndpointType` /
//! `HealthCheckSourceId` pairings a health check can carry.
//!
//! Every test drives the service through the real router, using the SAME harness the sibling
//! health-check suites use, so what is asserted is the HTTP/restXml behaviour a Route 53
//! client sees. The VPC a source names is resolved against the account's Amazon EC2
//! inventory in the shared engine, which is why the harness that registers one is the one
//! these tests build their router with.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::state::health_check_source::{
    CREATE_COMPLETED, CREATE_IN_PROGRESS, CREATE_PENDING, DELETE_PENDING,
};
use service_com_amazonaws_route53_awsdnsv20130401::state::TAG_RESOURCE_TYPE_HEALTH_CHECK_SOURCE;

use crate::hosted_zone_records::{call, router_holding_vpcs, Reply};

/// The VPC of the account every source below is created in, the Region it was created in,
/// and one VPC the account does NOT hold — the pair a VPC-resolution row needs.
const HELD_VPC: &str = "vpc-0a1b2c3d";
const VPC_REGION: &str = "us-east-1";
const UNHELD_VPC: &str = "vpc-0f1e2d3c";

/// How long a poll waits for a source to reach the status its request started it towards,
/// and how often it looks.
///
/// GENEROUS on purpose: the CONDITION is what the test waits for, never a span, so a loaded
/// host only polls more often. The deadline is here so a status that never arrives fails
/// rather than hangs.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(25);

/// A router with just this service mounted, with the account holding [`HELD_VPC`].
fn router() -> MultiServiceRouter {
    router_holding_vpcs(&[(HELD_VPC, VPC_REGION)])
}

/// One subnet of a source configuration: the subnet, the Availability Zone it is in, and the
/// security groups Route 53 associates with the interfaces it creates there.
type Subnet = (&'static str, &'static str, &'static [&'static str]);

/// One row of the configuration table.
struct SourceRow {
    case: &'static str,
    subnets: &'static [Subnet],
}

/// The configurations a source can be created with, spanning what
/// `HealthCheckSourceConfig$SubnetConfigurationList` admits: "two or three
/// `SubnetConfiguration` elements, one in each Availability Zone", each naming "one or more
/// security groups".
const CONFIGS: &[SourceRow] = &[
    SourceRow {
        case: "two subnets, one security group each",
        subnets: &[
            (
                "subnet-00000000000000001",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
            (
                "subnet-00000000000000002",
                "use1-az2",
                &["sg-00000000000000001"],
            ),
        ],
    },
    SourceRow {
        case: "three subnets, the first with two security groups",
        subnets: &[
            (
                "subnet-00000000000000003",
                "use1-az1",
                &["sg-00000000000000001", "sg-00000000000000002"],
            ),
            (
                "subnet-00000000000000004",
                "use1-az2",
                &["sg-00000000000000003"],
            ),
            (
                "subnet-00000000000000005",
                "use1-az4",
                &["sg-00000000000000003"],
            ),
        ],
    },
];

/// The `HealthCheckSourceConfig` element one configuration sends.
fn config_element(vpc: &str, subnets: &[Subnet]) -> String {
    let written: String = subnets
        .iter()
        .map(|(subnet, zone, groups)| {
            let groups: String = groups
                .iter()
                .map(|group| format!("<SecurityGroupId>{group}</SecurityGroupId>"))
                .collect();
            format!(
                "<SubnetConfiguration><SubnetId>{subnet}</SubnetId>\
                 <AvailabilityZoneId>{zone}</AvailabilityZoneId>\
                 <SecurityGroupIdList>{groups}</SecurityGroupIdList></SubnetConfiguration>"
            )
        })
        .collect();
    format!(
        "<HealthCheckSourceConfig><VpcId>{vpc}</VpcId>\
         <SubnetConfigurationList>{written}</SubnetConfigurationList>\
         </HealthCheckSourceConfig>"
    )
}

/// `CreateHealthCheckSource` for one configuration.
async fn create_source(
    router: &MultiServiceRouter,
    reference: &str,
    vpc: &str,
    subnets: &[Subnet],
    tags: &[(&str, &str)],
) -> Reply {
    let tags: String = if tags.is_empty() {
        String::new()
    } else {
        let written: String = tags
            .iter()
            .map(|(key, value)| format!("<Tag><Key>{key}</Key><Value>{value}</Value></Tag>"))
            .collect();
        format!("<Tags>{written}</Tags>")
    };
    call(
        router,
        "POST",
        "/2013-04-01/healthchecksource",
        &format!(
            "<CreateHealthCheckSourceRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <CallerReference>{reference}</CallerReference>{}{tags}\
             </CreateHealthCheckSourceRequest>",
            config_element(vpc, subnets)
        ),
    )
    .await
}

/// Create a source and assert it was accepted, answering its id.
async fn create_source_ok(
    router: &MultiServiceRouter,
    case: &str,
    reference: &str,
    subnets: &[Subnet],
) -> String {
    let reply = create_source(router, reference, HELD_VPC, subnets, &[]).await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: expected 201 from CreateHealthCheckSource, got {} with body {}",
        reply.status, reply.body
    );
    source_id(case, &reply)
}

/// The `HealthCheckSourceId` a reply carries.
fn source_id(case: &str, reply: &Reply) -> String {
    reply
        .first("HealthCheckSourceId")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the reply must carry HealthCheckSourceId; body {}",
                reply.body
            )
        })
        .to_string()
}

/// `GetHealthCheckSource` for one source.
async fn get_source(router: &MultiServiceRouter, id: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/2013-04-01/healthchecksource/{id}"),
        "",
    )
    .await
}

/// The status a source read reports.
async fn source_status(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let read = get_source(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected 200 from GetHealthCheckSource, got {} with body {}",
        read.status, read.body
    );
    read.first("HealthCheckSourceStatus")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a read source must report its status; body {}",
                read.body
            )
        })
        .to_string()
}

/// Look at one source until it reports `want`, or the deadline passes.
async fn wait_for_status(router: &MultiServiceRouter, case: &str, id: &str, want: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let status = source_status(router, case, id).await;
        if status == want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the source {id} never reached {want}; last status {status:?}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Look at one source until it is GONE: "You can't retrieve a health check source in this
/// status: `GetHealthCheckSource` returns `NoSuchHealthCheckSource`."
async fn wait_until_gone(router: &MultiServiceRouter, case: &str, id: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = get_source(router, id).await;
        if read.status == 404 {
            assert_eq!(
                read.error_code(),
                "NoSuchHealthCheckSource",
                "case {case:?}: a source that is gone is reported as NoSuchHealthCheckSource, \
                 got body {}",
                read.body
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the source {id} never finished deleting; last body {}",
            read.body
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Every source the listing reports, as `id -> status`, paging at `page_size`.
async fn listed_sources(
    router: &MultiServiceRouter,
    case: &str,
    page_size: Option<i32>,
) -> BTreeMap<String, String> {
    let mut seen = BTreeMap::new();
    let mut token: Option<String> = None;
    for _ in 0..16 {
        let mut query: Vec<String> = Vec::new();
        if let Some(size) = page_size {
            query.push(format!("maxresults={size}"));
        }
        if let Some(at) = &token {
            query.push(format!("nexttoken={at}"));
        }
        let uri = if query.is_empty() {
            "/2013-04-01/healthchecksource".to_string()
        } else {
            format!("/2013-04-01/healthchecksource?{}", query.join("&"))
        };
        let page = call(router, "GET", &uri, "").await;
        assert_eq!(
            page.status, 200,
            "case {case:?}: expected 200 from ListHealthCheckSources, got {} with body {}",
            page.status, page.body
        );
        let ids = page.all("HealthCheckSource/HealthCheckSourceId");
        let statuses = page.all("HealthCheckSource/HealthCheckSourceStatus");
        if let Some(size) = page_size {
            assert!(
                ids.len() <= size as usize,
                "case {case:?}: a page carries at most the maxresults asked for ({size}), got \
                 {}; body {}",
                ids.len(),
                page.body
            );
        }
        for (id, status) in ids.iter().zip(&statuses) {
            seen.insert((*id).to_string(), (*status).to_string());
        }
        token = page.first("NextToken").map(str::to_string);
        if token.is_none() {
            return seen;
        }
    }
    panic!("case {case:?}: the source listing did not finish within 16 pages");
}

/// `CreateHealthCheck` for one endpoint type and source.
async fn create_health_check(
    router: &MultiServiceRouter,
    reference: &str,
    endpoint_type: Option<&str>,
    source: Option<&str>,
) -> Reply {
    let endpoint = endpoint_type
        .map(|kind| format!("<EndpointType>{kind}</EndpointType>"))
        .unwrap_or_default();
    let source = source
        .map(|id| format!("<HealthCheckSourceId>{id}</HealthCheckSourceId>"))
        .unwrap_or_default();
    // The address belongs to the endpoint type: a PRIVATE check reaches "a
    // private endpoint in your virtual private cloud", and "if you specify
    // IPAddress, it must be a private IPv4 or IPv6 address", while a PUBLIC one
    // reaches "an endpoint that is reachable over the internet", which a private
    // address is not (`HealthCheckConfig$IPAddress`).
    let address = if endpoint_type == Some("PRIVATE") {
        "10.0.1.4"
    } else {
        "192.0.2.4"
    };
    call(
        router,
        "POST",
        "/2013-04-01/healthcheck",
        &format!(
            "<CreateHealthCheckRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <CallerReference>{reference}</CallerReference><HealthCheckConfig>\
             <IPAddress>{address}</IPAddress><Port>80</Port><Type>HTTP</Type>\
             <ResourcePath>/health</ResourcePath>{endpoint}{source}</HealthCheckConfig>\
             </CreateHealthCheckRequest>"
        ),
    )
    .await
}

#[tokio::test]
async fn every_source_configuration_round_trips_through_its_own_reads() {
    let router = router();
    let mut created: Vec<(String, &SourceRow)> = Vec::new();

    for (at, row) in CONFIGS.iter().enumerate() {
        let reply = create_source(&router, &format!("reference-{at}"), HELD_VPC, row.subnets, &[]).await;
        assert_eq!(
            reply.status, 201,
            "case {:?}: expected 201 (501 = still scaffolded), got {} with body {}",
            row.case, reply.status, reply.body
        );
        let id = source_id(row.case, &reply);
        // "Immediately after you create a health check source, the status is
        // CREATE_PENDING": the source is accepted before it exists, so a caller that reads
        // it straight back still sees the transient status.
        assert_eq!(
            reply.first("HealthCheckSourceStatus"),
            Some(CREATE_PENDING),
            "case {:?}: a create answers {CREATE_PENDING}; body {}",
            row.case,
            reply.body
        );
        let location = reply.location.clone().unwrap_or_default();
        assert!(
            location.ends_with(&format!("/2013-04-01/healthchecksource/{id}")),
            "case {:?}: the Location must lead back to the source's own read, got \
             {location:?}",
            row.case
        );

        // The configuration the create was given, read back off the source: it "can't be
        // changed after you create the source", so every read reports exactly it.
        let read = get_source(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200 from GetHealthCheckSource, got {} with body {}",
            row.case, read.status, read.body
        );
        assert_eq!(
            read.first("HealthCheckSourceConfig/VpcId"),
            Some(HELD_VPC),
            "case {:?}: the source reports the VPC it was created in; body {}",
            row.case,
            read.body
        );
        let subnets = read.all("SubnetConfiguration/SubnetId");
        let zones = read.all("SubnetConfiguration/AvailabilityZoneId");
        let groups = read.all("SecurityGroupIdList/SecurityGroupId");
        assert_eq!(
            subnets,
            row.subnets
                .iter()
                .map(|(subnet, _, _)| *subnet)
                .collect::<Vec<_>>(),
            "case {:?}: the subnets are reported in the order they were given; body {}",
            row.case,
            read.body
        );
        assert_eq!(
            zones,
            row.subnets
                .iter()
                .map(|(_, zone, _)| *zone)
                .collect::<Vec<_>>(),
            "case {:?}: each subnet reports its own Availability Zone; body {}",
            row.case,
            read.body
        );
        assert_eq!(
            groups,
            row.subnets
                .iter()
                .flat_map(|(_, _, groups)| groups.iter().copied())
                .collect::<Vec<_>>(),
            "case {:?}: each subnet reports the security groups it was given; body {}",
            row.case,
            read.body
        );
        // Nothing failed, so the source carries neither reason member: Route 53 "returns
        // this member only when the status is one of those values".
        for member in ["StatusReasonCode", "StatusReason"] {
            assert_eq!(
                read.first(member),
                None,
                "case {:?}: a source nothing failed on reports no {member}; body {}",
                row.case,
                read.body
            );
        }

        created.push((id, row));
    }

    // Every source reaches the status that makes it usable, on its own: nobody advanced it.
    for (id, row) in &created {
        wait_for_status(&router, row.case, id, CREATE_COMPLETED).await;
    }

    // The account-wide listing reports each one, and the account's own quota counts them.
    let listed = listed_sources(&router, "the listing after the creates", None).await;
    for (id, row) in &created {
        assert_eq!(
            listed.get(id).map(String::as_str),
            Some(CREATE_COMPLETED),
            "case {:?}: the listing reports the source {id} and its status; got {listed:?}",
            row.case
        );
    }
    let limit = call(
        &router,
        "GET",
        "/2013-04-01/accountlimit/MAX_HEALTH_CHECK_SOURCES_BY_OWNER",
        "",
    )
    .await;
    assert_eq!(
        limit.first("Count"),
        Some(created.len().to_string().as_str()),
        "the account limit counts the sources the account holds; body {}",
        limit.body
    );

    // A page no longer than the size asked for still enumerates every source.
    let paged = listed_sources(&router, "the listing one source per page", Some(1)).await;
    assert_eq!(
        paged, listed,
        "paging the listing one source at a time enumerates the same sources"
    );
}

#[tokio::test]
async fn a_caller_reference_names_one_source() {
    let router = router();
    let row = &CONFIGS[0];
    let id = create_source_ok(&router, "the first create", "shared-reference", row.subnets).await;

    // "If you retry a CreateHealthCheckSource request with the same CallerReference and the
    // same settings as a previous request, Route 53 returns the existing health check source
    // without creating a duplicate."
    let repeated = create_source(&router, "shared-reference", HELD_VPC, row.subnets, &[]).await;
    assert_eq!(
        repeated.status, 201,
        "a repeated create is served, got {} with body {}",
        repeated.status, repeated.body
    );
    assert_eq!(
        source_id("the same request again", &repeated),
        id,
        "a repeated create reports the source the reference already names; body {}",
        repeated.body
    );
    assert_eq!(
        repeated.first("HealthCheckSourceStatus").unwrap_or_default(),
        source_status(&router, "the same request again", &id).await,
        "a repeated create reports the current status of the existing source"
    );
    assert_eq!(
        listed_sources(&router, "after the repeated create", None)
            .await
            .len(),
        1,
        "a repeated create duplicates nothing"
    );

    // "If a health check source with the same CallerReference already exists and the
    // settings differ, Route 53 returns a HealthCheckSourceAlreadyExists error."
    let refused = create_source(
        &router,
        "shared-reference",
        HELD_VPC,
        CONFIGS[1].subnets,
        &[],
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (409, "HealthCheckSourceAlreadyExists"),
        "a reference that already names another configuration is a collision; body {}",
        refused.body
    );
}

/// One row of the unusable-configuration table: what is wrong with it, and the refusal it
/// earns.
struct RefusalRow {
    case: &'static str,
    vpc: &'static str,
    subnets: &'static [Subnet],
    status: u16,
    code: &'static str,
}

const REFUSALS: &[RefusalRow] = &[
    RefusalRow {
        case: "a VPC id that is not an Amazon VPC id",
        vpc: "not-a-vpc",
        subnets: &[
            (
                "subnet-00000000000000011",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
            (
                "subnet-00000000000000012",
                "use1-az2",
                &["sg-00000000000000001"],
            ),
        ],
        status: 400,
        code: "InvalidVPCId",
    },
    RefusalRow {
        case: "a VPC the account does not hold",
        vpc: UNHELD_VPC,
        subnets: &[
            (
                "subnet-00000000000000013",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
            (
                "subnet-00000000000000014",
                "use1-az2",
                &["sg-00000000000000001"],
            ),
        ],
        status: 400,
        code: "InvalidVPCId",
    },
    RefusalRow {
        case: "two subnets in one Availability Zone",
        vpc: HELD_VPC,
        subnets: &[
            (
                "subnet-00000000000000015",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
            (
                "subnet-00000000000000016",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
        ],
        status: 400,
        code: "InvalidInput",
    },
    RefusalRow {
        case: "the same subnet twice",
        vpc: HELD_VPC,
        subnets: &[
            (
                "subnet-00000000000000017",
                "use1-az1",
                &["sg-00000000000000001"],
            ),
            (
                "subnet-00000000000000017",
                "use1-az2",
                &["sg-00000000000000001"],
            ),
        ],
        status: 400,
        code: "InvalidInput",
    },
];

#[tokio::test]
async fn a_configuration_that_names_no_usable_source_is_refused_and_creates_nothing() {
    let router = router();
    for (at, row) in REFUSALS.iter().enumerate() {
        let refused = create_source(
            &router,
            &format!("refused-{at}"),
            row.vpc,
            row.subnets,
            &[],
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (row.status, row.code),
            "case {:?}: expected HTTP {} {}, got {} with body {}",
            row.case,
            row.status,
            row.code,
            refused.status,
            refused.body
        );
    }
    assert!(
        listed_sources(&router, "after the refusals", None)
            .await
            .is_empty(),
        "a refused create leaves the account holding no source"
    );
}

/// One row of the health-check gate table.
struct GateRow {
    case: &'static str,
    endpoint_type: Option<&'static str>,
    /// Whether the request names the source the test created.
    names_source: bool,
    status: u16,
}

const GATES: &[GateRow] = &[
    GateRow {
        case: "a private health check naming a ready source",
        endpoint_type: Some("PRIVATE"),
        names_source: true,
        status: 201,
    },
    GateRow {
        case: "a private health check naming no source",
        endpoint_type: Some("PRIVATE"),
        names_source: false,
        status: 400,
    },
    GateRow {
        case: "a public health check naming a source",
        endpoint_type: Some("PUBLIC"),
        names_source: true,
        status: 400,
    },
    GateRow {
        case: "a health check naming no endpoint type and a source",
        endpoint_type: None,
        names_source: true,
        status: 400,
    },
    GateRow {
        case: "a public health check naming no source",
        endpoint_type: Some("PUBLIC"),
        names_source: false,
        status: 201,
    },
];

#[tokio::test]
async fn a_health_check_reaches_a_private_endpoint_only_from_a_ready_source() {
    let router = router();
    let source = create_source_ok(&router, "the source", "gate-source", CONFIGS[0].subnets).await;

    // "You can't use the source in a health check until its status is CREATE_COMPLETED": a
    // check created while the source is still being created is refused.
    let too_early = create_health_check(&router, "too-early", Some("PRIVATE"), Some(&source)).await;
    assert_eq!(
        (too_early.status, too_early.error_code()),
        (400, "InvalidInput"),
        "a check created before its source is ready is refused; body {}",
        too_early.body
    );
    let message = too_early.first("Error/Message").unwrap_or("");
    assert!(
        message.contains(CREATE_PENDING) || message.contains(CREATE_IN_PROGRESS),
        "the refusal names the status the source is in, got {message:?}"
    );

    wait_for_status(&router, "the source", &source, CREATE_COMPLETED).await;

    let mut private_check: Vec<String> = Vec::new();
    for (at, gate) in GATES.iter().enumerate() {
        let reply = create_health_check(
            &router,
            &format!("gate-{at}"),
            gate.endpoint_type,
            gate.names_source.then_some(source.as_str()),
        )
        .await;
        assert_eq!(
            reply.status, gate.status,
            "case {:?}: expected HTTP {}, got {} with body {}",
            gate.case, gate.status, reply.status, reply.body
        );
        if gate.status != 201 {
            assert_eq!(
                reply.error_code(),
                "InvalidInput",
                "case {:?}: an unusable pairing is refused as InvalidInput; body {}",
                gate.case,
                reply.body
            );
            continue;
        }
        // The create is proved by reading the health check back: the source it is probed
        // from is part of the configuration the read reports.
        let id = reply
            .first("HealthCheck/Id")
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the create must answer HealthCheck/Id; body {}",
                    gate.case, reply.body
                )
            })
            .to_string();
        let read = call(&router, "GET", &format!("/2013-04-01/healthcheck/{id}"), "").await;
        assert_eq!(
            read.first("HealthCheckSourceId"),
            gate.names_source.then_some(source.as_str()),
            "case {:?}: the health check reports the source it is probed from; body {}",
            gate.case,
            read.body
        );
        if gate.names_source {
            private_check.push(id);
        }
    }

    // The listing OF the source reports the health checks probed from it, and only those.
    let listed = call(
        &router,
        "GET",
        &format!("/2013-04-01/healthchecks/source/{source}"),
        "",
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "expected 200 from ListHealthChecksBySource, got {} with body {}",
        listed.status, listed.body
    );
    assert_eq!(
        listed
            .all("HealthCheck/Id")
            .iter()
            .map(|id| (*id).to_string())
            .collect::<Vec<_>>(),
        private_check,
        "the listing of a source reports the checks that name it; body {}",
        listed.body
    );
    assert_eq!(
        listed.first("IsTruncated"),
        Some("false"),
        "a listing that reports every check of the source is not truncated; body {}",
        listed.body
    );

    // A source id nothing created is a not-found rather than an empty listing.
    let missing = call(
        &router,
        "GET",
        "/2013-04-01/healthchecks/source/00000000-0000-0000-0000-000000000000",
        "",
    )
    .await;
    assert_eq!(
        (missing.status, missing.error_code()),
        (404, "NoSuchHealthCheckSource"),
        "a listing of a source nothing created is a not-found; body {}",
        missing.body
    );
}

#[tokio::test]
async fn a_source_is_deleted_only_once_no_health_check_uses_it() {
    let router = router();
    let source =
        create_source_ok(&router, "the source", "delete-source", CONFIGS[0].subnets).await;
    let delete_uri = format!("/2013-04-01/healthchecksource/{source}");

    // "The request also fails with InvalidInput if the status of the health check source is
    // CREATE_PENDING or CREATE_IN_PROGRESS."
    let too_early = call(&router, "DELETE", &delete_uri, "").await;
    assert_eq!(
        (too_early.status, too_early.error_code()),
        (400, "InvalidInput"),
        "a delete of a source still being created is refused; body {}",
        too_early.body
    );

    wait_for_status(&router, "the source", &source, CREATE_COMPLETED).await;

    let check = create_health_check(&router, "delete-check", Some("PRIVATE"), Some(&source)).await;
    assert_eq!(
        check.status, 201,
        "expected 201 from CreateHealthCheck, got {} with body {}",
        check.status, check.body
    );
    let check_id = check.first("HealthCheck/Id").unwrap_or_default().to_string();

    // "Before you delete a health check source, delete or update any health checks that
    // reference it. Otherwise, the request fails with InvalidInput."
    let refused = call(&router, "DELETE", &delete_uri, "").await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidInput"),
        "a delete is refused while a check uses the source; body {}",
        refused.body
    );
    assert!(
        refused
            .first("Error/Message")
            .unwrap_or("")
            .contains(&check_id),
        "the refusal names the health check that holds the source back, got body {}",
        refused.body
    );

    let dropped = call(
        &router,
        "DELETE",
        &format!("/2013-04-01/healthcheck/{check_id}"),
        "",
    )
    .await;
    assert_eq!(
        dropped.status, 200,
        "expected 200 from DeleteHealthCheck, got {} with body {}",
        dropped.status, dropped.body
    );

    let accepted = call(&router, "DELETE", &delete_uri, "").await;
    assert_eq!(
        accepted.status, 200,
        "expected 200 from DeleteHealthCheckSource, got {} with body {}",
        accepted.status, accepted.body
    );
    assert_eq!(
        accepted.first("HealthCheckSourceStatus"),
        Some(DELETE_PENDING),
        "an accepted delete answers {DELETE_PENDING}; body {}",
        accepted.body
    );

    // The source finishes deleting on its own, and once it has it "no longer appears in the
    // results of ListHealthCheckSources" and its own read is a not-found.
    wait_until_gone(&router, "the delete", &source).await;
    assert!(
        listed_sources(&router, "after the delete", None)
            .await
            .is_empty(),
        "a deleted source is reported by no listing"
    );
    let again = call(&router, "DELETE", &delete_uri, "").await;
    assert_eq!(
        (again.status, again.error_code()),
        (404, "NoSuchHealthCheckSource"),
        "deleting an already deleted source is a not-found; body {}",
        again.body
    );
}

#[tokio::test]
async fn a_source_carries_the_tags_written_on_it() {
    let router = router();
    let created = create_source(
        &router,
        "tagged-source",
        HELD_VPC,
        CONFIGS[0].subnets,
        &[("team", "network"), ("tier", "private")],
    )
    .await;
    assert_eq!(
        created.status, 201,
        "expected 201 from CreateHealthCheckSource, got {} with body {}",
        created.status, created.body
    );
    let source = source_id("the tagged source", &created);
    let tag_uri = format!("/2013-04-01/tags/{TAG_RESOURCE_TYPE_HEALTH_CHECK_SOURCE}/{source}");

    // The tags the create was given are the source's own, read back through the tag read for
    // the source resource type.
    let read = call(&router, "GET", &tag_uri, "").await;
    assert_eq!(
        read.status, 200,
        "expected 200 from ListTagsForResource, got {} with body {}",
        read.status, read.body
    );
    assert_eq!(
        tags_of(&read),
        BTreeMap::from([
            ("team".to_string(), "network".to_string()),
            ("tier".to_string(), "private".to_string()),
        ]),
        "a source reports the tags its create was given; body {}",
        read.body
    );
    assert_eq!(
        read.first("ResourceId"),
        Some(source.as_str()),
        "the tag set names the source it was read for; body {}",
        read.body
    );

    // A tag change edits one key and removes another, exactly as it does on a zone or a
    // health check.
    let changed = call(
        &router,
        "POST",
        &tag_uri,
        "<ChangeTagsForResourceRequest \
         xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
         <AddTags><Tag><Key>team</Key><Value>platform</Value></Tag></AddTags>\
         <RemoveTagKeys><Key>tier</Key></RemoveTagKeys></ChangeTagsForResourceRequest>",
    )
    .await;
    assert_eq!(
        changed.status, 200,
        "expected 200 from ChangeTagsForResource, got {} with body {}",
        changed.status, changed.body
    );
    let read = call(&router, "GET", &tag_uri, "").await;
    assert_eq!(
        tags_of(&read),
        BTreeMap::from([("team".to_string(), "platform".to_string())]),
        "a tag change leaves the source carrying what it asked for; body {}",
        read.body
    );

    // A source id nothing created carries no tags to read: the tag read answers the source's
    // own not-found.
    let missing = call(
        &router,
        "GET",
        &format!(
            "/2013-04-01/tags/{TAG_RESOURCE_TYPE_HEALTH_CHECK_SOURCE}/\
             00000000-0000-0000-0000-000000000000"
        ),
        "",
    )
    .await;
    assert_eq!(
        (missing.status, missing.error_code()),
        (404, "NoSuchHealthCheckSource"),
        "the tag read of a source nothing created is a not-found; body {}",
        missing.body
    );
}

/// The tag set a tag read reports, as `key -> value`.
fn tags_of(reply: &Reply) -> BTreeMap<String, String> {
    reply
        .all("Tag/Key")
        .into_iter()
        .zip(reply.all("Tag/Value"))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}
