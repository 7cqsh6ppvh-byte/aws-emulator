// SPDX-License-Identifier: CC0-1.0

//! What the catalog has to hold for a client to read a control it discovered elsewhere.
//!
//! The rule under test: the Control Catalog is an Amazon Web Services-published,
//! account- and Region-independent read-only dataset (its ARNs carry neither account nor
//! Region), so a control the catalog publishes is served under the identity the catalog
//! publishes for it — one record per published control, reachable BOTH by its published
//! ARN through `GetControl` and in every filtered `ListControls` page that selects it,
//! with the page sequence walking the WHOLE filtered set whatever page size drives it.
//! `GetControl` "[r]eturns details about a specific control" and `ListControls`
//! "[r]eturns a paginated list of all available controls in the Control Catalog library"
//! (`smithy_query(query="operation", operation="GetControl,ListControls",
//! model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`).
//! The refusal the other side of the rule — an ARN the catalog publishes nothing for —
//! is pinned by `all/refusal_wording.rs`, and the member-for-member projection of a
//! served control by `all/control_catalog.rs`; this suite is about what the catalog must
//! HOLD and how far a filtered walk reaches.
//!
//! Each test is a TABLE rather than one control picked by hand: the implementation table
//! below spans both implementing surfaces the catalog publishes controls over and the
//! services they govern, the walk test takes EVERY control the service serves, and the
//! page sizes span one control per page, a partial page and the modeled maximum of
//! `MaxListControlsResults` (`@range 1..100`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::control_catalog::{by_arn, catalog_arn, drain, strings, Emulator};

/// The AWS Config implementation type, as the catalog spells it.
const CONFIG_RULE: &str = "AWS::Config::ConfigRule";

/// The Security Hub implementation type, as the catalog spells it.
const SECURITY_HUB_CONTROL: &str = "AWS::SecurityHub::SecurityControl";

/// Implementations the catalog publishes a control over: `(ImplementationType,
/// ImplementationIdentifier)`.
///
/// Source: the implementing surfaces' own published identifiers — an AWS Config managed
/// rule identifier and a Security Hub control id — each of which the catalog publishes a
/// control for. The rows span both surfaces and the services they govern (certificate
/// authorities, user pools, file systems, tables, data warehouses, functions, load
/// balancers, security groups, identities and keys), and they are deliberately NOT the
/// implementations any one recorded page named.
const PUBLISHED_IMPLEMENTATIONS: &[(&str, &str)] = &[
    (CONFIG_RULE, "ACMPCA_CERTIFICATE_AUTHORITY_TAGGED"),
    (CONFIG_RULE, "COGNITO_USER_POOL_ADVANCED_SECURITY_ENABLED"),
    (CONFIG_RULE, "EC2_INSTANCE_DETAILED_MONITORING_ENABLED"),
    (CONFIG_RULE, "EFS_ENCRYPTED_CHECK"),
    (CONFIG_RULE, "DYNAMODB_TABLE_ENCRYPTED_KMS"),
    (CONFIG_RULE, "SNS_ENCRYPTED_KMS"),
    (CONFIG_RULE, "OPENSEARCH_ENCRYPTED_AT_REST"),
    (CONFIG_RULE, "REDSHIFT_CLUSTER_CONFIGURATION_CHECK"),
    (CONFIG_RULE, "REDSHIFT_REQUIRE_TLS_SSL"),
    (CONFIG_RULE, "ELBV2_ACM_CERTIFICATE_REQUIRED"),
    (CONFIG_RULE, "S3_BUCKET_LOGGING_ENABLED"),
    (CONFIG_RULE, "API_GW_EXECUTION_LOGGING_ENABLED"),
    (CONFIG_RULE, "LAMBDA_FUNCTION_PUBLIC_ACCESS_PROHIBITED"),
    (CONFIG_RULE, "EBS_SNAPSHOT_PUBLIC_RESTORABLE_CHECK"),
    (CONFIG_RULE, "IAM_USER_UNUSED_CREDENTIALS_CHECK"),
    (CONFIG_RULE, "RESTRICTED_INCOMING_TRAFFIC"),
    (CONFIG_RULE, "CMK_BACKING_KEY_ROTATION_ENABLED"),
    (CONFIG_RULE, "ROOT_ACCOUNT_HARDWARE_MFA_ENABLED"),
    (SECURITY_HUB_CONTROL, "S3.1"),
    (SECURITY_HUB_CONTROL, "EC2.2"),
    (SECURITY_HUB_CONTROL, "RDS.2"),
    (SECURITY_HUB_CONTROL, "CloudTrail.4"),
    (SECURITY_HUB_CONTROL, "KMS.4"),
    (SECURITY_HUB_CONTROL, "GuardDuty.1"),
];

/// Page sizes the walks below are driven with: the service's own default, one control per
/// page, a partial page, and the modeled maximum of `MaxListControlsResults`
/// (`@range 1..100`).
const PAGE_SIZES: [Option<u32>; 4] = [None, Some(1), Some(7), Some(100)];

/// The values the modeled `ControlSeverity` admits
/// (`smithy_query(query="shape", shape="ControlSeverity",
/// model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`),
/// which the severities the rows below pin are drawn from.
const MODELED_SEVERITIES: [&str; 4] = ["LOW", "MEDIUM", "HIGH", "CRITICAL"];

/// Every control the catalog publishes, keyed by its ARN.
async fn catalog(emulator: &Emulator) -> BTreeMap<String, Value> {
    let controls = drain(emulator, "/list-controls", "Controls", None, "{}").await;
    assert!(
        !controls.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );
    controls
        .into_iter()
        .map(|control| {
            let arn = control["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {control:?}: a control carries its ARN"))
                .to_string();
            (arn, control)
        })
        .collect()
}

/// The request body that narrows `ListControls` to one implementation identifier.
fn identifier_filter(identifier: &str) -> String {
    format!(r#"{{"Filter":{{"Implementations":{{"Identifiers":["{identifier}"]}}}}}}"#)
}

/// The request body that narrows `ListControls` to one implementation type.
fn type_filter(implementation_type: &str) -> String {
    format!(r#"{{"Filter":{{"Implementations":{{"Types":["{implementation_type}"]}}}}}}"#)
}

/// Every implementation the catalog records a published control for is served as one: the
/// `Identifiers` filter selects it at every page size, and each control it selects reads
/// back by its own published ARN.
#[tokio::test]
async fn every_published_implementation_is_served_as_a_catalog_control() {
    let emulator = Emulator::new();
    let published = catalog(&emulator).await;

    for (implementation_type, identifier) in PUBLISHED_IMPLEMENTATIONS {
        let body = identifier_filter(identifier);
        let mut per_page_size: Vec<(Option<u32>, Vec<Value>)> = Vec::new();

        for page_size in PAGE_SIZES {
            let case = format!("{identifier} maxResults={page_size:?}");
            let selected = drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            assert!(
                !selected.is_empty(),
                "case {case}: the catalog must publish a control over this implementation"
            );

            for control in &selected {
                let arn = control["Arn"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case}: a control carries its ARN"));
                assert_eq!(
                    (
                        control["Implementation"]["Type"].as_str(),
                        control["Implementation"]["Identifier"].as_str(),
                    ),
                    (Some(*implementation_type), Some(*identifier)),
                    "case {case}: expected the implementing surface \
                     {implementation_type}/{identifier}, got {:?}",
                    control["Implementation"]
                );
                assert!(
                    published.contains_key(arn),
                    "case {case}: the unfiltered listing must publish {arn} too"
                );

                // A client that harvested the ARN reads the control back by it.
                let read_back = emulator
                    .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                    .await;
                assert_eq!(
                    read_back["Arn"].as_str(),
                    Some(arn),
                    "case {case}: GetControl must resolve the published ARN, got {read_back:?}"
                );
                assert_eq!(
                    read_back["Name"].as_str(),
                    control["Name"].as_str(),
                    "case {case}: GetControl and ListControls must report one name, got \
                     {read_back:?}"
                );
            }
            per_page_size.push((page_size, by_arn(selected)));
        }

        // The page size decides how the filtered set is walked, never how much of it the
        // walk reaches.
        let (first_size, first) = &per_page_size[0];
        for (page_size, selected) in &per_page_size[1..] {
            assert_eq!(
                selected, first,
                "case {identifier} maxResults={page_size:?}: expected the same controls \
                 the walk at maxResults={first_size:?} reached, got {selected:?}"
            );
        }
    }
}

/// Every filtered walk reaches the whole filtered set: for each implementation type the
/// catalog serves, the walk returns exactly the controls of that type the unfiltered
/// catalog holds, at every page size — no page is short and no walk stops early.
#[tokio::test]
async fn a_filtered_walk_reaches_every_control_the_filter_selects() {
    let emulator = Emulator::new();
    let published = catalog(&emulator).await;

    let mut types: BTreeSet<String> = BTreeSet::new();
    for control in published.values() {
        if let Some(implementation_type) = control["Implementation"]["Type"].as_str() {
            types.insert(implementation_type.to_string());
        }
    }
    assert!(
        types.len() >= 2,
        "case catalog: the catalog must publish more than one implementation type for a \
         type filter to narrow anything, got {types:?}"
    );

    for implementation_type in &types {
        let expected = by_arn(
            published
                .values()
                .filter(|control| {
                    control["Implementation"]["Type"].as_str() == Some(implementation_type.as_str())
                })
                .cloned()
                .collect(),
        );
        let body = type_filter(implementation_type);
        for page_size in PAGE_SIZES {
            let selected =
                by_arn(drain(&emulator, "/list-controls", "Controls", page_size, &body).await);
            assert_eq!(
                selected.len(),
                expected.len(),
                "case type {implementation_type} maxResults={page_size:?}: expected the \
                 {} control(s) the catalog publishes over this surface, got {}",
                expected.len(),
                selected.len()
            );
            assert_eq!(
                selected, expected,
                "case type {implementation_type} maxResults={page_size:?}: expected the \
                 catalog's own entries for this surface"
            );
        }
    }

    // The walk is not asserted vacuously over a handful of entries: the catalog's
    // Config-implemented surface alone publishes a control for every implementation the
    // table above records for it, and more besides.
    let config_rules = PUBLISHED_IMPLEMENTATIONS
        .iter()
        .filter(|(implementation_type, _)| *implementation_type == CONFIG_RULE)
        .count();
    let served = published
        .values()
        .filter(|control| control["Implementation"]["Type"].as_str() == Some(CONFIG_RULE))
        .count();
    assert!(
        served >= config_rules,
        "case type {CONFIG_RULE}: the catalog must publish at least the {config_rules} \
         recorded Config-implemented control(s), got {served}"
    );
}

/// One control the catalog publishes over an AWS Config managed rule, as the catalog
/// publishes it.
///
/// Source: the Control Catalog's own published control list — the opaque identifier its
/// ARN `arn:{PARTITION}:controlcatalog:::control/{identifier}` carries, the designators it
/// is published under (a `CONFIG.…` designator of the catalog's own, or the implementing
/// rule's identifier where the catalog publishes the control under that), the resource
/// types it governs and the instant it records as the control's release time — together
/// with the implementing AWS Config
/// managed rule's own published title and description, which is the text the catalog
/// publishes for such a control.
struct PublishedConfigControl {
    /// The implementing rule's identifier, which is what an `Implementations.Identifiers`
    /// filter names.
    rule: &'static str,
    identifier: &'static str,
    designators: &'static [&'static str],
    release_time: i64,
    governed_resources: &'static [&'static str],
    parameter_requirement_summary: &'static str,
    /// The catalog's published description, where this row pins the whole sentence;
    /// `None` leaves it to the first-sentence rule every row is held to.
    description: Option<&'static str>,
}

/// Controls the catalog publishes over an AWS Config managed rule, spanning what the rule
/// below generalises over: the designator family and number (`CONFIG.ACM.…`,
/// `CONFIG.ACM-PCA.…`, `CONFIG.APIGATEWAY.…`, `CONFIG.CLOUDFRONT.…`,
/// `CONFIG.COGNITO-IDP.…`, `CONFIG.ELASTICLOADBALANCING.…`, `CONFIG.LOGS.…`,
/// `CONFIG.REDSHIFT.…`, `CONFIG.S3.…`, `CONFIG.SNS.…`, `CONFIG.EC2.…`,
/// `CONFIG.CLOUDTRAIL.…`, `CONFIG.RDS.…`) and the implementing rule's own identifier
/// where the catalog publishes a control under that instead, the length of the opaque
/// identifier (24 and 25 characters), release instants from 2016 to 2026 including
/// controls released together on one instant, governed-resource lists of none, one and two
/// types, both parameter summaries a Config-implemented control can carry, and a
/// description that names optional parameters against one that does not.
///
/// Two of the rows are controls no page this suite was written for named, so the rule is
/// asserted beyond the cited ones.
const PUBLISHED_CONFIG_CONTROLS: &[PublishedConfigControl] = &[
    PublishedConfigControl {
        rule: "ACM_CERTIFICATE_EXPIRATION_CHECK",
        identifier: "a6kwsgw65ayxiqg7dhzbz2n7w",
        designators: &["CONFIG.ACM.DT.3"],
        release_time: 1_779_840_000,
        governed_resources: &["AWS::CertificateManager::Certificate"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "ACM_CERTIFICATE_RSA_CHECK",
        identifier: "1ysrvaplv6a00p99mim170vqy",
        designators: &["CONFIG.ACM.DT.1"],
        release_time: 1_678_060_800,
        governed_resources: &["AWS::CertificateManager::Certificate"],
        parameter_requirement_summary: "NONE",
        description: Some(
            "Checks if RSA certificates managed by AWS Certificate Manager (ACM) have a \
             key length of at least '2048' bits. The rule is NON_COMPLIANT if the minimum \
             key length is less than 2048 bits.",
        ),
    },
    PublishedConfigControl {
        rule: "ACM_CERTIFICATE_TRANSPARENT_LOGGING_ENABLED",
        identifier: "807si05f8op37hy9qnk5nzylq",
        designators: &["CONFIG.ACM.DT.2"],
        release_time: 1_779_840_000,
        governed_resources: &["AWS::CertificateManager::Certificate"],
        parameter_requirement_summary: "NONE",
        description: Some(
            "Checks if AWS Certificate Manager certificates have certificate \
             transparency logging enabled. The rule is NON_COMPLIANT if \
             CertificateTransparencyLoggingPreference is explicitly set DISABLED.",
        ),
    },
    PublishedConfigControl {
        rule: "ACMPCA_CERTIFICATE_AUTHORITY_TAGGED",
        identifier: "6yl9xxuky13vzaxi3n6lm73k5",
        designators: &["CONFIG.ACM-PCA.DT.2"],
        release_time: 1_779_840_000,
        governed_resources: &["AWS::ACMPCA::CertificateAuthority"],
        parameter_requirement_summary: "OPTIONAL",
        description: Some(
            "Checks if AWS Private CA certificate authorities have tags. Optionally, you \
             can specify tag keys. The rule is NON_COMPLIANT if there are no tags or if \
             the specified tag keys are not present. The rule does not check for tags \
             starting with 'aws:'.",
        ),
    },
    PublishedConfigControl {
        rule: "ACM_PCA_ROOT_CA_DISABLED",
        identifier: "dko768m656poh0kaq5f16xyzs",
        designators: &["CONFIG.ACM-PCA.DT.1"],
        release_time: 1_697_068_800,
        governed_resources: &["AWS::ACMPCA::CertificateAuthority"],
        parameter_requirement_summary: "OPTIONAL",
        description: Some(
            "Checks if AWS Private Certificate Authority (AWS Private CA) has a root CA \
             that is disabled. The rule is NON_COMPLIANT for root CAs with status that is \
             not DISABLED.",
        ),
    },
    PublishedConfigControl {
        rule: "COGNITO_USER_POOL_ADVANCED_SECURITY_ENABLED",
        identifier: "1038h7d21e6g8i10g6v3xsssi",
        designators: &["CONFIG.COGNITO-IDP.DT.1"],
        release_time: 1_715_212_800,
        governed_resources: &["AWS::Cognito::UserPool"],
        parameter_requirement_summary: "OPTIONAL",
        description: Some(
            "Checks if an Amazon Cognito user pool has advanced security enabled. The \
             rule is NON_COMPLIANT if advanced security is not enabled. Optionally, you \
             can specify an advanced security mode for the rule to check.",
        ),
    },
    PublishedConfigControl {
        rule: "ELB_LOGGING_ENABLED",
        identifier: "8abhdcvu10syqrdyfgr2300px",
        designators: &["CONFIG.ELASTICLOADBALANCING.DT.12"],
        release_time: 1_534_896_000,
        governed_resources: &[
            "AWS::ElasticLoadBalancing::LoadBalancer",
            "AWS::ElasticLoadBalancingV2::LoadBalancer",
        ],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "ELB_TLS_HTTPS_LISTENERS_ONLY",
        identifier: "7laz29268m0wkplaj7z2fxxl",
        designators: &["CONFIG.ELASTICLOADBALANCING.DT.16"],
        release_time: 1_594_166_400,
        governed_resources: &["AWS::ElasticLoadBalancing::LoadBalancer"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "REDSHIFT_REQUIRE_TLS_SSL",
        identifier: "dfbp3c8jerraflh2g68427p4k",
        designators: &["CONFIG.REDSHIFT.DT.9"],
        release_time: 1_590_364_800,
        governed_resources: &[
            "AWS::Redshift::Cluster",
            "AWS::Redshift::ClusterParameterGroup",
        ],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "S3_BUCKET_LOGGING_ENABLED",
        identifier: "bd9d97ndoue5lss1zjjiecle4",
        designators: &["CONFIG.S3.DT.14"],
        release_time: 1_475_280_000,
        governed_resources: &["AWS::S3::Bucket"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "SNS_ENCRYPTED_KMS",
        identifier: "bn8ygh3zsy33drdeojmu09a4z",
        designators: &["CONFIG.SNS.DT.2"],
        release_time: 1_590_364_800,
        governed_resources: &["AWS::SNS::Topic"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "VPC_DEFAULT_SECURITY_GROUP_CLOSED",
        identifier: "3ucly6t3j33t5zhbzy45l619n",
        designators: &["CONFIG.EC2.DT.49"],
        release_time: 1_534_291_200,
        governed_resources: &["AWS::EC2::SecurityGroup"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "MULTI_REGION_CLOUD_TRAIL_ENABLED",
        identifier: "d5kdbugbadk3r481vtwnvoynv",
        designators: &["CONFIG.CLOUDTRAIL.DT.10"],
        release_time: 1_539_993_600,
        governed_resources: &["AWS::CloudTrail::Trail"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "RDS_SNAPSHOT_ENCRYPTED",
        identifier: "84hd48gyrb6e5ribkmsoub44c",
        designators: &["CONFIG.RDS.DT.39"],
        release_time: 1_590_364_800,
        // "If GovernedResources cannot be represented by available resource types, it's
        // returned as an empty list."
        governed_resources: &[],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    // Controls the catalog publishes over the AWS Config managed rules that govern
    // Application Load Balancers, Amazon API Gateway stages, Amazon CloudFront
    // distributions, CloudWatch log groups and the Amazon EC2 inventory. They widen the
    // designator families the table spans (`CONFIG.APIGATEWAY.…`, `CONFIG.CLOUDFRONT.…`,
    // `CONFIG.LOGS.…`), carry release instants from 2016 to 2020 — three of them one
    // shared instant, because the catalog released those controls together — and include
    // the one control here the catalog publishes under the implementing rule's OWN
    // identifier rather than under a `CONFIG.…` designator of its own.
    PublishedConfigControl {
        rule: "ALB_HTTP_TO_HTTPS_REDIRECTION_CHECK",
        identifier: "al4qqb9eufjozqgn8bbxxwg1p",
        designators: &["CONFIG.ELASTICLOADBALANCING.DT.8"],
        release_time: 1_559_520_000,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "NONE",
        description: Some(
            "Checks whether HTTP to HTTPS redirection is configured on all HTTP listeners \
             of Application Load Balancers. The rule is NON_COMPLIANT if one or more HTTP \
             listeners of Application Load Balancer do not have HTTP to HTTPS redirection \
             configured.",
        ),
    },
    PublishedConfigControl {
        rule: "ALB_WAF_ENABLED",
        identifier: "cbjkljv39xm9pnuitpntsm4xd",
        designators: &["CONFIG.ELASTICLOADBALANCING.DT.1"],
        release_time: 1_594_166_400,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "OPTIONAL",
        description: Some(
            "Checks if AWS WAF is enabled on Application Load Balancers (ALBs). The rule \
             is NON_COMPLIANT if key: waf.enabled is set to false.",
        ),
    },
    PublishedConfigControl {
        // The catalog publishes this control under the implementing rule's own
        // identifier, not under a designator of its own.
        rule: "API_GW_CACHE_ENABLED_AND_ENCRYPTED",
        identifier: "8yfgv1as4flg600mdijhjyq69",
        designators: &["API_GW_CACHE_ENABLED_AND_ENCRYPTED"],
        release_time: 1_575_936_000,
        governed_resources: &["AWS::ApiGateway::Stage"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "API_GW_SSL_ENABLED",
        identifier: "elhhqhejew66ubuqpf8ankj1n",
        designators: &["CONFIG.APIGATEWAY.DT.4"],
        release_time: 1_594_771_200,
        governed_resources: &["AWS::ApiGateway::Stage"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "CLOUDFRONT_ACCESSLOGS_ENABLED",
        identifier: "e7iqv7b0qx6hcpw912qqrmadf",
        designators: &["CONFIG.CLOUDFRONT.DT.13"],
        release_time: 1_592_179_200,
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "CLOUDFRONT_DEFAULT_ROOT_OBJECT_CONFIGURED",
        identifier: "jl8cyw64jfpl9cal11yzd2j7",
        designators: &["CONFIG.CLOUDFRONT.DT.2"],
        release_time: 1_594_166_400,
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "CLOUDFRONT_VIEWER_POLICY_HTTPS",
        identifier: "9g7y84m2v4q22ws0op5jqspup",
        designators: &["CONFIG.CLOUDFRONT.DT.10"],
        release_time: 1_563_408_000,
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "NONE",
        description: Some(
            "Checks if your Amazon CloudFront distributions use HTTPS (directly or via a \
             redirection). The rule is NON_COMPLIANT if the value of ViewerProtocolPolicy \
             is set to 'allow-all' for the DefaultCacheBehavior or for the CacheBehaviors.",
        ),
    },
    PublishedConfigControl {
        rule: "CW_LOGGROUP_RETENTION_PERIOD_CHECK",
        identifier: "br8f3rbgtez3tn85jjem3nom",
        designators: &["CONFIG.LOGS.DT.2"],
        release_time: 1_594_166_400,
        governed_resources: &["AWS::Logs::LogGroup"],
        parameter_requirement_summary: "OPTIONAL",
        description: None,
    },
    PublishedConfigControl {
        rule: "EC2_INSTANCE_MANAGED_BY_SSM",
        identifier: "4umpryrg5l61yhv1ixcdou0ma",
        designators: &["CONFIG.EC2.DT.25"],
        release_time: 1_534_809_600,
        governed_resources: &["AWS::EC2::Instance"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
    PublishedConfigControl {
        rule: "EIP_ATTACHED",
        identifier: "91sn66egshnk7jeyn0k6p5z8q",
        designators: &["CONFIG.EC2.DT.18"],
        release_time: 1_451_606_400,
        governed_resources: &["AWS::EC2::EIP"],
        parameter_requirement_summary: "NONE",
        description: None,
    },
];

/// A page is the catalog's own records: the control an `Implementations.Identifiers`
/// filter selects is served under the catalog's published ARN identifier, with the
/// designators, release instant and governed resource types the catalog publishes and the
/// implementing rule's own published description — nothing minted and nothing re-worded.
#[tokio::test]
async fn a_filtered_page_serves_the_catalogs_own_published_config_records() {
    let emulator = Emulator::new();
    let published = catalog(&emulator).await;
    let mut identifier_lengths: BTreeSet<usize> = BTreeSet::new();
    let mut summaries_seen: BTreeSet<&str> = BTreeSet::new();

    for row in PUBLISHED_CONFIG_CONTROLS {
        let case = row.rule;
        let expected_arn = format!("arn:aws:controlcatalog:::control/{}", row.identifier);
        let selected = drain(
            &emulator,
            "/list-controls",
            "Controls",
            None,
            &identifier_filter(row.rule),
        )
        .await;
        let arns: Vec<&str> = selected
            .iter()
            .filter_map(|control| control["Arn"].as_str())
            .collect();
        assert_eq!(
            arns,
            vec![expected_arn.as_str()],
            "case {case}: expected the catalog's own control {expected_arn}, got {arns:?}"
        );

        let control = &selected[0];
        assert_eq!(
            strings(control, "Aliases"),
            row.designators,
            "case {case}: expected the published designators {:?}, got {:?}",
            row.designators,
            strings(control, "Aliases")
        );
        assert_eq!(
            control["CreateTime"].as_f64(),
            Some(row.release_time as f64),
            "case {case}: expected the published release instant {}, got {:?}",
            row.release_time,
            control["CreateTime"]
        );
        assert_eq!(
            strings(control, "GovernedResources"),
            row.governed_resources,
            "case {case}: expected the published governed resource types {:?}, got {:?}",
            row.governed_resources,
            strings(control, "GovernedResources")
        );
        assert_eq!(
            control["ParameterRequirementSummary"].as_str(),
            Some(row.parameter_requirement_summary),
            "case {case}: expected ParameterRequirementSummary {}, got {:?}",
            row.parameter_requirement_summary,
            control["ParameterRequirementSummary"]
        );

        // The published description is the implementing rule's own text, whose first
        // sentence is the control's published name — a paraphrase of the row would drop
        // or re-word it.
        let name = control["Name"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a control carries its name"));
        let description = control["Description"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a control carries its description"));
        assert!(
            description.starts_with(name) && description.len() > name.len(),
            "case {case}: expected a description opening with the published name {name:?}, \
             got {description:?}"
        );
        if let Some(expected) = row.description {
            assert_eq!(
                description, expected,
                "case {case}: expected the catalog's published description {expected:?}, \
                 got {description:?}"
            );
        }

        // The same record, read back by the ARN a client harvested from the page.
        let read_back = emulator
            .ok(
                "/get-control",
                &format!(r#"{{"ControlArn":"{expected_arn}"}}"#),
            )
            .await;
        for member in ["Arn", "Name", "Description", "CreateTime"] {
            assert_eq!(
                read_back[member], control[member],
                "case {case}: GetControl and ListControls must report one {member}, got \
                 {:?} and {:?}",
                read_back[member], control[member]
            );
        }
        assert!(
            published.contains_key(&expected_arn),
            "case {case}: the unfiltered listing must publish {expected_arn} too"
        );

        identifier_lengths.insert(row.identifier.chars().count());
        summaries_seen.insert(row.parameter_requirement_summary);
    }

    // The table spans what the rule generalises over rather than one shape of row: the
    // identifier is opaque published content of the catalog's own length, and the
    // parameter summary follows the implementing rule's parameters.
    assert!(
        identifier_lengths.len() > 1,
        "case table: the rows must span more than one published identifier length, saw \
         {identifier_lengths:?}"
    );
    for summary in ["NONE", "OPTIONAL"] {
        assert!(
            summaries_seen.contains(summary),
            "case table: the rows must span the {summary} parameter summary, saw \
             {summaries_seen:?}"
        );
    }
}

/// The published display text of one control the catalog publishes over an AWS Config
/// managed rule.
///
/// Source: the implementing AWS Config managed rule's own published title and description,
/// which is the text the catalog publishes for such a control, with the severity the
/// catalog classifies it at. `name` is the published display name and `description` the
/// published description, each reproduced whole: neither is a summary of the row nor a
/// paraphrase of the implementing service's current documentation prose. The published
/// IDENTITY of these controls — the opaque identifier, the designators, the release
/// instant — is pinned by [`PUBLISHED_CONFIG_CONTROLS`] above rather than re-listed here,
/// so a row is located in the page by the rule that implements it.
struct PublishedConfigText {
    /// The implementing rule's identifier, which is what `Implementation.Identifier`
    /// reports and an `Implementations.Identifiers` filter names.
    rule: &'static str,
    name: &'static str,
    description: &'static str,
    severity: &'static str,
}

/// Published Config-implemented controls, spanning what the rule below generalises over:
/// the two leading clauses the published catalog text uses ("Checks if …" and "Checks
/// whether …"), a description of one sentence against ones of two and three, a description
/// that names the rule's optional parameters against ones that do not, a description that
/// quotes a numeric threshold, and both severities these rows carry.
const PUBLISHED_CONFIG_TEXT: &[PublishedConfigText] = &[
    PublishedConfigText {
        rule: "ACM_CERTIFICATE_RSA_CHECK",
        name: "Checks if RSA certificates managed by AWS Certificate Manager (ACM) have a \
               key length of at least '2048' bits",
        description: "Checks if RSA certificates managed by AWS Certificate Manager (ACM) \
                      have a key length of at least '2048' bits. The rule is NON_COMPLIANT \
                      if the minimum key length is less than 2048 bits.",
        severity: "HIGH",
    },
    PublishedConfigText {
        rule: "ACM_CERTIFICATE_EXPIRATION_CHECK",
        name: "Checks whether ACM Certificates in your account are marked for expiration \
               within the specified number of days",
        description: "Checks whether ACM Certificates in your account are marked for \
                      expiration within the specified number of days. Certificates \
                      provided by ACM are automatically renewed. ACM does not \
                      automatically renew certificates that you import.",
        severity: "MEDIUM",
    },
    PublishedConfigText {
        rule: "ACM_CERTIFICATE_TRANSPARENT_LOGGING_ENABLED",
        name: "Checks if AWS Certificate Manager certificates have certificate \
               transparency logging enabled",
        description: "Checks if AWS Certificate Manager certificates have certificate \
                      transparency logging enabled. The rule is NON_COMPLIANT if \
                      CertificateTransparencyLoggingPreference is explicitly set \
                      DISABLED.",
        severity: "MEDIUM",
    },
    PublishedConfigText {
        rule: "ELB_LOGGING_ENABLED",
        name: "Checks whether the Application Load Balancers and the Classic Load \
               Balancers have logging enabled",
        description: "Checks whether the Application Load Balancers and the Classic Load \
                      Balancers have logging enabled.",
        severity: "MEDIUM",
    },
    PublishedConfigText {
        rule: "SNS_ENCRYPTED_KMS",
        name: "Checks if SNS topics are encrypted with AWS Key Management Service (AWS \
               KMS)",
        description: "Checks if SNS topics are encrypted with AWS Key Management Service \
                      (AWS KMS). The rule is NON_COMPLIANT if an SNS topic is not \
                      encrypted with AWS KMS. Optionally, specify the key ARNs, the alias \
                      ARNs, the alias name, or the key IDs for the rule to check.",
        severity: "MEDIUM",
    },
    PublishedConfigText {
        rule: "REDSHIFT_REQUIRE_TLS_SSL",
        name: "Checks if Amazon Redshift clusters require TLS/SSL encryption to connect \
               to SQL clients",
        description: "Checks if Amazon Redshift clusters require TLS/SSL encryption to \
                      connect to SQL clients. The rule is NON_COMPLIANT if any Amazon \
                      Redshift cluster has parameter require_SSL not set to true.",
        severity: "MEDIUM",
    },
    PublishedConfigText {
        rule: "VPC_DEFAULT_SECURITY_GROUP_CLOSED",
        name: "Checks if the default security group of any Amazon Virtual Private Cloud \
               (Amazon VPC) does not allow inbound or outbound traffic",
        description: "Checks if the default security group of any Amazon Virtual Private \
                      Cloud (Amazon VPC) does not allow inbound or outbound traffic. The \
                      rule is NON_COMPLIANT if the default security group has one or more \
                      inbound or outbound traffic rules.",
        severity: "HIGH",
    },
];

/// A control the catalog publishes is CARRIED by the page its implementation type selects,
/// under its published identity and with its published display text: the walk of the
/// `AWS::Config::ConfigRule` page holds every row below, each reporting the published
/// `Name` and `Description` whole — no row is absent from the page and no row's text is
/// re-worded, abridged or extended.
#[tokio::test]
async fn the_config_rule_page_carries_every_published_row_with_its_published_text() {
    let emulator = Emulator::new();
    let page = drain(
        &emulator,
        "/list-controls",
        "Controls",
        None,
        &type_filter(CONFIG_RULE),
    )
    .await;
    let mut leading_clauses: BTreeSet<&str> = BTreeSet::new();
    let mut severities_seen: BTreeSet<&str> = BTreeSet::new();
    let mut sentence_counts: BTreeSet<usize> = BTreeSet::new();

    for row in PUBLISHED_CONFIG_TEXT {
        let case = row.rule;
        // The row is located by the rule that implements it, so this test pins the
        // published TEXT the page carries and leaves the published identity to the table
        // above.
        let carried: Vec<&Value> = page
            .iter()
            .filter(|control| {
                control["Implementation"]["Identifier"].as_str() == Some(row.rule)
            })
            .collect();
        assert_eq!(
            carried.len(),
            1,
            "case {case}: expected the {CONFIG_RULE} page to carry the one control the \
             catalog publishes over this rule, got {carried:?} among its {} control(s)",
            page.len()
        );
        let control = carried[0];

        assert_eq!(
            control["Name"].as_str(),
            Some(row.name),
            "case {case}: expected the published name {:?}, got {:?}",
            row.name,
            control["Name"]
        );
        assert_eq!(
            control["Description"].as_str(),
            Some(row.description),
            "case {case}: expected the published description {:?}, got {:?}",
            row.description,
            control["Description"]
        );
        assert_eq!(
            control["Severity"].as_str(),
            Some(row.severity),
            "case {case}: expected the published severity {}, got {:?}",
            row.severity,
            control["Severity"]
        );

        leading_clauses.insert(if row.name.starts_with("Checks if") {
            "Checks if"
        } else {
            "Checks whether"
        });
        severities_seen.insert(row.severity);
        sentence_counts.insert(row.description.split(". ").count());
    }

    // The rows span what the rule generalises over rather than one shape of published
    // text: both leading clauses, both severities, and descriptions of one, two and three
    // sentences.
    assert_eq!(
        leading_clauses.len(),
        2,
        "case table: the rows must span both published leading clauses, saw \
         {leading_clauses:?}"
    );
    assert_eq!(
        severities_seen.len(),
        2,
        "case table: the rows must span more than one published severity, saw \
         {severities_seen:?}"
    );
    assert!(
        sentence_counts.len() >= 3,
        "case table: the rows must span descriptions of differing sentence counts, saw \
         {sentence_counts:?}"
    );
}

/// One implementation the catalog publishes a control over, with what the published
/// control reports about the resources it governs and the parameters a caller supplies
/// when enabling it.
///
/// Source: the implementing AWS Config managed rule's identifier — what
/// `Implementation.Identifier` reports and an `Implementations.Identifiers` filter names —
/// the CloudFormation resource types the rule evaluates, which is what the control
/// publishes as `GovernedResources` ("[a] list of Amazon Web Services resource types that
/// are governed by this control"; "If GovernedResources cannot be represented by available
/// resource types, it's returned as an empty list"), and the rule's own input parameters,
/// which a control an AWS Config managed rule implements publishes and whose presence is
/// what its `ParameterRequirementSummary` summarises
/// (`smithy_query(query="shape", shape="ControlSummary")`).
struct PublishedImplementation {
    rule: &'static str,
    governed_resources: &'static [&'static str],
    parameter_requirement_summary: &'static str,
    /// The `ControlSeverity` the catalog classifies the control at.
    severity: &'static str,
    /// `GLOBAL` for a control whose implementing surface is global, which therefore
    /// reports no deployable Region, `REGIONAL` otherwise — `ControlScope`, read back
    /// through `GetControl`'s `RegionConfiguration`.
    scope: &'static str,
}

/// Implementations the catalog publishes a control over, spanning what the rule below
/// generalises over rather than one shape of row: the governing service (certificates,
/// private certificate authorities, block storage, Kubernetes clusters, API stages, model
/// endpoints, notebook instances, backup recovery points, secrets, keys, load balancers,
/// distributions, search domains, query workgroups, caches, streams, brokers, data
/// warehouses, subnets, internet gateways, buckets, functions, databases, replication
/// instances, automation documents, big-data clusters, trails, web ACLs, log groups,
/// instances, volumes, network interfaces, addresses, users, roles, groups and policies),
/// a governed-resource list of none against one and three, both parameter summaries a
/// Config-implemented control can carry, and both control scopes.
///
/// Source: the published AWS Config managed rule identifiers themselves. None of these is
/// an implementation the suite's other tables name, so the rule is asserted beyond the
/// rows those pin.
const PUBLISHED_IMPLEMENTATION_INVENTORY: &[PublishedImplementation] = &[
    PublishedImplementation {
        rule: "ACM_CERTIFICATE_TRANSPARENT_LOGGING_ENABLED",
        governed_resources: &["AWS::CertificateManager::Certificate"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // An account-level setting, which no available resource type represents.
        rule: "EC2_EBS_ENCRYPTION_BY_DEFAULT",
        governed_resources: &[],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EKS_SECRETS_ENCRYPTED",
        governed_resources: &["AWS::EKS::Cluster"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "API_GW_CACHE_ENABLED_AND_ENCRYPTED",
        governed_resources: &["AWS::ApiGateway::Stage"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "API_GW_SSL_ENABLED",
        governed_resources: &["AWS::ApiGateway::Stage"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SAGEMAKER_ENDPOINT_CONFIGURATION_KMS_KEY_CONFIGURED",
        governed_resources: &["AWS::SageMaker::EndpointConfig"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "BACKUP_RECOVERY_POINT_ENCRYPTED",
        governed_resources: &["AWS::Backup::RecoveryPoint"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SECRETSMANAGER_USING_CMK",
        governed_resources: &["AWS::SecretsManager::Secret"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SECRETSMANAGER_SECRET_UNUSED",
        governed_resources: &["AWS::SecretsManager::Secret"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "KMS_CMK_NOT_SCHEDULED_FOR_DELETION",
        governed_resources: &["AWS::KMS::Key"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "CRITICAL",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "ALB_HTTP_TO_HTTPS_REDIRECTION_CHECK",
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // A distribution is a global resource, so its control deploys to no Region of its
        // own.
        rule: "CLOUDFRONT_VIEWER_POLICY_HTTPS",
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "CLOUDFRONT_DEFAULT_ROOT_OBJECT_CONFIGURED",
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "CLOUDFRONT_ACCESSLOGS_ENABLED",
        governed_resources: &["AWS::CloudFront::Distribution"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "OPENSEARCH_NODE_TO_NODE_ENCRYPTION_CHECK",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "OPENSEARCH_IN_VPC_ONLY",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SUBNET_AUTO_ASSIGN_PUBLIC_IP_DISABLED",
        governed_resources: &["AWS::EC2::Subnet"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "INTERNET_GATEWAY_AUTHORIZED_VPC_ONLY",
        governed_resources: &["AWS::EC2::InternetGateway"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "S3_BUCKET_ACL_PROHIBITED",
        governed_resources: &["AWS::S3::Bucket"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "LAMBDA_INSIDE_VPC",
        governed_resources: &["AWS::Lambda::Function"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "RDS_LOGGING_ENABLED",
        governed_resources: &["AWS::RDS::DBInstance"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "RDS_MULTI_AZ_SUPPORT",
        governed_resources: &["AWS::RDS::DBInstance"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "CLOUD_TRAIL_ENCRYPTION_ENABLED",
        governed_resources: &["AWS::CloudTrail::Trail"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "CW_LOGGROUP_RETENTION_PERIOD_CHECK",
        governed_resources: &["AWS::Logs::LogGroup"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EC2_INSTANCE_MANAGED_BY_SSM",
        governed_resources: &["AWS::EC2::Instance"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EC2_SECURITY_GROUP_ATTACHED_TO_ENI",
        governed_resources: &["AWS::EC2::SecurityGroup"],
        parameter_requirement_summary: "NONE",
        severity: "LOW",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EIP_ATTACHED",
        governed_resources: &["AWS::EC2::EIP"],
        parameter_requirement_summary: "NONE",
        severity: "LOW",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // IAM is a global service, so its controls deploy to no Region of their own.
        rule: "IAM_USER_NO_POLICIES_CHECK",
        governed_resources: &["AWS::IAM::User"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "ALB_WAF_ENABLED",
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    // Data protection: the services that hold data, and the ones that carry it.
    PublishedImplementation {
        rule: "ATHENA_WORKGROUP_ENCRYPTED_AT_REST",
        governed_resources: &["AWS::Athena::WorkGroup"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "DAX_ENCRYPTION_ENABLED",
        governed_resources: &["AWS::DAX::Cluster"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "KINESIS_STREAM_ENCRYPTED",
        governed_resources: &["AWS::Kinesis::Stream"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "ELASTICACHE_REPL_GRP_ENCRYPTED_AT_REST",
        governed_resources: &["AWS::ElastiCache::ReplicationGroup"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "ELASTICACHE_REPL_GRP_ENCRYPTED_IN_TRANSIT",
        governed_resources: &["AWS::ElastiCache::ReplicationGroup"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "REDSHIFT_CLUSTER_KMS_ENABLED",
        governed_resources: &["AWS::Redshift::Cluster"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "S3_DEFAULT_ENCRYPTION_KMS",
        governed_resources: &["AWS::S3::Bucket"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SAGEMAKER_NOTEBOOK_INSTANCE_KMS_KEY_CONFIGURED",
        governed_resources: &["AWS::SageMaker::NotebookInstance"],
        // The rule takes the keys a notebook instance's storage volume may be encrypted
        // with as its input parameter, as the rule over endpoint configurations does.
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "MSK_IN_CLUSTER_NODE_REQUIRE_TLS",
        governed_resources: &["AWS::MSK::Cluster"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "OPENSEARCH_HTTPS_REQUIRED",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    // Access exposure: what is reachable, which ports are open, and how wide a grant is.
    PublishedImplementation {
        rule: "S3_BUCKET_LEVEL_PUBLIC_ACCESS_PROHIBITED",
        governed_resources: &["AWS::S3::Bucket"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EMR_MASTER_NO_PUBLIC_IP",
        governed_resources: &["AWS::EMR::Cluster"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "DMS_REPLICATION_NOT_PUBLIC",
        governed_resources: &["AWS::DMS::ReplicationInstance"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "SSM_DOCUMENT_NOT_PUBLIC",
        governed_resources: &["AWS::SSM::Document"],
        parameter_requirement_summary: "NONE",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "VPC_SG_OPEN_ONLY_TO_AUTHORIZED_PORTS",
        governed_resources: &["AWS::EC2::SecurityGroup"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // The root user's own credentials, which no available resource type represents;
        // the root user is global, so the control deploys to no Region of its own.
        rule: "ROOT_ACCOUNT_MFA_ENABLED",
        governed_resources: &[],
        parameter_requirement_summary: "NONE",
        severity: "CRITICAL",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "IAM_NO_INLINE_POLICY_CHECK",
        governed_resources: &["AWS::IAM::User", "AWS::IAM::Role", "AWS::IAM::Group"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "GLOBAL",
    },
    PublishedImplementation {
        rule: "IAM_POLICY_NO_STATEMENTS_WITH_FULL_ACCESS",
        governed_resources: &["AWS::IAM::Policy"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "GLOBAL",
    },
    // Observability: what a service delivers for review, what reads it, and what is
    // deployed at all.
    PublishedImplementation {
        rule: "CLOUDTRAIL_S3_DATAEVENTS_ENABLED",
        governed_resources: &["AWS::CloudTrail::Trail"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "REDSHIFT_CLUSTER_AUDIT_LOGGING_ENABLED",
        governed_resources: &["AWS::Redshift::Cluster"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "OPENSEARCH_LOGS_TO_CLOUDWATCH",
        governed_resources: &["AWS::OpenSearchService::Domain"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "WAFV2_LOGGING_ENABLED",
        governed_resources: &["AWS::WAFv2::WebACL"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EKS_CLUSTER_LOGGING_ENABLED",
        governed_resources: &["AWS::EKS::Cluster"],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // Whether the account has Security Hub enabled, which no available resource type
        // represents.
        rule: "SECURITYHUB_ENABLED",
        governed_resources: &[],
        parameter_requirement_summary: "NONE",
        severity: "MEDIUM",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        // The account's own GuardDuty findings, which no available resource type
        // represents.
        rule: "GUARDDUTY_NON_ARCHIVED_FINDINGS",
        governed_resources: &[],
        parameter_requirement_summary: "OPTIONAL",
        severity: "HIGH",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "EC2_VOLUME_INUSE_CHECK",
        governed_resources: &["AWS::EC2::Volume"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "LOW",
        scope: "REGIONAL",
    },
    PublishedImplementation {
        rule: "RDS_ENHANCED_MONITORING_ENABLED",
        governed_resources: &["AWS::RDS::DBInstance"],
        parameter_requirement_summary: "OPTIONAL",
        severity: "LOW",
        scope: "REGIONAL",
    },
];

/// Implementation identifiers the catalog publishes NO control over, so the other side of
/// the rule can be read too: a made-up identifier, an AWS Config managed rule this catalog
/// publishes no control for, a published identifier with one character missing, and a
/// published identifier in the wrong case — an identifier is matched as published, not
/// matched loosely.
const UNPUBLISHED_IMPLEMENTATIONS: &[&str] = &[
    "NOT_A_PUBLISHED_IMPLEMENTATION",
    "RDS_CLUSTER_IAM_AUTHENTICATION_ENABLED",
    "ACM_CERTIFICATE_TRANSPARENT_LOGGING_ENABLE",
    "s3_bucket_acl_prohibited",
];

/// A filter that names a published implementation answers with the published control rows
/// that match it, never with an empty page: each row is carried by the
/// `Implementations.Identifiers` page at every page size, by the page its implementation
/// TYPE selects, and by the unfiltered catalog, and reads back under its own ARN through
/// `GetControl`. The other side of the rule holds too: a filter that names an
/// implementation the catalog publishes nothing over answers with an empty page and no
/// `NextToken`.
#[tokio::test]
async fn a_filter_naming_a_published_implementation_answers_with_its_control_rows() {
    let emulator = Emulator::new();
    let published = catalog(&emulator).await;
    let config_page = by_arn(
        drain(
            &emulator,
            "/list-controls",
            "Controls",
            None,
            &type_filter(CONFIG_RULE),
        )
        .await,
    );

    let mut governed_resource_counts: BTreeSet<usize> = BTreeSet::new();
    let mut summaries_seen: BTreeSet<&str> = BTreeSet::new();
    let mut scopes_seen: BTreeSet<&str> = BTreeSet::new();
    let mut severities_seen: BTreeSet<String> = BTreeSet::new();
    let mut governing_services: BTreeSet<String> = BTreeSet::new();

    for row in PUBLISHED_IMPLEMENTATION_INVENTORY {
        let body = identifier_filter(row.rule);
        let mut per_page_size: Vec<(Option<u32>, Vec<Value>)> = Vec::new();

        for page_size in PAGE_SIZES {
            let case = format!("{} maxResults={page_size:?}", row.rule);
            let selected = drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            assert!(
                !selected.is_empty(),
                "case {case}: the catalog publishes a control over this implementation, so \
                 the page must carry it, got an empty Controls list"
            );
            per_page_size.push((page_size, by_arn(selected)));
        }

        // The page size decides how the selected set is walked, never how much of it the
        // walk reaches.
        let (first_size, selected) = &per_page_size[0];
        for (page_size, walked) in &per_page_size[1..] {
            assert_eq!(
                walked, selected,
                "case {} maxResults={page_size:?}: expected the same control(s) the walk \
                 at maxResults={first_size:?} reached, got {walked:?}",
                row.rule
            );
        }

        for control in selected {
            let case = format!("{} {}", row.rule, control["Arn"]);
            let arn = control["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a control carries its ARN"));
            assert_eq!(
                (
                    control["Implementation"]["Type"].as_str(),
                    control["Implementation"]["Identifier"].as_str(),
                ),
                (Some(CONFIG_RULE), Some(row.rule)),
                "case {case}: expected the implementing surface {CONFIG_RULE}/{}, got {:?}",
                row.rule,
                control["Implementation"]
            );
            assert_eq!(
                strings(control, "GovernedResources"),
                row.governed_resources,
                "case {case}: expected the published governed resource types {:?}, got {:?}",
                row.governed_resources,
                strings(control, "GovernedResources")
            );
            assert_eq!(
                control["ParameterRequirementSummary"].as_str(),
                Some(row.parameter_requirement_summary),
                "case {case}: expected ParameterRequirementSummary {}, got {:?}",
                row.parameter_requirement_summary,
                control["ParameterRequirementSummary"]
            );
            let name = control["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a control carries its name"));
            let description = control["Description"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a control carries its description"));
            // Whose text it is follows from the surface that PUBLISHES the control: a
            // control published under a `CONFIG.…` designator carries the implementing
            // rule's own text, whose first sentence is the control's published name, while
            // one Control Tower publishes (an `AWS-GR_…` designator) carries Control
            // Tower's own description of the governance it provides, which need not
            // restate the name.
            let control_tower_published = strings(control, "Aliases")
                .iter()
                .any(|alias| alias.starts_with("AWS-GR_"));
            if control_tower_published {
                assert!(
                    !description.is_empty(),
                    "case {case}: expected the description Control Tower publishes for \
                     this control, got {description:?}"
                );
            } else {
                assert!(
                    description.starts_with(name) && description.len() > name.len(),
                    "case {case}: expected a description opening with the published name \
                     {name:?}, got {description:?}"
                );
            }
            let severity = control["Severity"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a control carries its severity"));
            assert_eq!(
                severity, row.severity,
                "case {case}: expected the published severity {}, got {severity}",
                row.severity
            );

            // The same row is in the page its implementation TYPE selects and in the
            // unfiltered catalog: a filter narrows the catalog, it does not hold rows of
            // its own.
            assert!(
                config_page
                    .iter()
                    .any(|carried| carried["Arn"].as_str() == Some(arn)),
                "case {case}: the {CONFIG_RULE} page must carry this control too"
            );
            assert!(
                published.contains_key(arn),
                "case {case}: the unfiltered listing must publish {arn} too"
            );

            // A client that harvested the ARN reads the control back by it, and the
            // record it reads is the one the page projected.
            let read_back = emulator
                .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                .await;
            for member in ["Arn", "Name", "Description", "Severity", "CreateTime"] {
                assert_eq!(
                    read_back[member], control[member],
                    "case {case}: GetControl and ListControls must report one {member}, \
                     got {:?} and {:?}",
                    read_back[member], control[member]
                );
            }
            assert_eq!(
                read_back["RegionConfiguration"]["Scope"].as_str(),
                Some(row.scope),
                "case {case}: expected the published scope {}, got {:?}",
                row.scope,
                read_back["RegionConfiguration"]
            );
            let deployable = strings(&read_back["RegionConfiguration"], "DeployableRegions");
            assert_eq!(
                deployable.is_empty(),
                row.scope == "GLOBAL",
                "case {case}: a GLOBAL control reports no deployable Region and a REGIONAL \
                 one reports the Regions it deploys to, got {deployable:?}"
            );

            severities_seen.insert(severity.to_string());
            for resource in strings(control, "GovernedResources") {
                if let Some(service) = resource.split("::").nth(1) {
                    governing_services.insert(service.to_string());
                }
            }
        }

        governed_resource_counts.insert(row.governed_resources.len());
        summaries_seen.insert(row.parameter_requirement_summary);
        scopes_seen.insert(row.scope);
    }

    for rule in UNPUBLISHED_IMPLEMENTATIONS {
        let page = emulator.ok("/list-controls", &identifier_filter(rule)).await;
        let selected = page
            .get("Controls")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {rule}: the response carries a Controls list"));
        assert!(
            selected.is_empty(),
            "case {rule}: the catalog publishes no control over this implementation, so \
             the page is empty, got {selected:?}"
        );
        assert!(
            page.get("NextToken").is_none(),
            "case {rule}: an empty page carries no NextToken, got {page:?}"
        );
    }

    // The rows span what the rule generalises over rather than one shape of row.
    assert!(
        governed_resource_counts.len() > 1,
        "case table: the rows must span a control that governs no representable resource \
         type and one that governs a type, saw {governed_resource_counts:?}"
    );
    for summary in ["NONE", "OPTIONAL"] {
        assert!(
            summaries_seen.contains(summary),
            "case table: the rows must span the {summary} parameter summary, saw \
             {summaries_seen:?}"
        );
    }
    assert_eq!(
        scopes_seen.len(),
        2,
        "case table: the rows must span both control scopes, saw {scopes_seen:?}"
    );
    assert!(
        severities_seen.len() >= 3,
        "case table: the rows must span more than two published severities, saw \
         {severities_seen:?}"
    );
    for severity in &severities_seen {
        assert!(
            MODELED_SEVERITIES.contains(&severity.as_str()),
            "case table: a row pins the severity {severity}, which the modeled \
             ControlSeverity does not admit ({MODELED_SEVERITIES:?})"
        );
    }
    assert!(
        governing_services.len() >= 10,
        "case table: the rows must span the services the catalog governs with AWS Config \
         managed rules, saw {governing_services:?}"
    );
}

/// A published catalog designator and the AWS Config managed rule whose control the
/// catalog publishes under it.
///
/// Source: the catalog's own published designators, each a "human-readable designator"
/// that a client holds instead of an ARN (`smithy_query(query="doc", shape="ControlSummary",
/// member="Aliases")`). The rows span the designators of six services, both numbers
/// published under one service's hyphenated segment (`CONFIG.ACM-PCA.DT.1` and `.DT.2`) and
/// a segment with no hyphen, so the rule below is read off more than one designator.
const PUBLISHED_CONFIG_DESIGNATORS: &[(&str, &str)] = &[
    ("CONFIG.ACM-PCA.DT.1", "ACM_PCA_ROOT_CA_DISABLED"),
    ("CONFIG.ACM-PCA.DT.2", "ACMPCA_CERTIFICATE_AUTHORITY_TAGGED"),
    (
        "CONFIG.ACM.DT.2",
        "ACM_CERTIFICATE_TRANSPARENT_LOGGING_ENABLED",
    ),
    ("CONFIG.S3.DT.14", "S3_BUCKET_LOGGING_ENABLED"),
    ("CONFIG.CLOUDTRAIL.DT.10", "MULTI_REGION_CLOUD_TRAIL_ENABLED"),
    ("CONFIG.EC2.DT.49", "VPC_DEFAULT_SECURITY_GROUP_CLOSED"),
];

/// Designators of the published form that the catalog publishes no control under, so the
/// other side of the rule is read too: a number beyond the ones published for a service,
/// and a service segment no published control names.
const UNPUBLISHED_CONFIG_DESIGNATORS: &[&str] = &["CONFIG.ACM-PCA.DT.97", "CONFIG.NOSUCH.DT.1"];

/// A client that holds a published designator resolves it to a control by paging
/// `ListControls`: the catalog walk carries exactly one control under each published
/// designator, that control reports the implementing rule the catalog publishes the
/// designator for, the `Identifiers` filter the client narrows with next selects the same
/// control, and the ARN it carries reads back through `GetControl` still carrying the
/// designator. A designator the catalog publishes no control under resolves to nothing,
/// which is how a client learns a control it names does not exist.
#[tokio::test]
async fn a_published_designator_resolves_to_one_control_through_the_catalog_walk() {
    let emulator = Emulator::new();
    let published = catalog(&emulator).await;

    // The designator index a client builds as it pages the catalog.
    let mut owners: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (arn, control) in &published {
        for alias in strings(control, "Aliases") {
            owners.entry(alias).or_default().push(arn.clone());
        }
    }

    for (designator, rule) in PUBLISHED_CONFIG_DESIGNATORS {
        let carriers = owners.get(*designator).cloned().unwrap_or_default();
        assert_eq!(
            carriers.len(),
            1,
            "case {designator}: expected exactly one published control under this \
             designator, got {carriers:?}"
        );
        let arn = &carriers[0];
        let control = &published[arn];
        assert_eq!(
            (
                control["Implementation"]["Type"].as_str(),
                control["Implementation"]["Identifier"].as_str(),
            ),
            (Some(CONFIG_RULE), Some(*rule)),
            "case {designator}: expected the implementing surface {CONFIG_RULE}/{rule}, \
             got {:?}",
            control["Implementation"]
        );

        // The next call a client makes with what it resolved: the identifier filter, at
        // the smallest page size a walk can take, still carries that control.
        let selected = drain(
            &emulator,
            "/list-controls",
            "Controls",
            Some(1),
            &identifier_filter(rule),
        )
        .await;
        assert!(
            selected
                .iter()
                .any(|carried| carried["Arn"].as_str() == Some(arn.as_str())),
            "case {designator}: the {rule} page must carry {arn}, got {selected:?}"
        );

        let read_back = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        assert_eq!(
            read_back["Arn"].as_str(),
            Some(arn.as_str()),
            "case {designator}: GetControl must resolve the resolved ARN, got {read_back:?}"
        );
        assert!(
            strings(&read_back, "Aliases").contains(&(*designator).to_string()),
            "case {designator}: the control read back must still carry the designator, \
             got {:?}",
            strings(&read_back, "Aliases")
        );
    }

    for designator in UNPUBLISHED_CONFIG_DESIGNATORS {
        assert!(
            !owners.contains_key(*designator),
            "case {designator}: the catalog publishes no control under this designator, \
             got {:?}",
            owners.get(*designator)
        );
    }
}

/// One control the catalog publishes over an AWS Config managed rule that governs a load
/// balancer.
///
/// Source: the catalog's own published content for that control — the implementing rule's
/// identifier (what `Implementation.Identifier` reports and an `Implementations.Identifiers`
/// filter names), the `CONFIG.ELASTICLOADBALANCING.…` designator it is published under, the
/// opaque identifier its published ARN carries, the resource types it governs and the
/// parameter requirement its published parameter list summarises
/// (`smithy_query(query="shape", shape="ControlSummary",
/// model_path="services/service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/com-amazonaws-controlcatalog-controlcatalog.json")`).
struct PublishedLoadBalancerControl {
    rule: &'static str,
    designator: &'static str,
    identifier: &'static str,
    /// The instant the catalog publishes as the control's release time, in seconds since
    /// the Unix epoch: a property of the CONTROL, so controls the catalog released together
    /// carry one instant.
    release_time: i64,
    governed_resources: &'static [&'static str],
    parameter_requirement_summary: &'static str,
}

/// Every control the catalog publishes over the AWS Config managed rules that govern
/// Elastic Load Balancing — the whole published family, not the one row a recorded page
/// named.
///
/// The rows differ along what the rule below generalises over: the designator number the
/// catalog publishes the control under (1 through 16, so the family is not a contiguous
/// block), the load balancer generation the rule governs (Classic, Application / Network,
/// and one control governing both), governed-resource lists of one and of two types, the
/// length of the opaque identifier (24 and 25 characters), both parameter requirements a
/// Config-implemented control can summarise, and controls whose published release instant
/// this catalog records against one whose instant it does not.
const PUBLISHED_LOAD_BALANCER_CONTROLS: &[PublishedLoadBalancerControl] = &[
    PublishedLoadBalancerControl {
        rule: "ALB_WAF_ENABLED",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.1",
        identifier: "cbjkljv39xm9pnuitpntsm4xd",
        release_time: 1_594_166_400,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "OPTIONAL",
    },
    PublishedLoadBalancerControl {
        rule: "ELBV2_ACM_CERTIFICATE_REQUIRED",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.3",
        identifier: "aazzef7lptl5umta6690p6u5c",
        release_time: 1_594_771_200,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "OPTIONAL",
    },
    PublishedLoadBalancerControl {
        rule: "ALB_HTTP_DROP_INVALID_HEADER_ENABLED",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.5",
        identifier: "3zmcr7k70jd9p67y5h1gksa26",
        release_time: 1_594_166_400,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "NONE",
    },
    PublishedLoadBalancerControl {
        rule: "ALB_HTTP_TO_HTTPS_REDIRECTION_CHECK",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.8",
        identifier: "al4qqb9eufjozqgn8bbxxwg1p",
        release_time: 1_559_520_000,
        governed_resources: &["AWS::ElasticLoadBalancingV2::LoadBalancer"],
        parameter_requirement_summary: "NONE",
    },
    PublishedLoadBalancerControl {
        rule: "ELB_LOGGING_ENABLED",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.12",
        identifier: "8abhdcvu10syqrdyfgr2300px",
        release_time: 1_534_896_000,
        governed_resources: &[
            "AWS::ElasticLoadBalancing::LoadBalancer",
            "AWS::ElasticLoadBalancingV2::LoadBalancer",
        ],
        parameter_requirement_summary: "OPTIONAL",
    },
    PublishedLoadBalancerControl {
        rule: "ELB_TLS_HTTPS_LISTENERS_ONLY",
        designator: "CONFIG.ELASTICLOADBALANCING.DT.16",
        identifier: "7laz29268m0wkplaj7z2fxxl",
        release_time: 1_594_166_400,
        governed_resources: &["AWS::ElasticLoadBalancing::LoadBalancer"],
        parameter_requirement_summary: "NONE",
    },
];

/// The published control set a filter selects is enumerated WHOLE by the page walk: for
/// every control the catalog publishes over the AWS Config managed rules that govern a load
/// balancer, the `AWS::Config::ConfigRule` walk carries it under its published identity at
/// every page size, the `Identifiers` filter selects the same one control, the unfiltered
/// walk holds it too, and `GetControl` reads it back by the published ARN with the same
/// record. No page position of the walk is left unfilled and no published control is absent
/// from it.
#[tokio::test]
async fn the_published_load_balancer_control_family_is_enumerated_whole() {
    let emulator = Emulator::new();
    let unfiltered = catalog(&emulator).await;

    for page_size in PAGE_SIZES {
        let walked = drain(
            &emulator,
            "/list-controls",
            "Controls",
            page_size,
            &type_filter(CONFIG_RULE),
        )
        .await;

        for row in PUBLISHED_LOAD_BALANCER_CONTROLS {
            let case = format!("{} at page size {page_size:?}", row.rule);
            let expected_arn = catalog_arn(row.identifier);
            let carried: Vec<&Value> = walked
                .iter()
                .filter(|control| control["Arn"].as_str() == Some(expected_arn.as_str()))
                .collect();
            assert_eq!(
                carried.len(),
                1,
                "case {case}: expected the {CONFIG_RULE} walk to carry {expected_arn} once, \
                 got {carried:?} among its {} control(s)",
                walked.len()
            );
            let control = carried[0];

            assert_eq!(
                (
                    control["Implementation"]["Type"].as_str(),
                    control["Implementation"]["Identifier"].as_str(),
                ),
                (Some(CONFIG_RULE), Some(row.rule)),
                "case {case}: expected the implementing surface {CONFIG_RULE}/{}, got {:?}",
                row.rule,
                control["Implementation"]
            );
            assert_eq!(
                strings(control, "Aliases"),
                [row.designator],
                "case {case}: expected the published designator {}, got {:?}",
                row.designator,
                strings(control, "Aliases")
            );
            assert_eq!(
                strings(control, "GovernedResources"),
                row.governed_resources,
                "case {case}: expected the governed resource types {:?}, got {:?}",
                row.governed_resources,
                strings(control, "GovernedResources")
            );
            assert_eq!(
                strings(control, "GovernedProviders"),
                ["AWS"],
                "case {case}: expected the governing provider AWS, got {:?}",
                strings(control, "GovernedProviders")
            );
            assert_eq!(
                control["CreateTime"].as_f64(),
                Some(row.release_time as f64),
                "case {case}: expected the published release instant {}, got {:?}",
                row.release_time,
                control["CreateTime"]
            );
            assert_eq!(
                control["ParameterRequirementSummary"].as_str(),
                Some(row.parameter_requirement_summary),
                "case {case}: expected the parameter requirement {}, got {:?}",
                row.parameter_requirement_summary,
                control["ParameterRequirementSummary"]
            );
            assert!(
                unfiltered.contains_key(&expected_arn),
                "case {case}: the unfiltered walk must publish {expected_arn} too"
            );
        }
    }

    // What a client does with what it walked: narrow to the one rule, then read the
    // control back by the ARN the page carried.
    for row in PUBLISHED_LOAD_BALANCER_CONTROLS {
        let case = row.rule;
        let expected_arn = catalog_arn(row.identifier);
        let selected = drain(
            &emulator,
            "/list-controls",
            "Controls",
            Some(1),
            &identifier_filter(row.rule),
        )
        .await;
        let selected = by_arn(selected);
        assert_eq!(
            selected
                .iter()
                .map(|control| control["Arn"].as_str().unwrap_or_default())
                .collect::<Vec<&str>>(),
            vec![expected_arn.as_str()],
            "case {case}: expected the Identifiers filter to select the one published \
             control, got {selected:?}"
        );

        let read_back = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{expected_arn}"}}"#))
            .await;
        for member in ["Arn", "Name", "Description", "Severity", "CreateTime"] {
            assert_eq!(
                read_back[member], selected[0][member],
                "case {case}: GetControl and ListControls must report one {member}, got \
                 {:?} and {:?}",
                read_back[member], selected[0][member]
            );
        }
    }

    // The rows have to span what the rule generalises over for the assertions above not to
    // be read off one shape of published control.
    let generations: BTreeSet<&str> = PUBLISHED_LOAD_BALANCER_CONTROLS
        .iter()
        .flat_map(|row| row.governed_resources.iter().copied())
        .collect();
    let summaries: BTreeSet<&str> = PUBLISHED_LOAD_BALANCER_CONTROLS
        .iter()
        .map(|row| row.parameter_requirement_summary)
        .collect();
    let identifier_lengths: BTreeSet<usize> = PUBLISHED_LOAD_BALANCER_CONTROLS
        .iter()
        .map(|row| row.identifier.chars().count())
        .collect();
    let release_instants: BTreeSet<i64> = PUBLISHED_LOAD_BALANCER_CONTROLS
        .iter()
        .map(|row| row.release_time)
        .collect();
    assert_eq!(
        generations.len(),
        2,
        "case table: the rows must span both load balancer resource types, saw \
         {generations:?}"
    );
    assert_eq!(
        summaries.len(),
        2,
        "case table: the rows must span both parameter requirements a Config-implemented \
         control summarises, saw {summaries:?}"
    );
    assert!(
        identifier_lengths.len() >= 2,
        "case table: the rows must span the published identifier lengths the catalog \
         serves, saw {identifier_lengths:?}"
    );
    assert!(
        release_instants.len() < PUBLISHED_LOAD_BALANCER_CONTROLS.len(),
        "case table: the rows must include controls the catalog released together, which \
         therefore carry one instant, saw {release_instants:?}"
    );
    assert!(
        release_instants.len() >= 3,
        "case table: the rows must span more than one published release, saw \
         {release_instants:?}"
    );
}
