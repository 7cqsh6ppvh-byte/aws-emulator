// SPDX-License-Identifier: CC0-1.0

//! The CACHE KEY a distribution's cache behaviours are admitted under, and the members the
//! service supplies on an origin GROUP, end to end over HTTP.
//!
//! RULE 1: a cache behaviour caches under ONE of two cache keys — "a `DefaultCacheBehavior`
//! must include either a `CachePolicyId` or `ForwardedValues`"
//! (`smithy_query(query="shape",shape="DefaultCacheBehavior")`) — so a behaviour that attaches
//! no cache policy caches under the deprecated group and states both members of it the service
//! supplies nothing for: the deprecated `MinTTL` and the `ForwardedValues` cache key itself. A
//! configuration carrying a behaviour that states neither describes no cache key the service
//! could run it under: every call that writes a whole `DistributionConfig` refuses it with
//! HTTP 400 `InvalidArgument` naming the member that is absent, and stores nothing. The rule
//! holds for the default cache behaviour and for every ordered one, on each of the three write
//! paths.
//!
//! RULE 2: `OriginGroup$SelectionCriteria` is "the selection criteria for the origin group",
//! one of the two values the `OriginGroupSelectionCriteria` enum admits
//! (`smithy_query(query="shape",shape="OriginGroupSelectionCriteria")` -> `default`,
//! `media-quality-based`). A group that states none is selected under plain failover — the
//! `default` criteria — and the configuration the service stores reports it, so the create's
//! echo and both reads carry the member whether or not the request named it.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    call, create_distribution, emulator, get_distribution, update_distribution, Answer, Node,
    API_VERSION,
};

/// The AWS-managed cache policy `Managed-CachingOptimized`, named by the id CloudFront
/// publishes for it: the cache key a behaviour states INSTEAD of the deprecated group.
const MANAGED_CACHE_POLICY: &str =
    "<CachePolicyId>658327ea-f89d-4fab-a63d-7e88639e58f6</CachePolicyId>";

/// The deprecated `ForwardedValues` group, with no TTL of its own.
const FORWARDED_VALUES: &str = "<ForwardedValues><QueryString>false</QueryString>\
     <Cookies><Forward>none</Forward></Cookies></ForwardedValues>";

/// The deprecated minimum the group above travels with.
const MIN_TTL: &str = "<MinTTL>0</MinTTL>";

/// The sentence CloudFront refuses a behaviour that states no cache key at all with: the
/// minimum is the member it names first.
const MIN_TTL_REQUIRED: &str = "The parameter MinTTL is required.";

/// The sentence it refuses a behaviour that states the minimum and no cache key with.
const FORWARDED_VALUES_REQUIRED: &str = "The parameter ForwardedValues is required.";

/// One row: what the default cache behaviour and the one ordered cache behaviour state after
/// `ViewerProtocolPolicy`, and the refusal the configuration earns — `None` where it is
/// stored.
struct Row {
    case: &'static str,
    /// The cache-key members the DEFAULT cache behaviour states.
    default_key: &'static str,
    /// The cache-key members the ORDERED cache behaviour states.
    ordered_key: &'static str,
    /// The `<Message>` the refusal carries, where the configuration is refused.
    refusal: Option<&'static str>,
}

/// Every shape of cache key the rule has to hold for: a cache policy, the deprecated group
/// with its minimum, the minimum without the group, the group without the minimum, and nothing
/// at all — each stated on the default behaviour and on an ordered one, so neither position is
/// admitted under a rule the other is not.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row {
            case: "a cache policy on both behaviours",
            default_key: MANAGED_CACHE_POLICY,
            ordered_key: MANAGED_CACHE_POLICY,
            refusal: None,
        },
        Row {
            case: "the deprecated group with its minimum on both behaviours",
            default_key: "<ForwardedValues><QueryString>false</QueryString>\
                          <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
                          <MinTTL>0</MinTTL>",
            ordered_key: "<ForwardedValues><QueryString>true</QueryString>\
                          <Cookies><Forward>all</Forward></Cookies></ForwardedValues>\
                          <MinTTL>60</MinTTL><DefaultTTL>120</DefaultTTL>",
            refusal: None,
        },
        Row {
            case: "the deprecated minimum alone on the default behaviour",
            default_key: MIN_TTL,
            ordered_key: MANAGED_CACHE_POLICY,
            refusal: Some(FORWARDED_VALUES_REQUIRED),
        },
        Row {
            case: "the deprecated minimum alone on the ordered behaviour",
            default_key: MANAGED_CACHE_POLICY,
            ordered_key: "<MinTTL>3600</MinTTL>",
            refusal: Some(FORWARDED_VALUES_REQUIRED),
        },
        Row {
            case: "a cache policy on one behaviour and the deprecated group on the other",
            default_key: MANAGED_CACHE_POLICY,
            ordered_key: "<ForwardedValues><QueryString>false</QueryString>\
                          <Cookies><Forward>none</Forward></Cookies></ForwardedValues>\
                          <MinTTL>0</MinTTL>",
            refusal: None,
        },
        Row {
            case: "the deprecated group without its minimum on the default behaviour",
            default_key: FORWARDED_VALUES,
            ordered_key: MANAGED_CACHE_POLICY,
            refusal: Some(MIN_TTL_REQUIRED),
        },
        Row {
            case: "the deprecated group without its minimum on the ordered behaviour",
            default_key: MANAGED_CACHE_POLICY,
            ordered_key: FORWARDED_VALUES,
            refusal: Some(MIN_TTL_REQUIRED),
        },
        Row {
            case: "no cache key at all on the default behaviour",
            default_key: "",
            ordered_key: MANAGED_CACHE_POLICY,
            refusal: Some(MIN_TTL_REQUIRED),
        },
        Row {
            case: "no cache key at all on the ordered behaviour",
            default_key: MANAGED_CACHE_POLICY,
            ordered_key: "",
            refusal: Some(MIN_TTL_REQUIRED),
        },
        Row {
            case: "no cache key at all on either behaviour",
            default_key: "",
            ordered_key: "",
            refusal: Some(MIN_TTL_REQUIRED),
        },
    ];
    // An EMPTY cache policy element attaches no policy — the value a configuration carries for
    // a policy it does not attach — so such a behaviour is held to the deprecated group too.
    rows.push(Row {
        case: "an empty cache policy element on the default behaviour",
        default_key: "<CachePolicyId></CachePolicyId>",
        ordered_key: MANAGED_CACHE_POLICY,
        refusal: Some(MIN_TTL_REQUIRED),
    });
    rows
}

/// A `DistributionConfig` document under `reference`: one custom origin, a default cache
/// behaviour and one ordered cache behaviour stating `default_key` and `ordered_key`, and
/// `origin_groups` where the row carries one.
fn config_xml(
    reference: &str,
    default_key: &str,
    ordered_key: &str,
    origin_groups: &str,
) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>2</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>primary.example.com</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin>\
         <Origin><Id>secondary</Id><DomainName>secondary.example.com</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin>\
         </Items></Origins>{origin_groups}\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{default_key}\
         </DefaultCacheBehavior>\
         <CacheBehaviors><Quantity>1</Quantity><Items><CacheBehavior>\
         <PathPattern>/assets/*</PathPattern><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{ordered_key}\
         </CacheBehavior></Items></CacheBehaviors>\
         <Comment>{reference}</Comment>\
         <PriceClass>PriceClass_All</PriceClass>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// `POST /2020-05-31/distribution?WithTags`, the second create path, so the rule is asserted
/// on every call that writes a whole `DistributionConfig`.
async fn create_distribution_with_tags(router: &MultiServiceRouter, config: &str) -> Answer {
    let body = format!(
        "<DistributionConfigWithTags \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">{config}<Tags/>\
         </DistributionConfigWithTags>"
    );
    call(
        router,
        "POST",
        &format!("/{API_VERSION}/distribution?WithTags"),
        Some(&body),
        None,
    )
    .await
}

/// `GET /2020-05-31/distribution/{Id}/config`.
async fn get_distribution_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}/config"),
        None,
        None,
    )
    .await
}

/// The `<Message>` of an error envelope, or `""`.
fn message(answer: &Answer) -> &str {
    answer.root().find_text("Message").unwrap_or_default()
}

/// Every row, on both create paths: a configuration whose behaviours each state a cache key is
/// stored, and one whose behaviour states none is refused with the member's own sentence and
/// creates nothing.
#[tokio::test]
async fn a_cache_behaviour_states_the_cache_key_it_caches_under() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        for (path, with_tags) in [
            ("CreateDistribution", false),
            ("CreateDistributionWithTags", true),
        ] {
            let reference = format!("cache-key-{index}-{path}");
            let body = config_xml(&reference, row.default_key, row.ordered_key, "");
            let answer = if with_tags {
                create_distribution_with_tags(&router, &body).await
            } else {
                create_distribution(&router, &body).await
            };
            match row.refusal {
                None => {
                    assert_eq!(
                        answer.status, 201,
                        "case {case} ({path}): expected the configuration to be stored, got {} \
                         with {}",
                        answer.status, answer.raw
                    );
                }
                Some(sentence) => {
                    assert_eq!(
                        answer.status, 400,
                        "case {case} ({path}): expected HTTP 400, got {} with {}",
                        answer.status, answer.raw
                    );
                    assert_eq!(
                        answer.error_code(),
                        "InvalidArgument",
                        "case {case} ({path}): expected InvalidArgument, got {:?} in {}",
                        answer.error_code(),
                        answer.raw
                    );
                    assert_eq!(
                        message(&answer),
                        sentence,
                        "case {case} ({path}): expected the member's own sentence, got {:?}",
                        message(&answer)
                    );
                    assert_eq!(
                        answer.header("location"),
                        "",
                        "case {case} ({path}): a refused create announces no resource, got {:?}",
                        answer.header("location")
                    );
                }
            }
        }
    }
}

/// The same rule on the UPDATE path, over the same rows: a configuration a create would have
/// refused cannot be stored by an update either, and the distribution keeps the configuration
/// and the version it stood at.
#[tokio::test]
async fn an_update_states_the_cache_key_its_behaviours_cache_under() {
    let router = emulator();

    // One distribution to update, created under a cache key every rule admits.
    let created = create_distribution(
        &router,
        &config_xml("cache-key-update", MANAGED_CACHE_POLICY, MANAGED_CACHE_POLICY, ""),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case the fixture distribution: expected HTTP 201, got {} with {}",
        created.status, created.raw
    );
    let id = created
        .root()
        .text_at("Id")
        .expect("the created distribution reports an Id")
        .to_string();
    let mut etag = created.header("etag").to_string();

    for row in rows() {
        let case = row.case;
        let body = config_xml("cache-key-update", row.default_key, row.ordered_key, "");
        let answer = update_distribution(&router, &id, &body, Some(&etag)).await;
        match row.refusal {
            None => {
                assert_eq!(
                    answer.status, 200,
                    "case {case} (UpdateDistribution): expected the configuration to be stored, \
                     got {} with {}",
                    answer.status, answer.raw
                );
                etag = answer.header("etag").to_string();
            }
            Some(sentence) => {
                assert_eq!(
                    answer.status, 400,
                    "case {case} (UpdateDistribution): expected HTTP 400, got {} with {}",
                    answer.status, answer.raw
                );
                assert_eq!(
                    answer.error_code(),
                    "InvalidArgument",
                    "case {case} (UpdateDistribution): expected InvalidArgument, got {:?} in {}",
                    answer.error_code(),
                    answer.raw
                );
                assert_eq!(
                    message(&answer),
                    sentence,
                    "case {case} (UpdateDistribution): expected the member's own sentence, got \
                     {:?}",
                    message(&answer)
                );
                let read = get_distribution_config(&router, &id).await;
                assert_eq!(
                    read.header("etag"),
                    etag,
                    "case {case} (UpdateDistribution): expected the stored version to survive a \
                     refused update, got {}",
                    read.raw
                );
            }
        }
    }
}

/// An `OriginGroups` wrapper over the two origins above, whose one group states
/// `selection_criteria` where the row names one.
fn origin_groups_xml(selection_criteria: Option<&str>) -> String {
    let stated = selection_criteria
        .map(|value| format!("<SelectionCriteria>{value}</SelectionCriteria>"))
        .unwrap_or_default();
    format!(
        "<OriginGroups><Quantity>1</Quantity><Items><OriginGroup>\
         <Id>group</Id>\
         <FailoverCriteria><StatusCodes><Quantity>2</Quantity>\
         <Items><StatusCode>500</StatusCode><StatusCode>502</StatusCode></Items>\
         </StatusCodes></FailoverCriteria>\
         <Members><Quantity>2</Quantity><Items>\
         <OriginGroupMember><OriginId>primary</OriginId></OriginGroupMember>\
         <OriginGroupMember><OriginId>secondary</OriginId></OriginGroupMember>\
         </Items></Members>{stated}\
         </OriginGroup></Items></OriginGroups>"
    )
}

/// The `SelectionCriteria` of the one origin group a `DistributionConfig` element carries.
fn reported_criteria(config: &Node) -> Option<&str> {
    config.text_at("OriginGroups/Items/OriginGroup/SelectionCriteria")
}

/// Every payload that reports a stored configuration reports the origin group's selection
/// criteria: the one the request named, and the plain failover criteria for a group that named
/// none.
#[tokio::test]
async fn an_origin_group_reports_the_selection_criteria_it_is_selected_under() {
    let router = emulator();

    // `(case, the criteria the request states, the criteria every payload reports)`. The
    // stated values are the ones the model's `OriginGroupSelectionCriteria` enum admits.
    let rows: &[(&str, Option<&str>, &str)] = &[
        ("a group that names no criteria", None, "default"),
        ("a group that names plain failover", Some("default"), "default"),
        (
            "a group that names media-quality-based selection",
            Some("media-quality-based"),
            "media-quality-based",
        ),
    ];

    for (index, (case, stated, expected)) in rows.iter().enumerate() {
        let reference = format!("origin-group-{index}");
        let body = config_xml(
            &reference,
            MANAGED_CACHE_POLICY,
            MANAGED_CACHE_POLICY,
            &origin_groups_xml(*stated),
        );
        let created = create_distribution(&router, &body).await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected HTTP 201, got {} with {}",
            created.status, created.raw
        );
        let id = created
            .root()
            .text_at("Id")
            .expect("the created distribution reports an Id")
            .to_string();

        for (context, answer, path) in [
            ("CreateDistribution", created, "DistributionConfig"),
            (
                "GetDistribution",
                get_distribution(&router, &id).await,
                "DistributionConfig",
            ),
            (
                "GetDistributionConfig",
                get_distribution_config(&router, &id).await,
                "",
            ),
        ] {
            let root = answer.root();
            let config = if path.is_empty() {
                Some(root)
            } else {
                root.at(path)
            };
            let config =
                config.unwrap_or_else(|| panic!("case {case} ({context}): no configuration in {}", answer.raw));
            assert_eq!(
                reported_criteria(config),
                Some(*expected),
                "case {case} ({context}): expected SelectionCriteria {expected:?}, got {:?} in {}",
                reported_criteria(config),
                answer.raw
            );
        }
    }
}
