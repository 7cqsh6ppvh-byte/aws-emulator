// SPDX-License-Identifier: CC0-1.0

//! The ORIGIN a cache behaviour targets, end to end over HTTP.
//!
//! RULE 1: `CacheBehavior$TargetOriginId` (and `DefaultCacheBehavior$TargetOriginId`) is "the
//! value of the `ID` field of the origin that you want CloudFront to route requests to"
//! (`smithy_query(query="shape",shape="CacheBehavior")`), so it resolves against the `Origins`
//! and the `OriginGroups` of the SAME configuration. A behaviour whose target resolves to
//! neither describes no route at all, and the configuration is refused with `NoSuchOrigin`,
//! which the model declares with `errorKind` client and `httpError` 404
//! (`smithy_query(query="shape",shape="NoSuchOrigin")`). That reference is resolved BEFORE the
//! cache key the behaviour caches under is demanded of it: of a behaviour that both targets an
//! absent origin and states no cache key, the service answers the unresolvable reference —
//! never the deprecated `MinTTL` the behaviour would have had to state had its route existed.
//!
//! RULE 2: the `Distribution` a create answers with carries `DistributionConfig` as the service
//! accepted it (`smithy_query(query="operation",operation="CreateDistribution")` — `Distribution`
//! is the `httpPayload` of the result, and `DistributionConfig` is required on it): every member
//! the request stated is reflected with the value it stated, every member it left out is
//! reflected with the value the service supplies, and the ORDER of each list the request stated
//! is the order it stated. `GetDistribution` and `GetDistributionConfig` report that same
//! configuration, so all three agree about what the distribution runs under.
//!
//! The rows of RULE 1 span what it generalises over: the default behaviour and an ordered one,
//! a target that names an origin, one that names an origin GROUP, and one that names neither —
//! each with a cache policy attached and with no cache key at all, which is what pins the
//! order of the two refusals. RULE 2 is asserted over a configuration carrying two custom
//! origins stated in an order their ids do not sort in, one of them naming a custom header and
//! each naming its own connection settings, plus an origin group the default behaviour targets.

use crate::connection_mode_immutable::get_distribution_config;
use crate::distribution_lifecycle::{
    create_distribution, emulator, get_distribution, Node, API_VERSION,
};

/// The AWS-managed cache policy `Managed-CachingOptimized`, named by the id CloudFront
/// publishes for it: the cache key a behaviour states INSTEAD of the deprecated group.
const MANAGED_CACHE_POLICY: &str = "<CachePolicyId>658327ea-f89d-4fab-a63d-7e88639e58f6</CachePolicyId>";

/// The sentence CloudFront refuses a behaviour whose target resolves to nothing with: it states
/// the condition over both of the lists a target is resolved against and carries nothing of the
/// request.
const NO_SUCH_ORIGIN: &str =
    "One or more of your cache behavior target origins or origin groups do not exist.";

/// The sentence CloudFront refuses a behaviour that attaches no cache policy and states no
/// deprecated cache key with: the minimum is the member it names first.
const MIN_TTL_REQUIRED: &str = "The parameter MinTTL is required.";

/// One row of RULE 1: what the default and the ordered cache behaviour target, what cache key
/// each states, and the answer the configuration earns.
struct Row {
    case: &'static str,
    /// `DefaultCacheBehavior$TargetOriginId`.
    default_target: &'static str,
    /// `CacheBehavior$TargetOriginId` of the one ordered behaviour, where the row carries one.
    ordered_target: Option<&'static str>,
    /// The cache-key members both behaviours state.
    cache_key: &'static str,
    /// `(status, error code, message)` the configuration is refused with, or `None` where it is
    /// stored.
    refusal: Option<(u16, &'static str, &'static str)>,
}

/// Every row RULE 1 is asserted over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the default behaviour targeting an origin, under a cache policy",
            default_target: "primary",
            ordered_target: None,
            cache_key: MANAGED_CACHE_POLICY,
            refusal: None,
        },
        Row {
            case: "the default behaviour targeting the origin group, under a cache policy",
            default_target: "failover",
            ordered_target: None,
            cache_key: MANAGED_CACHE_POLICY,
            refusal: None,
        },
        Row {
            case: "an ordered behaviour targeting the second origin",
            default_target: "primary",
            ordered_target: Some("secondary"),
            cache_key: MANAGED_CACHE_POLICY,
            refusal: None,
        },
        Row {
            // The reference is resolved whatever cache key the behaviour states.
            case: "the default behaviour targeting nothing, under a cache policy",
            default_target: "absent",
            ordered_target: None,
            cache_key: MANAGED_CACHE_POLICY,
            refusal: Some((404, "NoSuchOrigin", NO_SUCH_ORIGIN)),
        },
        Row {
            // Both faults at once: the reference is what the service answers.
            case: "the default behaviour targeting nothing and stating no cache key",
            default_target: "absent",
            ordered_target: None,
            cache_key: "",
            refusal: Some((404, "NoSuchOrigin", NO_SUCH_ORIGIN)),
        },
        Row {
            case: "an ordered behaviour targeting nothing and stating no cache key",
            default_target: "primary",
            ordered_target: Some("absent"),
            cache_key: "",
            refusal: Some((404, "NoSuchOrigin", NO_SUCH_ORIGIN)),
        },
        Row {
            // The control: with every target resolvable, the cache key IS what is demanded.
            case: "every behaviour targeting an origin and stating no cache key",
            default_target: "primary",
            ordered_target: Some("secondary"),
            cache_key: "",
            refusal: Some((400, "InvalidArgument", MIN_TTL_REQUIRED)),
        },
        Row {
            case: "the default behaviour targeting a group that is not there",
            default_target: "no-such-group",
            ordered_target: None,
            cache_key: "",
            refusal: Some((404, "NoSuchOrigin", NO_SUCH_ORIGIN)),
        },
    ]
}

/// The two custom origins and the one origin group every row of RULE 1 carries.
fn origins_and_group() -> String {
    "<Origins><Quantity>2</Quantity><Items>\
     <Origin><Id>primary</Id><DomainName>primary.example.com</DomainName>\
     <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
     <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig></Origin>\
     <Origin><Id>secondary</Id><DomainName>secondary.example.com</DomainName>\
     <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
     <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig></Origin>\
     </Items></Origins>\
     <OriginGroups><Quantity>1</Quantity><Items><OriginGroup><Id>failover</Id>\
     <FailoverCriteria><StatusCodes><Quantity>1</Quantity><Items>\
     <StatusCode>500</StatusCode></Items></StatusCodes></FailoverCriteria>\
     <Members><Quantity>2</Quantity><Items>\
     <OriginGroupMember><OriginId>primary</OriginId></OriginGroupMember>\
     <OriginGroupMember><OriginId>secondary</OriginId></OriginGroupMember>\
     </Items></Members></OriginGroup></Items></OriginGroups>"
        .to_string()
}

/// The `DistributionConfig` document one row of RULE 1 submits.
fn row_xml(reference: &str, row: &Row) -> String {
    let ordered = match row.ordered_target {
        None => String::new(),
        Some(target) => format!(
            "<CacheBehaviors><Quantity>1</Quantity><Items><CacheBehavior>\
             <PathPattern>/assets/*</PathPattern><TargetOriginId>{target}</TargetOriginId>\
             <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{}\
             </CacheBehavior></Items></CacheBehaviors>",
            row.cache_key
        ),
    };
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>{origins}\
         <DefaultCacheBehavior><TargetOriginId>{target}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{key}\
         </DefaultCacheBehavior>{ordered}\
         <Comment>target origin resolution</Comment>\
         <PriceClass>PriceClass_All</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        origins = origins_and_group(),
        target = row.default_target,
        key = row.cache_key,
    )
}

/// Every row of RULE 1: a configuration whose every target resolves is stored, and one whose
/// target resolves to nothing is refused by that reference — before any complaint about the
/// cache key the behaviour states.
#[tokio::test]
async fn a_cache_behaviour_resolves_its_target_before_its_cache_key() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let reference = format!("target-origin-{index}");
        let answer = create_distribution(&router, &row_xml(&reference, &row)).await;
        match row.refusal {
            None => assert_eq!(
                answer.status, 201,
                "case {case}: expected the configuration to be stored, got {} with {}",
                answer.status, answer.raw
            ),
            Some((status, code, message)) => {
                assert_eq!(
                    answer.status, status,
                    "case {case}: expected HTTP {status}, got {} with {}",
                    answer.status, answer.raw
                );
                assert_eq!(
                    answer.error_code(),
                    code,
                    "case {case}: expected the error code {code:?}, got {:?} in {}",
                    answer.error_code(),
                    answer.raw
                );
                let answered = answer.root().find_text("Message").unwrap_or_default();
                assert_eq!(
                    answered, message,
                    "case {case}: expected {message:?}, got {answered:?}"
                );
                assert_eq!(
                    answer.header("location"),
                    "",
                    "case {case}: a refused create announces no resource, got {:?}",
                    answer.header("location")
                );
            }
        }
    }
}

/// The configuration RULE 2 is asserted over: two custom origins in an order their ids do not
/// sort in, the first of them naming a custom header and each naming its own connection
/// settings, and an origin group the default behaviour targets.
fn echoed_config_xml(reference: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>2</Quantity><Items>\
         <Origin><Id>secondary</Id><DomainName>secondary.example.com</DomainName>\
         <CustomHeaders><Quantity>1</Quantity><Items><OriginCustomHeader>\
         <HeaderName>X-Probe-Origin</HeaderName><HeaderValue>secondary</HeaderValue>\
         </OriginCustomHeader></Items></CustomHeaders>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
         <OriginReadTimeout>120</OriginReadTimeout>\
         <OriginKeepaliveTimeout>120</OriginKeepaliveTimeout></CustomOriginConfig>\
         <ConnectionAttempts>2</ConnectionAttempts><ConnectionTimeout>5</ConnectionTimeout>\
         </Origin>\
         <Origin><Id>primary</Id><DomainName>primary.example.com</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin>\
         </Items></Origins>\
         <OriginGroups><Quantity>1</Quantity><Items><OriginGroup><Id>group</Id>\
         <FailoverCriteria><StatusCodes><Quantity>2</Quantity><Items>\
         <StatusCode>429</StatusCode><StatusCode>500</StatusCode>\
         </Items></StatusCodes></FailoverCriteria>\
         <Members><Quantity>2</Quantity><Items>\
         <OriginGroupMember><OriginId>primary</OriginId></OriginGroupMember>\
         <OriginGroupMember><OriginId>secondary</OriginId></OriginGroupMember>\
         </Items></Members></OriginGroup></Items></OriginGroups>\
         <DefaultCacheBehavior><TargetOriginId>group</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{MANAGED_CACHE_POLICY}\
         </DefaultCacheBehavior>\
         <Comment>the accepted configuration</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// One member a projection of the accepted configuration has to carry: the path to it, and the
/// value it carries — `None` where the member must be absent.
fn expected_members() -> Vec<(&'static str, &'static str)> {
    vec![
        // The members the request stated, with the values it stated — the origins in the order
        // it stated them, which their ids do not sort in.
        ("Origins/Quantity", "2"),
        ("Comment", "the accepted configuration"),
        ("Enabled", "true"),
        ("OriginGroups/Quantity", "1"),
        ("OriginGroups/Items/OriginGroup/Id", "group"),
        (
            "OriginGroups/Items/OriginGroup/FailoverCriteria/StatusCodes/Quantity",
            "2",
        ),
        ("OriginGroups/Items/OriginGroup/Members/Quantity", "2"),
        ("DefaultCacheBehavior/TargetOriginId", "group"),
        ("DefaultCacheBehavior/ViewerProtocolPolicy", "allow-all"),
        (
            "DefaultCacheBehavior/CachePolicyId",
            "658327ea-f89d-4fab-a63d-7e88639e58f6",
        ),
        // And the members it left out, with the values the service supplies.
        ("Aliases/Quantity", "0"),
        ("DefaultRootObject", ""),
        ("OriginGroups/Items/OriginGroup/SelectionCriteria", "default"),
        ("CacheBehaviors/Quantity", "0"),
        ("CustomErrorResponses/Quantity", "0"),
        ("Logging/Enabled", "false"),
        ("Logging/IncludeCookies", "false"),
        ("Logging/Bucket", ""),
        ("Logging/Prefix", ""),
        ("PriceClass", "PriceClass_All"),
        ("Restrictions/GeoRestriction/RestrictionType", "none"),
        ("WebACLId", ""),
        ("HttpVersion", "http2"),
        ("IsIPV6Enabled", "true"),
        ("ContinuousDeploymentPolicyId", ""),
        ("Staging", "false"),
        ("DefaultCacheBehavior/TrustedSigners/Quantity", "0"),
        ("DefaultCacheBehavior/TrustedKeyGroups/Quantity", "0"),
        ("DefaultCacheBehavior/AllowedMethods/Quantity", "2"),
        ("DefaultCacheBehavior/SmoothStreaming", "false"),
        ("DefaultCacheBehavior/Compress", "false"),
        ("DefaultCacheBehavior/FieldLevelEncryptionId", ""),
        ("DefaultCacheBehavior/GrpcConfig/Enabled", "false"),
    ]
}

/// The `Origin` elements of a configuration element, in the order it carries them.
fn echoed_origins(config: &Node) -> Vec<&Node> {
    config
        .at("Origins/Items")
        .map(|items| items.children_named("Origin"))
        .unwrap_or_default()
}

/// Hold one projection of the accepted configuration to RULE 2.
fn assert_echo(context: &str, config: &Node, raw: &str) {
    for (path, value) in expected_members() {
        let reported = config.text_at(path);
        assert_eq!(
            reported,
            Some(value),
            "case {context}: expected {path} to be {value:?}, got {reported:?} in {raw}"
        );
    }

    // The origins, in the order the request stated them, each with the members it stated and
    // the members the service supplies for the ones it left out.
    let origins = echoed_origins(config);
    let ids: Vec<&str> = origins.iter().map(|origin| origin.text_at("Id").unwrap_or_default()).collect();
    assert_eq!(
        ids,
        vec!["secondary", "primary"],
        "case {context}: expected the origins in the order the request stated them, got {ids:?} \
         in {raw}"
    );

    // `(the path, what the first origin carries, what the second carries)`: the first origin
    // stated every member, the second stated none of them and takes the documented default of
    // each — the connection settings, the response and keep-alive timeouts, the SSL protocols,
    // the empty path, the empty access control, the origin shield that is off, and the empty
    // custom header list.
    let per_origin: Vec<(&str, &str, &str)> = vec![
        ("OriginPath", "", ""),
        ("CustomHeaders/Quantity", "1", "0"),
        (
            "CustomHeaders/Items/OriginCustomHeader/HeaderName",
            "X-Probe-Origin",
            "",
        ),
        ("ConnectionAttempts", "2", "3"),
        ("ConnectionTimeout", "5", "10"),
        ("CustomOriginConfig/OriginReadTimeout", "120", "30"),
        ("CustomOriginConfig/OriginKeepaliveTimeout", "120", "5"),
        ("CustomOriginConfig/OriginSslProtocols/Quantity", "3", "3"),
        ("OriginShield/Enabled", "false", "false"),
        ("OriginAccessControlId", "", ""),
    ];
    for (path, first, second) in per_origin {
        for (origin, expected) in origins.iter().zip([first, second]) {
            let id = origin.text_at("Id").unwrap_or_default();
            let reported = origin.text_at(path).unwrap_or_default();
            if expected.is_empty() && path.ends_with("HeaderName") {
                // The origin that named no custom header carries the empty list, which has no
                // entry to report a name for.
                assert!(
                    origin.at("CustomHeaders/Items").is_none(),
                    "case {context}: expected the origin {id} to carry an empty custom header \
                     list, got {raw}"
                );
                continue;
            }
            assert_eq!(
                reported, expected,
                "case {context}: expected the origin {id} to carry {path} as {expected:?}, got \
                 {reported:?} in {raw}"
            );
        }
    }
}

/// RULE 2: the create's echo is the submitted configuration with the service's own members
/// filled in, and both reads report that same configuration.
#[tokio::test]
async fn the_create_echoes_the_accepted_configuration_and_both_reads_agree() {
    let router = emulator();

    let created = create_distribution(&router, &echoed_config_xml("accepted-config")).await;
    assert_eq!(
        created.status, 201,
        "expected the configuration to be stored, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();

    let config = created
        .root()
        .at("DistributionConfig")
        .expect("the created distribution reports its configuration")
        .clone();
    assert_echo("CreateDistribution", &config, &created.raw);

    let read = get_distribution(&router, &id).await;
    let read_config = read
        .root()
        .at("DistributionConfig")
        .expect("the read distribution reports its configuration")
        .clone();
    assert_echo("GetDistribution", &read_config, &read.raw);

    let read_only_config = get_distribution_config(&router, &id).await;
    assert_echo(
        "GetDistributionConfig",
        read_only_config.root(),
        &read_only_config.raw,
    );
}

/// The three projections report the SAME configuration, member for member — which is what
/// makes a read-modify-write round trip through any of them describe one distribution.
#[tokio::test]
async fn every_projection_of_the_stored_configuration_agrees() {
    let router = emulator();

    let created = create_distribution(&router, &echoed_config_xml("agreeing-projections")).await;
    assert_eq!(
        created.status, 201,
        "expected the configuration to be stored, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();

    let from_create = rendered(created.root().at("DistributionConfig"));
    let read = get_distribution(&router, &id).await;
    let from_read = rendered(read.root().at("DistributionConfig"));
    let read_only = get_distribution_config(&router, &id).await;
    let from_read_only = rendered(Some(read_only.root()));

    assert_eq!(
        from_create, from_read,
        "expected the create's echo and the read to report one configuration, got {from_create} \
         and {from_read}"
    );
    assert_eq!(
        from_read, from_read_only,
        "expected both reads to report one configuration, got {from_read} and {from_read_only}"
    );
}

/// One configuration element as a comparable rendering: every element of it, in document
/// order, with the text it carries.
fn rendered(config: Option<&Node>) -> String {
    fn walk(node: &Node, path: &str, out: &mut String) {
        let here = format!("{path}/{}", node.name());
        out.push_str(&format!("{here}={};", node.text()));
        for child in &node.children {
            walk(child, &here, out);
        }
    }
    let mut out = String::new();
    if let Some(node) = config {
        for child in &node.children {
            walk(child, "", &mut out);
        }
    }
    out
}
