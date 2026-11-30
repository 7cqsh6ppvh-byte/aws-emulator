// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `DBProxy` envelope reports about the proxy's PLACEMENT and
//! about how its clients authenticate: `DBProxy$VpcId`, `DBProxy$VpcSecurityGroupIds`,
//! `DBProxy$VpcSubnetIds`, each `Auth` entry's `ClientPasswordAuthType`, and the
//! `DBProxy$Endpoint` a client puts in its connection string.
//!
//! Every call goes over the wire: Amazon RDS is mounted on a `MultiServiceRouter` exactly as
//! the production router mounts it, beside Amazon EC2 on the SAME engine, and each request is
//! a real awsQuery form POST carrying the SigV4 credential scope the router keys on. The
//! assertions read the XML the emulator answers with, so a handler that computed nothing
//! could not pass them.
//!
//! The rule under test: a proxy envelope projects the placement and the authentication the
//! create RESOLVED and STORED, member for member — "provides the VPC ID of the DB proxy" is
//! the VPC the service that OWNS subnets names for the subnets the request placed the proxy
//! in, "provides a list of VPC security groups that the proxy belongs to" is a LIST carrying
//! the groups the request named, or, where it named none, the default group EC2 minted with
//! that VPC, and "the type of authentication the proxy uses for connections from clients" is
//! the `ClientPasswordAuthType` each `Auth` entry stated, or the default its ENGINE FAMILY
//! publishes where the entry stated none. `Endpoint` is "the endpoint that you can use to
//! connect to the DB proxy", so for a family whose wire this emulator speaks it is the
//! address of the listener it opened for that proxy — an address this process answers on,
//! never a name that resolves nowhere. Every member reads back unchanged through
//! `DescribeDBProxies`, and a modification that replaces the authentication settings is
//! projected by the same rule.
//!
//! The rows span what the rule generalises over: all three values `EngineFamily` publishes
//! (`smithy_query(query="shape", shape="EngineFamily")`: `MYSQL | POSTGRESQL | SQLSERVER`,
//! the first two being the wires this emulator speaks and the third one it does not), two
//! different VPCs of the account so a reported `VpcId` cannot be a function of the Region,
//! one and two subnets, security groups named by the request and none at all, and `Auth`
//! lists of one and two entries with the client password auth type stated and omitted.
//!
//! Every VPC, subnet and security group id in an assertion is one Amazon EC2 MINTED and
//! reported back, so no expected value here is computed the way the code under test computes
//! it. A transition this service owes is waited for by polling a REPORTING call through the
//! poll loop this test target shares (`lifecycle_poll_loops::poll_until`), so the CONDITION
//! is what ends every wait below.

use service_com_amazonaws_rds_amazonrdsv19::state::db_proxies::default_client_password_auth_type;
use service_com_amazonaws_rds_amazonrdsv19::state::DB_PROXY_STATUS_AVAILABLE;

use crate::db_instances::{call_in, expect_ok, subtrees, text, texts, REGION};
use crate::db_subnet_group_ec2_zones::Account;
use crate::lifecycle_poll_loops::poll_until;

/// An IAM role ARN of the form `CreateDBProxy$RoleArn` takes.
const PROXY_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/rds-proxy";

/// A Secrets Manager ARN of the form one `Auth` entry's `SecretArn` takes.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-west-2:000000000000:secret:proxy-user";

/// One row of the placement table.
struct PlacementCase {
    case: &'static str,
    proxy: &'static str,
    /// `EngineFamily`, which decides both the default client password auth type and whether
    /// this emulator speaks the proxy's wire.
    engine_family: &'static str,
    /// Which of the account's two VPCs the row places the proxy in.
    vpc: usize,
    /// How many of that VPC's subnets the create names.
    subnets: usize,
    /// How many security groups of its OWN the create names; a row that names none reports
    /// the VPC's default group instead.
    own_security_groups: usize,
    /// One entry per `Auth` member the create states, carrying the `ClientPasswordAuthType`
    /// that entry states — `None` where it states none and the entry takes the default of
    /// the proxy's engine family.
    auth: &'static [Option<&'static str>],
    /// Whether this emulator speaks the family's database wire, so the proxy's endpoint is a
    /// listener of its own that a client in this process can dial.
    serves_the_wire: bool,
}

/// The proxies the rule is read over. The `ClientPasswordAuthType` values stated below are
/// from that member's own enum (`smithy_query(query="shape",
/// shape="ClientPasswordAuthType")`: `MYSQL_NATIVE_PASSWORD | MYSQL_CACHING_SHA2_PASSWORD |
/// POSTGRES_SCRAM_SHA_256 | POSTGRES_MD5 | SQL_SERVER_AUTHENTICATION`), and each row states
/// one its family's default is NOT, so a default reported where a value was stated would
/// show.
const PLACEMENT_CASES: &[PlacementCase] = &[
    PlacementCase {
        case: "a MySQL proxy in two subnets of the first VPC, with one security group of its \
               own and an Auth entry stating its client password auth type",
        proxy: "emu-proxy-placement-mysql",
        engine_family: "MYSQL",
        vpc: 0,
        subnets: 2,
        own_security_groups: 1,
        auth: &[Some("MYSQL_NATIVE_PASSWORD")],
        serves_the_wire: true,
    },
    PlacementCase {
        case: "a PostgreSQL proxy in one subnet of the first VPC, with no security group of \
               its own and two Auth entries, one stating its type and one taking the family \
               default",
        proxy: "emu-proxy-placement-postgres",
        engine_family: "POSTGRESQL",
        vpc: 0,
        subnets: 1,
        own_security_groups: 0,
        auth: &[Some("POSTGRES_MD5"), None],
        serves_the_wire: true,
    },
    PlacementCase {
        case: "a SQL Server proxy in one subnet of the SECOND VPC, with two security groups \
               of its own and an Auth entry taking the family default",
        proxy: "emu-proxy-placement-sqlserver",
        engine_family: "SQLSERVER",
        vpc: 1,
        subnets: 1,
        own_security_groups: 2,
        auth: &[None],
        serves_the_wire: false,
    },
];

/// The network the rows are placed in: two VPCs of the account, each with subnets EC2 minted
/// in it, plus the security groups a row names and the default group EC2 created with each
/// VPC.
struct Placed {
    account: Account,
    /// Per VPC: the id EC2 minted, its subnets, the groups a row of that VPC names, and the
    /// default group EC2 created with it.
    vpcs: Vec<PlacedVpc>,
}

/// One VPC of [`Placed`], as EC2 reports it.
struct PlacedVpc {
    id: String,
    subnets: Vec<String>,
    /// Groups created in this VPC for the rows that name groups of their own, in id order of
    /// creation.
    own_groups: Vec<String>,
    /// The group EC2 created WITH the VPC: "your VPC automatically comes with a default
    /// security group", which is the group a proxy naming none belongs to.
    default_group: String,
}

impl Placed {
    /// Two VPCs, subnets in each of the Region's first two zones, and the security groups the
    /// rows need — every one of them minted by Amazon EC2.
    async fn build() -> Self {
        let account = Account::new();
        let zones = account.zones().await;
        let mut vpcs = Vec::new();
        for (index, cidr) in ["10.61.0.0/16", "10.62.0.0/16"].into_iter().enumerate() {
            let id = account.create_vpc(cidr).await;
            let prefix = cidr.split('.').nth(1).unwrap_or_default();
            let mut subnets = Vec::new();
            for (offset, zone) in zones.iter().take(2).enumerate() {
                subnets.push(
                    account
                        .create_subnet(&id, &format!("10.{prefix}.{}.0/24", offset + 1), zone)
                        .await,
                );
            }
            let mut own_groups = Vec::new();
            for group in 0..2 {
                own_groups.push(
                    create_security_group(&account, &id, &format!("emu-proxy-group-{index}-{group}"))
                        .await,
                );
            }
            let default_group = default_security_group(&account, &id).await;
            vpcs.push(PlacedVpc {
                id,
                subnets,
                own_groups,
                default_group,
            });
        }
        Self { account, vpcs }
    }

    /// The VPC a row is placed in.
    fn vpc_of(&self, row: &PlacementCase) -> &PlacedVpc {
        self.vpcs
            .get(row.vpc)
            .unwrap_or_else(|| panic!("case {:?}: the account must hold that VPC", row.case))
    }

    /// The subnets a row's create names, as EC2 minted them.
    fn subnets_of(&self, row: &PlacementCase) -> Vec<String> {
        self.vpc_of(row).subnets[..row.subnets].to_vec()
    }

    /// The security groups a row's proxy must report: the ones its create names, or — for a
    /// create that names none — the default group EC2 made with the VPC.
    fn security_groups_of(&self, row: &PlacementCase) -> Vec<String> {
        let vpc = self.vpc_of(row);
        if row.own_security_groups == 0 {
            return vec![vpc.default_group.clone()];
        }
        vpc.own_groups[..row.own_security_groups].to_vec()
    }
}

/// The security group `ec2:CreateSecurityGroup` mints in `vpc_id`, as the id EC2 reported.
async fn create_security_group(account: &Account, vpc_id: &str, name: &str) -> String {
    account
        .ec2
        .create_security_group()
        .group_name(name)
        .description("a group a DB proxy is placed in")
        .vpc_id(vpc_id)
        .send()
        .await
        .unwrap_or_else(|error| panic!("EC2 must create the security group {name}: {error:?}"))
        .group_id()
        .map(str::to_string)
        .expect("CreateSecurityGroup must report the group it minted")
}

/// The id EC2 reports for the DEFAULT security group of `vpc_id` — the group "your VPC
/// automatically comes with" — read from the owner of security groups rather than composed
/// here.
async fn default_security_group(account: &Account, vpc_id: &str) -> String {
    let of_vpc = ::aws_sdk_ec2::types::Filter::builder()
        .name("vpc-id")
        .values(vpc_id)
        .build();
    let named_default = ::aws_sdk_ec2::types::Filter::builder()
        .name("group-name")
        .values("default")
        .build();
    account
        .ec2
        .describe_security_groups()
        .filters(of_vpc)
        .filters(named_default)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("EC2 must report the default security group of {vpc_id}: {error:?}")
        })
        .security_groups()
        .iter()
        .find_map(|group| group.group_id().map(str::to_string))
        .unwrap_or_else(|| panic!("every VPC comes with a default security group, {vpc_id} has none"))
}

/// The VPC Amazon EC2 reports for `subnets`, asserted to be the ONE VPC all of them lie in:
/// the value every `VpcId` assertion below is made against, read from the owner of subnets.
async fn vpc_of_subnets(account: &Account, case: &str, subnets: &[String]) -> String {
    let mut reported: Vec<String> = Vec::new();
    for subnet in subnets {
        let of_subnet = account
            .ec2
            .describe_subnets()
            .subnet_ids(subnet)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: EC2 must report {subnet}: {error:?}"));
        let vpc = of_subnet
            .subnets()
            .iter()
            .find(|held| held.subnet_id() == Some(subnet.as_str()))
            .and_then(::aws_sdk_ec2::types::Subnet::vpc_id)
            .unwrap_or_else(|| panic!("case {case:?}: EC2 must name a VPC for {subnet}"))
            .to_string();
        reported.push(vpc);
    }
    reported.dedup();
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: the subnets of one proxy must lie in one VPC, got {reported:?}"
    );
    reported.into_iter().next().expect("checked just above")
}

/// `CreateDBProxy` for one row, over the subnets and groups EC2 minted for it.
async fn create_proxy(placed: &Placed, row: &PlacementCase) -> String {
    let mut params: Vec<(String, String)> = vec![
        ("DBProxyName".to_string(), row.proxy.to_string()),
        ("EngineFamily".to_string(), row.engine_family.to_string()),
        ("RoleArn".to_string(), PROXY_ROLE_ARN.to_string()),
    ];
    for (index, subnet) in placed.subnets_of(row).iter().enumerate() {
        params.push((
            format!("VpcSubnetIds.member.{}", index + 1),
            subnet.clone(),
        ));
    }
    if row.own_security_groups > 0 {
        for (index, group) in placed.security_groups_of(row).iter().enumerate() {
            params.push((
                format!("VpcSecurityGroupIds.member.{}", index + 1),
                group.clone(),
            ));
        }
    }
    params.extend(auth_params(row.auth));
    expect_ok(
        row.case,
        call_in(&placed.account.router, REGION, "CreateDBProxy", &params).await,
    )
}

/// The `Auth` members of one request: one entry per stated type, each carrying the members a
/// secrets-based entry does, and `ClientPasswordAuthType` only where the entry states one.
fn auth_params(auth: &[Option<&str>]) -> Vec<(String, String)> {
    let mut params: Vec<(String, String)> = Vec::new();
    for (index, stated) in auth.iter().enumerate() {
        let entry = index + 1;
        params.push((format!("Auth.member.{entry}.AuthScheme"), "SECRETS".to_string()));
        params.push((
            format!("Auth.member.{entry}.UserName"),
            format!("appuser{entry}"),
        ));
        params.push((
            format!("Auth.member.{entry}.SecretArn"),
            format!("{SECRET_ARN}-{entry}"),
        ));
        if let Some(stated) = stated {
            params.push((
                format!("Auth.member.{entry}.ClientPasswordAuthType"),
                (*stated).to_string(),
            ));
        }
    }
    params
}

/// `DescribeDBProxies` for one proxy, answered with the status and the body.
async fn describe_proxy(placed: &Placed, proxy: &str) -> (u16, String) {
    call_in(
        &placed.account.router,
        REGION,
        "DescribeDBProxies",
        &[("DBProxyName", proxy)],
    )
    .await
}

/// The one proxy a report carries, once it has reached `available` — the status the create
/// owes it, waited for by polling this REPORTING call.
async fn the_available_proxy(placed: &Placed, row: &PlacementCase) -> String {
    let (body, _) = poll_until(
        row.case,
        "the proxy to report available",
        || describe_proxy(placed, row.proxy),
        |status, body| status == 200 && text(body, "Status") == DB_PROXY_STATUS_AVAILABLE,
    )
    .await;
    the_proxy(row.case, &body)
}

/// The subtree holding the ONE proxy an envelope reports, whose members are its shallowest
/// elements.
///
/// A mutation answers with a `<DBProxy>` of its own, while the report wraps each proxy in a
/// `<member>` of its `<DBProxies>` list — and a `<member>` is also what every id list INSIDE
/// a proxy carries, so the proxy is addressed through the element that HOLDS it rather than
/// through that name. The proxy count is read off `DBProxyArn`, which one proxy carries
/// exactly once.
fn the_proxy(case: &str, body: &str) -> String {
    let reported = texts(body, "DBProxyArn");
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: expected exactly one proxy, got {reported:?} in {body}"
    );
    subtrees(body, "DBProxies")
        .into_iter()
        .chain(subtrees(body, "DBProxy"))
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a proxy envelope, got {body}"))
}

/// The ids one `<member>` list of an envelope carries, in the order it reports them.
///
/// `VpcSubnetIds` and `VpcSecurityGroupIds` are both `<member>` lists, so the ids are read
/// out of the one subtree that holds them rather than out of the whole document — a scalar
/// in that member's place would read back as no ids at all.
fn reported_ids(proxy: &str, member: &str) -> Vec<String> {
    subtrees(proxy, member)
        .first()
        .map(|list| texts(list, "member"))
        .unwrap_or_default()
}

/// The `ClientPasswordAuthType` of every `Auth` entry an envelope reports, in order, with
/// `None` for an entry that reports none.
fn reported_client_auth_types(proxy: &str) -> Vec<Option<String>> {
    let Some(list) = subtrees(proxy, "Auth").first().cloned() else {
        return Vec::new();
    };
    subtrees(&list, "member")
        .iter()
        .map(|entry| {
            let found = texts(entry, "ClientPasswordAuthType");
            found.into_iter().next()
        })
        .collect()
}

/// What each `Auth` entry of a row must report: the type the entry stated, else the default
/// its engine family publishes.
fn expected_client_auth_types(row: &PlacementCase) -> Vec<Option<String>> {
    row.auth
        .iter()
        .map(|stated| Some(stated_or_family_default(row.engine_family, *stated)))
        .collect()
}

/// The `ClientPasswordAuthType` one `Auth` entry must report: the value the entry STATED,
/// and otherwise the default `engine_family` publishes
/// (`state::db_proxies::default_client_password_auth_type`, which carries the member's own
/// documented per-engine defaults).
fn stated_or_family_default(engine_family: &str, stated: Option<&str>) -> String {
    match stated {
        Some(stated) => stated.to_string(),
        None => default_client_password_auth_type(engine_family).to_string(),
    }
}

/// Assert the endpoint a proxy publishes is an address this emulator ANSWERS on, for a family
/// whose wire it speaks: the register an in-process client dials through resolves the
/// published `host:port` to a plane this service serves.
///
/// A family whose database wire this emulator does not speak has no listener of its own to
/// lead a client to, so its proxy keeps the name RDS publishes for a proxy endpoint; the
/// assertion for such a row is that the member is published at all.
fn assert_published_endpoint(placed: &Placed, row: &PlacementCase, endpoint: &str) {
    assert!(
        !endpoint.is_empty(),
        "case {:?}: the proxy must publish an endpoint of its own",
        row.case
    );
    if !row.serves_the_wire {
        return;
    }
    let (host, port) = endpoint.rsplit_once(':').unwrap_or_else(|| {
        panic!(
            "case {:?}: a served proxy endpoint carries the port its listener landed on, got \
             {endpoint:?}",
            row.case
        )
    });
    let port: u16 = port.parse().unwrap_or_else(|_| {
        panic!(
            "case {:?}: expected the port of the proxy's own listener, got {endpoint:?}",
            row.case
        )
    });
    let planes = ::service_common::dialable_data_planes::DialablePlanes::of(&*placed.account.engine)
        .expect("the engine vends the records of the planes it has opened");
    let dialed = planes.dialable(host, port);
    assert_eq!(
        dialed.as_ref().map(|dialed| dialed.served_by.clone()).as_deref(),
        Some("rds"),
        "case {:?}: the published address {endpoint:?} must resolve to a plane this emulator \
         serves, got {dialed:?}",
        row.case
    );
}

/// Assert one `DBProxy` envelope reports the placement and the authentication of `row`.
fn assert_projects_its_placement(
    placed: &Placed,
    row: &PlacementCase,
    what: &str,
    proxy: &str,
    vpc: &str,
    expected_auth: &[Option<String>],
) {
    let case = row.case;
    assert_eq!(
        text(proxy, "VpcId"),
        vpc,
        "case {case:?} ({what}): expected the VPC EC2 names for the proxy's subnets, got \
         {proxy}"
    );
    for (member, expected) in [
        ("VpcSubnetIds", placed.subnets_of(row)),
        ("VpcSecurityGroupIds", placed.security_groups_of(row)),
    ] {
        let reported = reported_ids(proxy, member);
        assert_eq!(
            reported, expected,
            "case {case:?} ({what}): expected {member} {expected:?} as a member list, got \
             {reported:?} in {proxy}"
        );
    }
    let reported_auth = reported_client_auth_types(proxy);
    assert_eq!(
        reported_auth, expected_auth,
        "case {case:?} ({what}): expected the client password auth type of every Auth entry \
         to be {expected_auth:?}, got {reported_auth:?} in {proxy}"
    );
    assert_published_endpoint(placed, row, &text(proxy, "Endpoint"));
}

/// RULE: a proxy envelope projects the VPC the owner of subnets names for the proxy's
/// subnets, the security groups it belongs to as a member LIST, each `Auth` entry's client
/// password auth type, and an endpoint this emulator answers on — on the create and on the
/// read back alike.
#[tokio::test]
async fn the_proxy_envelope_projects_its_vpc_placement_subnets_groups_and_client_auth() {
    let placed = Placed::build().await;

    for row in PLACEMENT_CASES {
        let subnets = placed.subnets_of(row);
        let vpc = vpc_of_subnets(&placed.account, row.case, &subnets).await;
        // The VPC under test is the one EC2 holds the subnets in, which is also the VPC the
        // row placed them in: a `VpcId` read off the Region rather than off the subnets
        // would be the same for both rows, so the two VPCs are asserted to differ.
        assert_eq!(
            vpc,
            placed.vpc_of(row).id,
            "case {:?}: the subnets must lie in the VPC they were created in",
            row.case
        );
        let expected_auth = expected_client_auth_types(row);

        let created = the_proxy(row.case, &create_proxy(&placed, row).await);
        assert_projects_its_placement(
            &placed,
            row,
            "the create",
            &created,
            &vpc,
            &expected_auth,
        );

        // The READ reports the same placement: the members are projected from the record the
        // create stored rather than recomputed per answer.
        let described = the_available_proxy(&placed, row).await;
        assert_projects_its_placement(
            &placed,
            row,
            "the read back",
            &described,
            &vpc,
            &expected_auth,
        );
        assert_eq!(
            text(&described, "Endpoint"),
            text(&created, "Endpoint"),
            "case {:?}: the endpoint the create published must be the one the read reports",
            row.case
        );
    }

    // Two proxies of two different VPCs report two different `VpcId`s: the member is read
    // off the placement, so it cannot be a constant of the Region.
    let first = the_available_proxy(&placed, &PLACEMENT_CASES[0]).await;
    let other = the_available_proxy(&placed, &PLACEMENT_CASES[2]).await;
    assert_ne!(
        text(&first, "VpcId"),
        text(&other, "VpcId"),
        "proxies placed in two VPCs must report their own VPC, got {first} and {other}"
    );
}

/// RULE: the same projection applies to the authentication settings a MODIFICATION replaces —
/// "the new authentication settings for the DBProxy" — so an entry that states no
/// `ClientPasswordAuthType` reports the default of the family the proxy runs, and the
/// placement the create resolved is untouched by it.
#[tokio::test]
async fn a_modification_projects_the_replaced_auth_entries_by_the_same_rule() {
    let placed = Placed::build().await;
    // The MySQL row states its type at the create, so a modification that states none is a
    // change the envelope has to show: the family default replaces the stated value.
    let row = &PLACEMENT_CASES[0];
    let subnets = placed.subnets_of(row);
    let vpc = vpc_of_subnets(&placed.account, row.case, &subnets).await;
    create_proxy(&placed, row).await;
    the_available_proxy(&placed, row).await;

    let replaced: Vec<Option<&str>> = vec![None, Some("MYSQL_CACHING_SHA2_PASSWORD")];
    let mut params: Vec<(String, String)> =
        vec![("DBProxyName".to_string(), row.proxy.to_string())];
    params.extend(auth_params(&replaced));
    let modified = the_proxy(
        row.case,
        &expect_ok(
            row.case,
            call_in(&placed.account.router, REGION, "ModifyDBProxy", &params).await,
        ),
    );
    let expected: Vec<Option<String>> = replaced
        .iter()
        .map(|stated| Some(stated_or_family_default(row.engine_family, *stated)))
        .collect();
    assert_projects_its_placement(&placed, row, "the modify", &modified, &vpc, &expected);

    // And the read back reports what the modification put in force, from the one record.
    let described = the_available_proxy(&placed, row).await;
    assert_projects_its_placement(&placed, row, "after the modify", &described, &vpc, &expected);
}
