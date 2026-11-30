// SPDX-License-Identifier: CC0-1.0

//! What `DescribeElasticsearchInstanceTypeLimits` publishes for an instance type, driven as
//! real restJson1 requests through the router.
//!
//! The rule under test: the limits read answers HTTP 200 with a `LimitsByRole` map carrying
//! one limit block per node role an instance of the named type can take — the instance-count
//! range of that role, the storage the role attaches and the additional limit published for
//! it — computed from the service's published instance-type catalog; a type the named engine
//! release does not offer is refused as a pairing the service never provisions, and a request
//! that narrows the read to a domain name is answered only for a domain the account holds.
//!
//! The catalog behind the answer belongs to the SERVICE and not to one of its API surfaces: a
//! `<family>.<size>.elasticsearch` of this 2015-01-01 surface and the
//! `<family>.<size>.search` of the 2021-01-01 OpenSearch surface
//! (`service-com-amazonaws-opensearch-amazonopensearchservice`) are two spellings of one
//! instance type, so the last test here asserts there is a catalog entry behind every type a
//! request to this surface may name; that the two surfaces' accepted-value sets agree about
//! the hardware the Elasticsearch engine line offers is [`super::cluster_instance_types`]'s
//! own rule.
//!
//! The rows below vary what the rule generalises over: the instance family and its
//! generation, the size inside a family, the engine line and release the limits are asked
//! for (including both spellings of an OpenSearch release this surface admits), the node
//! roles the type serves, and whether the read is narrowed to a domain. The modelled surface
//! each assertion is about is this service's own:
//!
//! ```text
//! smithy_query(query="operation",operation="DescribeElasticsearchInstanceTypeLimits",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
//! smithy_query(query="shape",shape="ESPartitionInstanceType,Limits,StorageType,StorageTypeLimit,InstanceCountLimits,AdditionalLimit",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
//! ```

use serde_json::{json, Value};
use service_com_amazonaws_elasticsearchservice_amazonelasticsearchservice2015::ops::types::E_S_PARTITION_INSTANCE_TYPE_VALUES;
use service_com_amazonaws_elasticsearchservice_amazonelasticsearchservice2015::state as es;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call_in, router, Answer};

/// The Region every call is signed for.
const REGION: &str = "us-west-2";

/// The role an instance that holds the domain's data takes, as `LimitsByRole`'s own
/// documentation keys the map ("data: If the given InstanceType is used as data node").
const ROLE_DATA: &str = "data";

/// The role of the cluster's dedicated master, from the same documentation.
const ROLE_MASTER: &str = "master";

/// The role an instance of the warm tier takes, from the same documentation ("ultra_warm: If
/// the given InstanceType is used as warm node").
const ROLE_ULTRA_WARM: &str = "ultra_warm";

/// The additional limit published for the data role, from `AdditionalLimit$LimitName`'s own
/// documentation: "this attribute will be present in Data node only".
const LIMIT_DATA_NODES_WITHOUT_MASTER: &str = "MaximumNumberOfDataNodesWithoutMasterNode";

/// The additional limit published for the master role, from the same documentation: "this
/// attribute will be present in Master node only".
const LIMIT_DATA_NODES_SUPPORTED: &str = "MaximumNumberOfDataNodesSupported";

/// The storage-limit names a volume's size range is published under, from
/// `StorageTypeLimit$LimitName`'s own documentation.
const LIMIT_MINIMUM_VOLUME_SIZE: &str = "MinimumVolumeSize";

/// The ceiling of that range, from the same documentation.
const LIMIT_MAXIMUM_VOLUME_SIZE: &str = "MaximumVolumeSize";

/// The `StorageType$StorageTypeName` of a volume attached to the node.
const STORAGE_TYPE_EBS: &str = "ebs";

/// The `StorageType$StorageTypeName` of storage built into the instance.
const STORAGE_TYPE_INSTANCE: &str = "instance";

/// The limits read for one pairing, optionally narrowed to a domain.
async fn limits(
    router: &MultiServiceRouter,
    version: &str,
    instance_type: &str,
    domain_name: Option<&str>,
) -> Answer {
    let path = match domain_name {
        Some(domain_name) => format!(
            "/2015-01-01/es/instanceTypeLimits/{version}/{instance_type}?domainName={domain_name}"
        ),
        None => format!("/2015-01-01/es/instanceTypeLimits/{version}/{instance_type}"),
    };
    call_in(router, REGION, "GET", &path, None).await
}

/// The role keys the answer carries, sorted so a row states a set and not an order (the map
/// is a `LimitsByRole`, which declares no order).
fn roles(answer: &Answer, case: &str) -> Vec<String> {
    let map = answer
        .at(case, "/LimitsByRole")
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: LimitsByRole must be a map, got {}", answer.body));
    let mut keys: Vec<String> = map.keys().cloned().collect();
    keys.sort_unstable();
    keys
}

/// One published limit value read as a number — every limit value is a string on the wire
/// (`StorageTypeLimit$LimitValues`, `AdditionalLimit$LimitValues`).
fn limit_value(block: &Value, name: &str, case: &str) -> i64 {
    let values = block
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a limit list, got {block}"));
    let entry = values
        .iter()
        .find(|entry| entry.pointer("/LimitName") == Some(&json!(name)))
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} limit, got {block}"));
    let value = entry
        .pointer("/LimitValues/0")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: {name} must carry a value, got {entry}"));
    value
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: {name} must be a number, got {value:?}"))
}

/// RULE: a published instance type reports one limit block per role it can take, each with
/// the instance-count range of that role, and storage for the role that holds the data.
#[tokio::test]
async fn a_published_instance_type_reports_a_limit_block_for_every_role_it_serves() {
    let router = router();

    // (case, the release the limits are asked for, the instance type, the roles it takes)
    let rows: [(&str, &str, &str, &[&str]); 8] = [
        (
            "the burstable current generation",
            "7.10",
            "t3.small.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "a larger size of the same family, on an OpenSearch release",
            "OpenSearch_1.3",
            "t3.2xlarge.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "a general-purpose type",
            "7.10",
            "m5.large.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "a Graviton memory-optimized type",
            "7.10",
            "r6g.xlarge.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "the Graviton burstable family, under the abbreviated release prefix",
            "OS_2.3",
            "t4g.medium.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "a storage-optimized type whose data sits on built-in storage",
            "6.8",
            "i3.large.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "a previous-generation type",
            "5.6",
            "c4.large.elasticsearch",
            &[ROLE_DATA, ROLE_MASTER],
        ),
        (
            "the warm tier",
            "7.10",
            "ultrawarm1.xlarge.elasticsearch",
            &[ROLE_ULTRA_WARM],
        ),
    ];

    for (case, version, instance_type, expected) in rows {
        let answer = limits(&router, version, instance_type, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} ({instance_type:?} on {version:?}): the limits read must answer 200, \
             got {} {}",
            answer.status, answer.body
        );
        let mut wanted: Vec<String> = expected.iter().map(|role| (*role).to_string()).collect();
        wanted.sort_unstable();
        let reported = roles(&answer, case);
        assert_eq!(
            reported, wanted,
            "case {case:?} ({instance_type:?}): expected the roles {wanted:?}, got {reported:?} \
             in {}",
            answer.body
        );

        for role in expected {
            let block = answer.at(case, &format!("/LimitsByRole/{role}"));
            let minimum = block
                .pointer("/InstanceLimits/InstanceCountLimits/MinimumInstanceCount")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    panic!("case {case:?} ({role}): expected a minimum count, got {block}")
                });
            let maximum = block
                .pointer("/InstanceLimits/InstanceCountLimits/MaximumInstanceCount")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    panic!("case {case:?} ({role}): expected a maximum count, got {block}")
                });
            assert!(
                1 <= minimum && minimum <= maximum,
                "case {case:?} ({role}): expected 1 <= minimum <= maximum, got {minimum} and \
                 {maximum}"
            );

            // Storage is attached to the node that holds the domain's data and to no other
            // role, so only the data role publishes a storage type.
            let storage = block.pointer("/StorageTypes");
            if *role == ROLE_DATA {
                let published = storage.and_then(Value::as_array).unwrap_or_else(|| {
                    panic!("case {case:?}: the data role must publish storage, got {block}")
                });
                assert!(
                    !published.is_empty(),
                    "case {case:?}: the data role's storage must not be empty, got {block}"
                );
            } else {
                assert!(
                    storage.is_none_or(Value::is_null),
                    "case {case:?} ({role}): a role that holds no data publishes no storage, got \
                     {block}"
                );
            }

            // The additional limit published for a role is the one that role's documentation
            // names, and the warm tier's is neither of them, so it publishes none.
            let additional = block.pointer("/AdditionalLimits");
            match *role {
                ROLE_DATA => {
                    let nodes = limit_value(
                        additional.unwrap_or(&Value::Null),
                        LIMIT_DATA_NODES_WITHOUT_MASTER,
                        case,
                    );
                    assert!(
                        nodes >= 1,
                        "case {case:?}: expected a positive {LIMIT_DATA_NODES_WITHOUT_MASTER}, \
                         got {nodes}"
                    );
                }
                ROLE_MASTER => {
                    let nodes = limit_value(
                        additional.unwrap_or(&Value::Null),
                        LIMIT_DATA_NODES_SUPPORTED,
                        case,
                    );
                    assert!(
                        nodes >= 1,
                        "case {case:?}: expected a positive {LIMIT_DATA_NODES_SUPPORTED}, got \
                         {nodes}"
                    );
                }
                _ => assert!(
                    additional.is_none_or(Value::is_null),
                    "case {case:?} ({role}): no published additional limit applies to this role, \
                     got {block}"
                ),
            }
        }
    }
}

/// RULE: the data role publishes the storage the instance itself attaches — a volume's size
/// range for an EBS-backed type, and the built-in storage of a type whose data sits on it —
/// and a larger size of one family never publishes a smaller volume ceiling than a smaller
/// one.
#[tokio::test]
async fn the_data_role_publishes_the_storage_the_instance_attaches() {
    let router = router();

    // (case, the instance type, whether its data sits on storage built into the instance)
    let rows: [(&str, &str, bool); 5] = [
        ("an EBS-backed burstable type", "t3.small.elasticsearch", false),
        ("a larger size of the same family", "t3.2xlarge.elasticsearch", false),
        ("an EBS-backed general-purpose type", "m5.large.elasticsearch", false),
        ("a previous-generation EBS-backed type", "m4.large.elasticsearch", false),
        ("a type whose data sits on built-in storage", "i3.large.elasticsearch", true),
    ];

    let mut ceilings: Vec<(&str, i64)> = Vec::new();
    for (case, instance_type, built_in) in rows {
        let answer = limits(&router, "7.10", instance_type, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} ({instance_type:?}): the limits read must answer 200, got {} {}",
            answer.status, answer.body
        );
        let published = answer
            .at(case, "/LimitsByRole/data/StorageTypes")
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a storage list, got {}", answer.body))
            .clone();

        if built_in {
            assert_eq!(
                published.len(),
                1,
                "case {case:?}: built-in storage is published as one entry, got {published:?}"
            );
            let entry = &published[0];
            assert_eq!(
                entry.pointer("/StorageTypeName"),
                Some(&json!(STORAGE_TYPE_INSTANCE)),
                "case {case:?}: expected the built-in storage type, got {entry}"
            );
            assert!(
                entry.pointer("/StorageTypeLimits").is_none_or(Value::is_null),
                "case {case:?}: built-in storage publishes no volume limits, got {entry}"
            );
            assert!(
                entry
                    .pointer("/StorageSubTypeName")
                    .is_none_or(Value::is_null),
                "case {case:?}: built-in storage publishes no volume sub-type, got {entry}"
            );
            continue;
        }

        let mut largest = 0;
        for entry in &published {
            assert_eq!(
                entry.pointer("/StorageTypeName"),
                Some(&json!(STORAGE_TYPE_EBS)),
                "case {case:?}: an attached volume is published as {STORAGE_TYPE_EBS}, got {entry}"
            );
            assert!(
                entry
                    .pointer("/StorageSubTypeName")
                    .and_then(Value::as_str)
                    .is_some(),
                "case {case:?}: an attached volume names its sub-type, got {entry}"
            );
            let block = entry.pointer("/StorageTypeLimits").unwrap_or(&Value::Null);
            let minimum = limit_value(block, LIMIT_MINIMUM_VOLUME_SIZE, case);
            let maximum = limit_value(block, LIMIT_MAXIMUM_VOLUME_SIZE, case);
            assert!(
                0 < minimum && minimum <= maximum,
                "case {case:?} ({entry}): expected 0 < minimum <= maximum, got {minimum} and \
                 {maximum}"
            );
            largest = largest.max(maximum);
        }
        ceilings.push((instance_type, largest));
    }

    // One family's larger size never publishes a smaller ceiling than its smaller size: the
    // volume a type can attach is scaled from the instance's own size.
    let small = ceilings
        .iter()
        .find(|(instance_type, _)| *instance_type == "t3.small.elasticsearch")
        .expect("the burstable row must be among the EBS-backed rows");
    let large = ceilings
        .iter()
        .find(|(instance_type, _)| *instance_type == "t3.2xlarge.elasticsearch")
        .expect("the larger burstable row must be among the EBS-backed rows");
    assert!(
        large.1 >= small.1,
        "case \"one family's sizes\": {} must publish at least the volume ceiling of {} \
         ({} vs {})",
        large.0,
        small.0,
        large.1,
        small.1
    );
}

/// RULE: the limits are published for the PAIRING of a release and an instance type, so a
/// release that does not offer the type is refused with the modelled "invalid or not
/// supported" error on HTTP 409, naming the type the request carried, while the release the
/// type is offered from is served.
#[tokio::test]
async fn a_release_that_does_not_offer_the_type_refuses_the_pairing() {
    let router = router();

    // (case, the release, the instance type, whether that release offers it)
    let rows: [(&str, &str, &str, bool); 8] = [
        (
            "the burstable current generation before its generation arrived",
            "1.5",
            "t3.small.elasticsearch",
            false,
        ),
        (
            "the same type on the release its generation arrived in",
            "5.1",
            "t3.small.elasticsearch",
            true,
        ),
        (
            "the warm tier before its hardware arrived",
            "5.6",
            "ultrawarm1.medium.elasticsearch",
            false,
        ),
        (
            "the warm tier on the release it arrived in",
            "6.8",
            "ultrawarm1.medium.elasticsearch",
            true,
        ),
        (
            "a Graviton family before it arrived",
            "7.4",
            "r6g.large.elasticsearch",
            false,
        ),
        (
            "the same family on the release it arrived in",
            "7.9",
            "r6g.large.elasticsearch",
            true,
        ),
        (
            "the smallest burstable size, withdrawn after an early release",
            "7.10",
            "t2.micro.elasticsearch",
            false,
        ),
        (
            "the same size on a release that still offers it",
            "2.3",
            "t2.micro.elasticsearch",
            true,
        ),
    ];

    for (case, version, instance_type, offered) in rows {
        let answer = limits(&router, version, instance_type, None).await;
        if offered {
            assert_eq!(
                answer.status, 200,
                "case {case:?} ({instance_type:?} on {version:?}): the pairing is offered, got {} \
                 {}",
                answer.status, answer.body
            );
            assert!(
                !roles(&answer, case).is_empty(),
                "case {case:?}: an offered pairing publishes limits, got {}",
                answer.body
            );
        } else {
            assert_eq!(
                answer.status, 409,
                "case {case:?} ({instance_type:?} on {version:?}): the pairing is not offered, got \
                 {} {}",
                answer.status, answer.body
            );
            assert!(
                answer.error_type.contains("InvalidTypeException"),
                "case {case:?}: expected InvalidTypeException, got {:?} / {}",
                answer.error_type,
                answer.body
            );
            let message = answer.text(case, "/message");
            let expected = format!("Invalid instance type: {instance_type}");
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// RULE: a request that narrows the read to a domain names an account resource that has to
/// exist — a name the account holds no domain under is refused as missing, and the limits a
/// request naming a held domain gets are the same the published catalog answers with.
#[tokio::test]
async fn the_domain_the_read_narrows_to_has_to_exist() {
    let router = router();
    let case = "a domain the account does not hold";
    let missing = "no-such-domain";
    let answer = limits(&router, "7.10", "t3.small.elasticsearch", Some(missing)).await;
    assert_eq!(
        answer.status, 404,
        "case {case:?}: a name nothing is held under must be refused with 404, got {} {}",
        answer.status, answer.body
    );
    assert!(
        answer.error_type.contains("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?} / {}",
        answer.error_type,
        answer.body
    );
    let message = answer.text(case, "/message");
    let expected = format!("Domain not found: {missing}");
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );

    let case = "a domain the account holds";
    let held = "limits-probe";
    let created = call_in(
        &router,
        REGION,
        "POST",
        "/2015-01-01/es/domain",
        Some(&json!({
            "DomainName": held,
            "ElasticsearchVersion": "7.10",
            "ElasticsearchClusterConfig": {"InstanceType": "t3.small.elasticsearch", "InstanceCount": 1}
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: the create must answer 200, got {} {}",
        created.status, created.body
    );

    let narrowed = limits(&router, "7.10", "t3.small.elasticsearch", Some(held)).await;
    assert_eq!(
        narrowed.status, 200,
        "case {case:?}: the narrowed read must answer 200, got {} {}",
        narrowed.status, narrowed.body
    );
    let published = limits(&router, "7.10", "t3.small.elasticsearch", None).await;
    assert_eq!(
        narrowed.body, published.body,
        "case {case:?}: the limits of a held domain's type are the published ones, got {} and {}",
        narrowed.body, published.body
    );
}

/// RULE: the ceiling the data role publishes is the service's documented per-domain
/// data-node quota — eighty data nodes, and ten on a burstable instance type, which the
/// quota caps separately — and the master and warm roles publish their own ranges.
#[tokio::test]
async fn each_role_publishes_its_documented_node_range() {
    let router = router();

    // (case, the instance type, the role, the range the service publishes for it). The
    // data-node figures are the documented quota's; a master quorum is two to five nodes and
    // the warm tier is attached in a pair or more.
    let rows: [(&str, &str, &str, (i64, i64)); 8] = [
        (
            "the burstable class's data ceiling",
            "t3.small.elasticsearch",
            ROLE_DATA,
            (1, 10),
        ),
        (
            "another burstable family's data ceiling",
            "t4g.small.elasticsearch",
            ROLE_DATA,
            (1, 10),
        ),
        (
            "the previous burstable generation's data ceiling",
            "t2.small.elasticsearch",
            ROLE_DATA,
            (1, 10),
        ),
        (
            "a general-purpose type's data ceiling",
            "m5.large.elasticsearch",
            ROLE_DATA,
            (1, 80),
        ),
        (
            "a Graviton type's data ceiling",
            "r6g.12xlarge.elasticsearch",
            ROLE_DATA,
            (1, 80),
        ),
        (
            "a burstable type's master quorum",
            "t3.small.elasticsearch",
            ROLE_MASTER,
            (2, 5),
        ),
        (
            "a general-purpose type's master quorum",
            "m5.large.elasticsearch",
            ROLE_MASTER,
            (2, 5),
        ),
        (
            "the warm tier's node range",
            "ultrawarm1.medium.elasticsearch",
            ROLE_ULTRA_WARM,
            (2, 150),
        ),
    ];

    for (case, instance_type, role, (minimum, maximum)) in rows {
        let answer = limits(&router, "7.10", instance_type, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} ({instance_type:?}): the limits read must answer 200, got {} {}",
            answer.status, answer.body
        );
        let counts = answer.at(
            case,
            &format!("/LimitsByRole/{role}/InstanceLimits/InstanceCountLimits"),
        );
        assert_eq!(
            counts.pointer("/MinimumInstanceCount").and_then(Value::as_i64),
            Some(minimum),
            "case {case:?}: expected the published floor {minimum}, got {counts}"
        );
        assert_eq!(
            counts.pointer("/MaximumInstanceCount").and_then(Value::as_i64),
            Some(maximum),
            "case {case:?}: expected the published ceiling {maximum}, got {counts}"
        );
    }
}

/// RULE: every instance type a REQUEST may name on this surface is one the shared catalog
/// publishes, so there is a catalog entry behind every answer this surface can be asked for.
#[test]
fn every_nameable_instance_type_is_one_the_catalog_publishes() {
    for instance_type in E_S_PARTITION_INSTANCE_TYPE_VALUES {
        assert!(
            es::publishes_instance_type(instance_type),
            "case {instance_type:?}: a type this surface admits must be one the catalog \
             publishes"
        );
    }
}
