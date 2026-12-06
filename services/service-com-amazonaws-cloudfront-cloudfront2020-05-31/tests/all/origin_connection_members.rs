// SPDX-License-Identifier: CC0-1.0

//! The `Origin` members a distribution's configuration states, end to end over HTTP: the values
//! its CONNECTION members admit, and the configuration a create reports back.
//!
//! RULE 1: an origin's connection members each document the values they admit, and a
//! configuration carrying a value outside one of them is refused with `InvalidArgument` (HTTP
//! 400) naming that member and the range it admits, with nothing stored.
//! `Origin$ConnectionAttempts` is "the number of times that CloudFront attempts to connect to
//! the origin. The minimum number is 1, the maximum is 3, and the default (if you don't specify
//! otherwise) is 3" and `Origin$ConnectionTimeout` is "the number of seconds that CloudFront
//! waits when trying to establish a connection to the origin. The minimum timeout is 1 second,
//! the maximum is 10 seconds, and the default (if you don't specify otherwise) is 10 seconds"
//! (`smithy_query(query="shape",shape="Origin")`), so the bounds below are the members' own
//! documentation. The rule is about the CONFIGURATION rather than about the call carrying one,
//! so it holds on the create and on the update alike, and the rows span both members at each
//! published bound, one step outside each bound, the furthest value outside the range, and the
//! member left out entirely — which is where the documented default is reported instead.
//!
//! RULE 2: the `Distribution` a create answers with carries `DistributionConfig` as the service
//! accepted it (`smithy_query(query="operation",operation="CreateDistribution")` — `Distribution`
//! is the result's `httpPayload` and `DistributionConfig` is required on it): every member the
//! request stated is reported with the value it stated, and every member it left out is reported
//! with the value the service supplies for it. `GetDistribution` and `GetDistributionConfig`
//! report that same configuration, so a client that diffs the echo against its intent, or
//! re-submits what it read, describes one distribution. The rows span what the rule generalises
//! over: how many origins the configuration carries, which of each origin's members it states,
//! whether it carries an origin group, and whether that group chooses its selection criteria.
//!
//! `cache_behavior_target_origin.rs` states RULE 2 over one configuration and the ORIGIN a cache
//! behaviour targets; the table here is the same rule over the class of configurations, and both
//! read answers through the one harness in `distribution_lifecycle.rs`.

use crate::connection_mode_immutable::get_distribution_config;
use crate::distribution_lifecycle::{
    create_distribution, emulator, get_distribution, list_distributions, update_distribution,
    Answer, Node, API_VERSION,
};
use smithy_server_runtime::MultiServiceRouter;

/// The AWS-managed cache policy `Managed-CachingOptimized`, named by the id CloudFront publishes
/// for it: the cache key every behaviour below attaches, so no row states the deprecated group.
const MANAGED_CACHE_POLICY: &str = "658327ea-f89d-4fab-a63d-7e88639e58f6";

/// The wire code and status every refusal of RULE 1 carries.
const INVALID_ARGUMENT: &str = "InvalidArgument";
const BAD_REQUEST: u16 = 400;

/// One origin a row of the tables below states: its id and domain name, and each member it
/// chooses to state — a member left `None` is one the request omits, which the service supplies.
#[derive(Debug, Clone)]
struct OriginRow {
    id: &'static str,
    /// `Origin$ConnectionAttempts`.
    attempts: Option<i32>,
    /// `Origin$ConnectionTimeout`.
    timeout: Option<i32>,
    /// `CustomOriginConfig$OriginReadTimeout`.
    read: Option<i32>,
    /// `CustomOriginConfig$OriginKeepaliveTimeout`.
    keepalive: Option<i32>,
    /// The one `OriginCustomHeader` this origin forwards, where it forwards any.
    header: Option<(&'static str, &'static str)>,
}

impl OriginRow {
    /// An origin stating nothing beyond what `CustomOriginConfig` requires.
    fn plain(id: &'static str) -> Self {
        Self {
            id,
            attempts: None,
            timeout: None,
            read: None,
            keepalive: None,
            header: None,
        }
    }

    /// This origin's `DomainName`, derived from its id so each row's origins differ in it too.
    fn domain(&self) -> String {
        format!("{}.origin.example.com", self.id)
    }

    /// The `Origin` element a client sends for this origin.
    fn xml(&self) -> String {
        let element = |name: &str, value: Option<i32>| match value {
            Some(value) => format!("<{name}>{value}</{name}>"),
            None => String::new(),
        };
        let headers = match self.header {
            Some((name, value)) => format!(
                "<CustomHeaders><Quantity>1</Quantity><Items><OriginCustomHeader>\
                 <HeaderName>{name}</HeaderName><HeaderValue>{value}</HeaderValue>\
                 </OriginCustomHeader></Items></CustomHeaders>"
            ),
            None => String::new(),
        };
        format!(
            "<Origin><Id>{id}</Id><DomainName>{domain}</DomainName>{headers}\
             <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
             <OriginProtocolPolicy>https-only</OriginProtocolPolicy>{read}{keepalive}\
             </CustomOriginConfig>{attempts}{timeout}</Origin>",
            id = self.id,
            domain = self.domain(),
            read = element("OriginReadTimeout", self.read),
            keepalive = element("OriginKeepaliveTimeout", self.keepalive),
            attempts = element("ConnectionAttempts", self.attempts),
            timeout = element("ConnectionTimeout", self.timeout),
        )
    }
}

/// The `DistributionConfig` document one row submits: its origins in the order the row lists
/// them, the origin group it carries (if any), and a default cache behaviour targeting the group
/// where there is one and the first origin otherwise.
fn config_xml(reference: &str, origins: &[OriginRow], group: Option<Group>) -> String {
    let items: String = origins.iter().map(OriginRow::xml).collect();
    let (target, groups) = match &group {
        None => (origins[0].id.to_string(), String::new()),
        Some(group) => (
            group.id.to_string(),
            format!(
                "<OriginGroups><Quantity>1</Quantity><Items><OriginGroup><Id>{id}</Id>\
                 <FailoverCriteria><StatusCodes><Quantity>2</Quantity><Items>\
                 <StatusCode>429</StatusCode><StatusCode>500</StatusCode>\
                 </Items></StatusCodes></FailoverCriteria>\
                 <Members><Quantity>{count}</Quantity><Items>{members}</Items></Members>\
                 {criteria}</OriginGroup></Items></OriginGroups>",
                id = group.id,
                count = group.members.len(),
                members = group
                    .members
                    .iter()
                    .map(|member| format!(
                        "<OriginGroupMember><OriginId>{member}</OriginId></OriginGroupMember>"
                    ))
                    .collect::<String>(),
                criteria = match group.selection_criteria {
                    Some(criteria) =>
                        format!("<SelectionCriteria>{criteria}</SelectionCriteria>"),
                    None => String::new(),
                },
            ),
        ),
    };
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>{count}</Quantity><Items>{items}</Items></Origins>{groups}\
         <DefaultCacheBehavior><TargetOriginId>{target}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{MANAGED_CACHE_POLICY}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>the origin members a configuration states</Comment>\
         <PriceClass>PriceClass_All</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        count = origins.len(),
    )
}

/// The origin group a row carries: its id, the origins it fails over between, and the selection
/// criteria it chooses — `None` for a group that chooses none, which the service supplies.
#[derive(Debug, Clone)]
struct Group {
    id: &'static str,
    members: Vec<&'static str>,
    selection_criteria: Option<&'static str>,
}

// ---------------------------------------------------------------------------
// RULE 1: the values an origin's connection members admit
// ---------------------------------------------------------------------------

/// WHICH connection member a row of RULE 1 varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Connection {
    Attempts,
    Timeout,
}

impl Connection {
    /// The bounds this member documents: `[1,3]` for the attempts and `[1,10]` for the timeout,
    /// read from the member's own documentation (quoted in this file's header).
    fn admitted(self) -> (i32, i32) {
        match self {
            Connection::Attempts => (1, 3),
            Connection::Timeout => (1, 10),
        }
    }

    /// The value the service supplies for this member when a request leaves it out: the default
    /// the member documents, which is the top of the range it admits.
    fn supplied(self) -> i32 {
        self.admitted().1
    }

    /// The sentence a configuration stating a value outside this member's range is refused with.
    /// A LITERAL here rather than the crate's own template, so a reworded refusal fails.
    fn refusal(self) -> String {
        match self {
            Connection::Attempts => {
                "The parameter Origin connection attempts  out of range: [1,3].".to_string()
            }
            Connection::Timeout => {
                "The parameter Origin connection timeout  out of range: [1,10].".to_string()
            }
        }
    }

    /// An origin stating `value` for THIS member and nothing for the other one.
    fn origin(self, value: i32) -> OriginRow {
        let mut origin = OriginRow::plain("primary");
        match self {
            Connection::Attempts => origin.attempts = Some(value),
            Connection::Timeout => origin.timeout = Some(value),
        }
        origin
    }

    /// What the echo reports this member as.
    fn path(self) -> &'static str {
        match self {
            Connection::Attempts => "ConnectionAttempts",
            Connection::Timeout => "ConnectionTimeout",
        }
    }
}

/// The values inside the range a member admits: each published bound, and the one between them
/// where the range has one.
fn inside(member: Connection) -> Vec<i32> {
    let (low, high) = member.admitted();
    let mut values = vec![low, high];
    if high - low > 1 {
        values.push(low + (high - low) / 2);
    }
    values
}

/// The values outside it: one step past each published bound, and the furthest value the
/// member's own width reaches.
fn outside(member: Connection) -> Vec<(String, i32)> {
    let (low, high) = member.admitted();
    vec![
        ("one short of the minimum".to_string(), low - 1),
        ("one past the maximum".to_string(), high + 1),
        ("the furthest value outside the range".to_string(), i32::MAX),
    ]
}

/// How many distributions the account holds, which is what says a refused create stored nothing.
async fn stored_count(router: &MultiServiceRouter) -> usize {
    let listed = list_distributions(router, "").await;
    listed
        .root()
        .find_text("Quantity")
        .unwrap_or_default()
        .parse()
        .unwrap_or_default()
}

/// Hold `answer` to being the refusal `member` earns, carrying nothing of a created resource.
fn assert_refused(case: &str, answer: &Answer, member: Connection) {
    assert_eq!(
        answer.status, BAD_REQUEST,
        "case {case:?}: expected HTTP {BAD_REQUEST}, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        INVALID_ARGUMENT,
        "case {case:?}: expected the error code {INVALID_ARGUMENT}, got {:?} in {}",
        answer.error_code(),
        answer.raw
    );
    let message = answer.root().find_text("Message").unwrap_or_default();
    assert_eq!(
        message,
        member.refusal(),
        "case {case:?}: expected {:?}, got {message:?}",
        member.refusal()
    );
    assert_eq!(
        answer.header("location"),
        "",
        "case {case:?}: a refused create announces no resource, got {:?}",
        answer.header("location")
    );
}

/// RULE 1 on the create: every value inside each member's range is stored and reported, every
/// value outside it is refused against that member with nothing stored, and the member left out
/// is reported as the default it documents.
#[tokio::test]
async fn an_origin_connection_member_outside_its_range_is_refused_on_the_create() {
    let router = emulator();
    let mut expected_stored = 0;

    for member in [Connection::Attempts, Connection::Timeout] {
        let path = member.path();

        for value in inside(member) {
            let case = format!("{path} at {value}, inside the range it admits");
            let reference = format!("connection-{path}-{value}");
            let origins = vec![member.origin(value)];
            let answer = create_distribution(&router, &config_xml(&reference, &origins, None)).await;
            assert_eq!(
                answer.status, 201,
                "case {case:?}: expected the configuration to be stored, got {} with {}",
                answer.status, answer.raw
            );
            expected_stored += 1;
            let id = answer.root().text_at("Id").unwrap_or_default().to_string();
            let read = get_distribution(&router, &id).await;
            let reported = read.root().find_text(path).unwrap_or_default();
            assert_eq!(
                reported,
                value.to_string(),
                "case {case:?}: expected the stored configuration to carry {value}, got \
                 {reported:?} in {}",
                read.raw
            );
        }

        for (why, value) in outside(member) {
            let case = format!("{path} at {why} ({value})");
            let reference = format!("connection-{path}-{value}");
            let origins = vec![member.origin(value)];
            let answer = create_distribution(&router, &config_xml(&reference, &origins, None)).await;
            assert_refused(&case, &answer, member);
            let count = stored_count(&router).await;
            assert_eq!(
                count, expected_stored,
                "case {case:?}: expected the refused create to store nothing, so the account \
                 holds {expected_stored} distributions, got {count}"
            );
        }

        // The member left out entirely: the service supplies the default it documents.
        let reference = format!("connection-{path}-absent");
        let origins = vec![OriginRow::plain("primary")];
        let answer = create_distribution(&router, &config_xml(&reference, &origins, None)).await;
        assert_eq!(
            answer.status, 201,
            "case {path} absent: expected the configuration to be stored, got {} with {}",
            answer.status, answer.raw
        );
        expected_stored += 1;
        let reported = answer.root().find_text(path).unwrap_or_default();
        assert_eq!(
            reported,
            member.supplied().to_string(),
            "case {path} absent: expected the service to supply {}, got {reported:?} in {}",
            member.supplied(),
            answer.raw
        );
    }
}

/// RULE 1 on the update: the same rule against a stored distribution — a refused update leaves
/// the configuration and its version exactly as they were.
#[tokio::test]
async fn an_origin_connection_member_outside_its_range_is_refused_on_the_update() {
    let router = emulator();
    let reference = "connection-update-subject";
    let origins = vec![OriginRow::plain("primary")];
    let created = create_distribution(&router, &config_xml(reference, &origins, None)).await;
    assert_eq!(
        created.status, 201,
        "the subject distribution must be created, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    let mut etag = created.header("etag").to_string();

    for member in [Connection::Attempts, Connection::Timeout] {
        let path = member.path();
        for (why, value) in outside(member) {
            let case = format!("{path} at {why} ({value}) on the update");
            let origins = vec![member.origin(value)];
            let answer = update_distribution(
                &router,
                &id,
                &config_xml(reference, &origins, None),
                Some(&etag),
            )
            .await;
            assert_refused(&case, &answer, member);
            let read = get_distribution(&router, &id).await;
            assert_eq!(
                read.header("etag"),
                etag,
                "case {case:?}: expected the refused update to leave the version at {etag:?}, \
                 got {:?}",
                read.header("etag")
            );
        }

        // A value inside the range IS written, under the version the refusals left standing.
        let (_, high) = member.admitted();
        let origins = vec![member.origin(high)];
        let accepted = update_distribution(
            &router,
            &id,
            &config_xml(reference, &origins, None),
            Some(&etag),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {path} at {high} on the update: expected HTTP 200, got {} with {}",
            accepted.status, accepted.raw
        );
        etag = accepted.header("etag").to_string();
    }
}

// ---------------------------------------------------------------------------
// RULE 2: the configuration a create reports back
// ---------------------------------------------------------------------------

/// One row of RULE 2: the origins a configuration states, and the origin group it carries.
struct EchoRow {
    case: &'static str,
    origins: Vec<OriginRow>,
    group: Option<Group>,
}

/// Every row RULE 2 is asserted over.
fn echo_rows() -> Vec<EchoRow> {
    vec![
        EchoRow {
            case: "one origin stating nothing the service can supply",
            origins: vec![OriginRow::plain("primary")],
            group: None,
        },
        EchoRow {
            case: "one origin stating every member of its own",
            origins: vec![OriginRow {
                id: "primary",
                attempts: Some(2),
                timeout: Some(5),
                read: Some(45),
                keepalive: Some(10),
                header: Some(("X-Probe-Origin", "primary")),
            }],
            group: None,
        },
        EchoRow {
            case: "two origins, the first stating every member and the second none, over a group \
                   that states no selection criteria",
            origins: vec![
                OriginRow {
                    id: "primary",
                    attempts: Some(2),
                    timeout: Some(5),
                    read: Some(45),
                    keepalive: Some(10),
                    header: Some(("X-Probe-Origin", "primary")),
                },
                OriginRow::plain("secondary"),
            ],
            group: Some(Group {
                id: "origin-group-1",
                members: vec!["primary", "secondary"],
                selection_criteria: None,
            }),
        },
        EchoRow {
            case: "the same two origins stated in the other order, over a group that chooses its \
                   selection criteria",
            origins: vec![
                OriginRow::plain("secondary"),
                OriginRow {
                    id: "primary",
                    attempts: Some(1),
                    timeout: Some(1),
                    read: Some(120),
                    keepalive: Some(1),
                    header: Some(("X-Probe-Origin", "primary")),
                },
            ],
            group: Some(Group {
                id: "origin-group-1",
                members: vec!["primary", "secondary"],
                // `OriginGroupSelectionCriteria` admits `default` and `media-quality-based`
                // (`smithy_query(query="shape",shape="OriginGroupSelectionCriteria")`).
                selection_criteria: Some("media-quality-based"),
            }),
        },
        EchoRow {
            case: "three origins, each stating a different subset of its members",
            origins: vec![
                OriginRow {
                    id: "alpha",
                    attempts: Some(3),
                    timeout: None,
                    read: Some(1),
                    keepalive: None,
                    header: None,
                },
                OriginRow {
                    id: "beta",
                    attempts: None,
                    timeout: Some(10),
                    read: None,
                    keepalive: Some(60),
                    header: Some(("X-Probe-Origin", "beta")),
                },
                OriginRow::plain("gamma"),
            ],
            group: Some(Group {
                id: "origin-group-1",
                members: vec!["beta", "gamma"],
                selection_criteria: Some("default"),
            }),
        },
    ]
}

/// The `Origin` elements of a configuration element, in the order it carries them.
fn echoed_origins(config: &Node) -> Vec<&Node> {
    config
        .at("Origins/Items")
        .map(|items| items.children_named("Origin"))
        .unwrap_or_default()
}

/// Hold one projection of the accepted configuration to RULE 2: every member the row stated is
/// reported with the value it stated, and every member it left out with the value the service
/// supplies.
fn assert_echo(context: &str, row: &EchoRow, config: &Node, raw: &str) {
    let count = row.origins.len().to_string();
    let reported = config.text_at("Origins/Quantity").unwrap_or_default();
    assert_eq!(
        reported, count,
        "case {context}: expected Origins/Quantity {count}, got {reported:?} in {raw}"
    );

    let origins = echoed_origins(config);
    let ids: Vec<&str> = origins
        .iter()
        .map(|origin| origin.text_at("Id").unwrap_or_default())
        .collect();
    let stated: Vec<&str> = row.origins.iter().map(|origin| origin.id).collect();
    assert_eq!(
        ids, stated,
        "case {context}: expected the origins {stated:?}, got {ids:?} in {raw}"
    );

    for (echoed, stated) in origins.iter().zip(&row.origins) {
        let id = stated.id;
        // `(the path, the value the request stated, the value the service supplies)` — the
        // documented defaults: the connection attempts and timeout, the response and keep-alive
        // timeouts, the SSL protocols, the empty origin path and access control, the origin
        // shield that is off and the empty custom header list.
        let members: Vec<(&str, Option<String>, &str)> = vec![
            ("ConnectionAttempts", stated.attempts.map(|v| v.to_string()), "3"),
            ("ConnectionTimeout", stated.timeout.map(|v| v.to_string()), "10"),
            (
                "CustomOriginConfig/OriginReadTimeout",
                stated.read.map(|v| v.to_string()),
                "30",
            ),
            (
                "CustomOriginConfig/OriginKeepaliveTimeout",
                stated.keepalive.map(|v| v.to_string()),
                "5",
            ),
            ("DomainName", Some(stated.domain()), ""),
            ("OriginPath", None, ""),
            ("OriginAccessControlId", None, ""),
            ("OriginShield/Enabled", None, "false"),
            ("CustomOriginConfig/OriginProtocolPolicy", Some("https-only".to_string()), ""),
            ("CustomOriginConfig/OriginSslProtocols/Quantity", None, "3"),
            (
                "CustomHeaders/Quantity",
                stated.header.map(|_| "1".to_string()),
                "0",
            ),
        ];
        for (path, submitted, supplied) in members {
            let expected = submitted.unwrap_or_else(|| supplied.to_string());
            let reported = echoed.text_at(path).unwrap_or_default();
            assert_eq!(
                reported, expected,
                "case {context}: expected the origin {id} to report {path} as {expected:?}, got \
                 {reported:?} in {raw}"
            );
        }
        match stated.header {
            Some((name, value)) => {
                let header = echoed
                    .at("CustomHeaders/Items/OriginCustomHeader")
                    .unwrap_or_else(|| {
                        panic!("case {context}: the origin {id} reports no custom header in {raw}")
                    });
                for (path, expected) in [("HeaderName", name), ("HeaderValue", value)] {
                    let reported = header.text_at(path).unwrap_or_default();
                    assert_eq!(
                        reported, expected,
                        "case {context}: expected the origin {id} custom header {path} \
                         {expected:?}, got {reported:?} in {raw}"
                    );
                }
            }
            None => assert!(
                echoed.at("CustomHeaders/Items").is_none(),
                "case {context}: expected the origin {id} to report the empty custom header \
                 list, got {raw}"
            ),
        }
    }

    // The origin group, with the selection criteria the row chose or the one the service
    // supplies for a group that chooses none.
    let groups = config.text_at("OriginGroups/Quantity").unwrap_or_default();
    match &row.group {
        None => assert_eq!(
            groups, "0",
            "case {context}: expected the empty origin group wrapper, got {groups:?} in {raw}"
        ),
        Some(group) => {
            assert_eq!(
                groups, "1",
                "case {context}: expected OriginGroups/Quantity 1, got {groups:?} in {raw}"
            );
            let echoed = config
                .at("OriginGroups/Items/OriginGroup")
                .unwrap_or_else(|| panic!("case {context}: no origin group reported in {raw}"));
            for (path, expected) in [
                ("Id", group.id.to_string()),
                ("Members/Quantity", group.members.len().to_string()),
                (
                    "SelectionCriteria",
                    group.selection_criteria.unwrap_or("default").to_string(),
                ),
                ("FailoverCriteria/StatusCodes/Quantity", "2".to_string()),
            ] {
                let reported = echoed.text_at(path).unwrap_or_default();
                assert_eq!(
                    reported, expected,
                    "case {context}: expected the origin group to report {path} as {expected:?}, \
                     got {reported:?} in {raw}"
                );
            }
            let members: Vec<&str> = echoed
                .at("Members/Items")
                .map(|items| {
                    items
                        .children_named("OriginGroupMember")
                        .iter()
                        .map(|member| member.text_at("OriginId").unwrap_or_default())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                members, group.members,
                "case {context}: expected the group members {:?}, got {members:?} in {raw}",
                group.members
            );
        }
    }

    // And the members of the configuration as a whole the request stated, beside the ones the
    // service supplies for the rest.
    for (path, expected) in [
        ("Comment", "the origin members a configuration states"),
        ("Enabled", "true"),
        ("PriceClass", "PriceClass_All"),
        ("DefaultCacheBehavior/CachePolicyId", MANAGED_CACHE_POLICY),
        ("Aliases/Quantity", "0"),
        ("DefaultRootObject", ""),
        ("CacheBehaviors/Quantity", "0"),
        ("CustomErrorResponses/Quantity", "0"),
        ("WebACLId", ""),
        ("HttpVersion", "http2"),
        ("IsIPV6Enabled", "true"),
        ("Staging", "false"),
        ("Restrictions/GeoRestriction/RestrictionType", "none"),
        ("Logging/Enabled", "false"),
    ] {
        let reported = config.text_at(path).unwrap_or_default();
        assert_eq!(
            reported, expected,
            "case {context}: expected {path} to be {expected:?}, got {reported:?} in {raw}"
        );
    }
}

/// RULE 2: the create's echo is the submitted configuration with the service's own members
/// filled in, and both reads report that same configuration.
#[tokio::test]
async fn the_create_reports_the_configuration_it_accepted() {
    let router = emulator();

    for (index, row) in echo_rows().into_iter().enumerate() {
        let case = row.case;
        let reference = format!("echoed-config-{index}");
        let created =
            create_distribution(&router, &config_xml(&reference, &row.origins, row.group.clone()))
                .await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected the configuration to be stored, got {} with {}",
            created.status, created.raw
        );
        let id = created.root().text_at("Id").unwrap_or_default().to_string();
        let config = created
            .root()
            .at("DistributionConfig")
            .unwrap_or_else(|| {
                panic!("case {case}: the created distribution reports no configuration")
            })
            .clone();
        assert_echo("CreateDistribution", &row, &config, &created.raw);

        let read = get_distribution(&router, &id).await;
        let read_config = read
            .root()
            .at("DistributionConfig")
            .unwrap_or_else(|| panic!("case {case}: the read distribution reports no configuration"))
            .clone();
        assert_echo("GetDistribution", &row, &read_config, &read.raw);

        let read_only = get_distribution_config(&router, &id).await;
        assert_echo("GetDistributionConfig", &row, read_only.root(), &read_only.raw);
    }
}
