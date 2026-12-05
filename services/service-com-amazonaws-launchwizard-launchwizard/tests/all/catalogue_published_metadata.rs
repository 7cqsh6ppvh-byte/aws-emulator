// SPDX-License-Identifier: CC0-1.0

//! Cover for the CATALOGUE CONTENT the two read-only catalogue listings publish, driven
//! over HTTP through the same router the production emulator serves with.
//!
//! RULE: a catalogue read reports the catalogue the service publishes — the workload
//! listing carries one summary per published entry, in the catalogue's own publication
//! order, with every member the summary declares read off that entry (its name, its
//! display name, what it deploys, the document published for it, the team that publishes
//! it, its status and its account constraints); and a per-workload pattern listing carries
//! one summary per deployment pattern that entry publishes, under the pattern name, the
//! version and the display text the catalogue publishes it with. A name or a version a
//! client takes out of either listing therefore resolves in the next call of the discovery
//! flow, and the not-found refusal is reserved for a name the catalogue publishes nothing
//! under.
//!
//! The rows span the WHOLE catalogue rather than the one entry a report cites: the
//! applications Launch Wizard deploys itself and the AWS Solutions Library solutions it
//! deploys for their owners, which differ in who publishes them (one entry publishes no
//! owner at all), where they are documented, how many patterns they offer (two, three,
//! four, six and eight), the form
//! their pattern names take (`SapHanaHA`, `adAwsManagedNewVpc`, `SQLHAFCIONTAP`,
//! `ecs-deployment`, `ALB-ECS`, `RDGWNewVpc`) and the version line they are published at
//! (`1.0.0`, `1.0.27`, `1.0.30`, `1.1.0`, `8.1.1`, `4.3.0`).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::harness::{catalogue, walk_pages, Harness};

/// The routes the model binds the catalogue reads to.
const WORKLOADS_PATH: &str = "/listWorkloads";
/// See [`WORKLOADS_PATH`].
const PATTERNS_PATH: &str = "/listWorkloadDeploymentPatterns";
/// See [`WORKLOADS_PATH`].
const WORKLOAD_PATH: &str = "/getWorkload";
/// See [`WORKLOADS_PATH`].
const PATTERN_PATH: &str = "/getWorkloadDeploymentPattern";
/// See [`WORKLOADS_PATH`].
const VERSIONS_PATH: &str = "/listDeploymentPatternVersions";

/// The HTTP status and wire error code a name the catalogue publishes nothing under is
/// refused with (`ResourceNotFoundException`, `errorKind: client`, `httpError: 404`).
const NOT_FOUND: u16 = 404;
/// See [`NOT_FOUND`].
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// The `WorkloadStatus` and `WorkloadDeploymentPatternStatus` every published catalogue
/// entry is in (`smithy_query(query="shape", shape="WorkloadStatus,
/// WorkloadDeploymentPatternStatus")` — `ACTIVE` is the member a published entry carries).
const ACTIVE: &str = "ACTIVE";

/// One entry of the published catalogue: its `workloadName`, the display name it is
/// published under, what it deploys, the document published for it, the team that
/// publishes it (`None` for an entry the catalogue publishes no owner for), and the
/// version its deployment patterns are published at.
pub(crate) struct PublishedEntry {
    pub(crate) workload: &'static str,
    pub(crate) display_name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) documentation_url: &'static str,
    pub(crate) owner_display_name: Option<&'static str>,
    pub(crate) version: &'static str,
    /// One row per deployment pattern the entry publishes: its `deploymentPatternName`,
    /// its display name and its description.
    pub(crate) patterns: &'static [(&'static str, &'static str, &'static str)],
}

/// The catalogue the service publishes, in the order it publishes its entries in.
///
/// Source: the Launch Wizard catalogue these same two reads answer from — the entry names,
/// pattern names, version line and display text AWS publishes for each entry, which is
/// what `state::CATALOGUE` seeds. Every row is read here rather than written in the
/// assertions, so a value the catalogue changes is one line of this table, and
/// `crate::catalogue_entry_identity::published_patterns` projects the pattern-name half of
/// it for the suites that assert on names alone.
///
/// The ORDER of the rows is the catalogue's publication order, which is what the listing
/// reports and what it pages over — not `workloadName` order, which would put `SAP` ahead
/// of the solution entry it is published behind.
pub(crate) const PUBLISHED_CATALOGUE: &[PublishedEntry] = &[
    PublishedEntry {
        workload: "MicrosoftActiveDirectory",
        display_name: "Microsoft Active Directory",
        description: "AWS Launch Wizard for Active Directory guides you through sizing, \
                      configuration, and deployment of Microsoft Active Directory (AD) \
                      workloads on EC2.",
        documentation_url: "https://docs.aws.amazon.com/launchwizard/latest/userguide/\
                            launch-wizard-active-directory-landing.html",
        owner_display_name: Some("AWS Launch Wizard"),
        version: "1.0.0",
        patterns: &[
            (
                "adAwsManagedExistingVpc",
                "AWS Managed Microsoft AD - existing VPC",
                "Deploys AD DS with AWS Directory Service into existing AWS \
                 infrastructure.",
            ),
            (
                "adAwsManagedNewVpc",
                "AWS Managed Microsoft AD - new VPC",
                // Verbatim published text, AWS's own double space before "AD DS"
                // included: the catalogue's prose is data, so the whitespace in it is too.
                "Builds a new AWS environment (VPC and other components), deploys  AD DS \
                 with AWS Directory Service into this new VPC.",
            ),
            (
                "adOnPremiseExistingVpc",
                "Extend on-premises AD - existing VPC",
                "Deploys two Windows EC2 instances into existing AWS infrastructure.",
            ),
            (
                "adOnPremiseNewVpc",
                "Extend on-premises AD - new VPC",
                "Builds a new AWS environment (VPC and other components), deploys two \
                 Windows EC2 instances into this new VPC.",
            ),
            // UNVERIFIED, pending a recording of these two rows (see the rows' comments in
            // `state::CATALOGUE`): the recorded listing quotes the four rows above but
            // neither self-managed one, so these two are here so the whole entry is
            // asserted, not because the sentences are recorded ones.
            (
                "adSelfManagedExistingVpc",
                "Self-managed AD - existing VPC",
                "Deploys AD DS on two Windows EC2 instances into existing AWS \
                 infrastructure.",
            ),
            (
                "adSelfManagedNewVpc",
                "Self-managed AD - new VPC",
                "Builds a new AWS environment (VPC and other components), deploys AD DS \
                 on two Windows EC2 instances into this new VPC.",
            ),
        ],
    },
    PublishedEntry {
        workload: "SO0023",
        display_name: "Dynamic Image Transformation for Amazon CloudFront",
        description: "Dynamic Image Transformation for Amazon CloudFront is a solution to \
                      provide dynamic image handling to help you maintain high-quality \
                      images on your websites.",
        documentation_url: "https://docs.aws.amazon.com/solutions/latest/\
                            dynamic-image-transformation-for-amazon-cloudfront/\
                            solution-overview.html",
        owner_display_name: Some("AWS Specialist Engineering"),
        version: "8.1.1",
        patterns: &[
            // UNVERIFIED, pending a recording of this entry's pattern listing.
            (
                "ecs-deployment",
                "ECS architecture deployment",
                "Deploys the solution's image handler as a service on Amazon ECS behind \
                 Amazon CloudFront, so transformations are served from containers.",
            ),
            (
                "lambda-deployment",
                "Lambda architecture deployment",
                "Deploys the solution's image handler as an AWS Lambda function behind \
                 Amazon CloudFront, so transformations are served without compute to \
                 size.",
            ),
        ],
    },
    PublishedEntry {
        workload: "SAP",
        display_name: "SAP",
        description: "AWS Launch Wizard for SAP is a service that guides you through the \
                      sizing, configuration, and deployment of SAP applications on AWS.",
        documentation_url: "https://docs.aws.amazon.com/launchwizard/latest/userguide/\
                            launch-wizard-sap.html",
        // This entry publishes no owner at all: the member is per-entry catalogue
        // metadata, so an entry the catalogue names no owner for reports it by leaving it
        // out.
        owner_display_name: None,
        version: "1.0.27",
        patterns: &[
            (
                "SapHanaHA",
                "SAP HANA database cross AZ high availability deployment",
                "Deploy SAP HANA with high availability configured across two \
                 Availability Zones.",
            ),
            (
                "SapHanaMulti",
                "SAP HANA database multiple instances deployment",
                "Deploy SAP HANA in a multi-node, scale-out architecture.",
            ),
            (
                "SapHanaSingle",
                "SAP HANA database single instance deployment",
                "Deploy SAP HANA in a single-node, scale-up architecture.",
            ),
            (
                "SapNWOnAseMulti",
                "SAP Netweaver on SAP ASE database multiple instances deployment",
                "Deploy an SAP NetWeaver system in a distributed deployment model, which \
                 includes an ASCS/PAS server, single/multiple SAP ASE servers running \
                 SAP ASE databases, and multiple application servers.",
            ),
            (
                "SapNWOnAseSingle",
                "SAP NetWeaver on SAP ASE database single instance deployment",
                "Deploy an SAP application on the same Amazon EC2 instance as your SAP \
                 ASE Database.",
            ),
            (
                "SapNWOnHanaHA",
                "SAP NetWeaver on SAP HANA database cross AZ high availability deployment",
                "Deploy an SAP NetWeaver system in a high availability deployment model, \
                 which includes an ASCS/ERS cluster, an SAP HANA database cluster, and \
                 multiple application servers, across two Availability Zones.",
            ),
            (
                "SapNWOnHanaMulti",
                "SAP NetWeaver on SAP HANA database multiple instances deployment",
                "Deploy an SAP NetWeaver system in a distributed deployment model, which \
                 includes an ASCS/PAS server, single/multiple SAP HANA servers running \
                 SAP HANA databases, and multiple application servers.",
            ),
            (
                "SapNWOnHanaSingle",
                "SAP NetWeaver on SAP HANA database single instance deployment",
                "Deploy an SAP application on the same Amazon EC2 instance as your SAP \
                 HANA Database.",
            ),
        ],
    },
    PublishedEntry {
        workload: "SQL",
        display_name: "Microsoft SQL Server",
        description: "AWS Launch Wizard for SQL Server guides you through sizing, \
                      configuration, and deployment of Microsoft SQL Server workloads on \
                      EC2.",
        documentation_url: "https://docs.aws.amazon.com/launchwizard/latest/userguide/\
                            launch-wizard-sql.html",
        owner_display_name: Some("AWS Launch Wizard"),
        version: "1.0.30",
        patterns: &[
            (
                "SQLHAAlwaysOn",
                "SQL Server - Always On (AG) - Windows",
                "Builds a new AWS environment including VPC and other infrastructure \
                 components (optional), and then deploys SQL Server Always On \
                 Availability Groups (AG) across multiple Availability Zones on Windows \
                 instances.",
            ),
            (
                "SQLHAFCIONTAP",
                "SQL Server - FCI - FSx ONTAP",
                "Builds a new AWS environment including VPC and other infrastructure \
                 components (optional), and then deploys SQL Server using Windows Server \
                 Failover Clustering (WSFC) with FSx ONTAP storage options.",
            ),
            // UNVERIFIED, pending a recording of these two rows: the recorded listing
            // quotes the two Windows rows above.
            (
                "SQLHALinux",
                "SQL Server - Always On (AG) - SUSE Linux",
                "Builds a new AWS environment including VPC and other infrastructure \
                 components (optional), and then deploys SQL Server Always On \
                 Availability Groups (AG) across multiple Availability Zones on SUSE \
                 Linux Enterprise Server instances.",
            ),
            (
                "SQLHALinuxRhel",
                "SQL Server - Always On (AG) - Red Hat Linux",
                "Builds a new AWS environment including VPC and other infrastructure \
                 components (optional), and then deploys SQL Server Always On \
                 Availability Groups (AG) across multiple Availability Zones on Red Hat \
                 Enterprise Linux instances.",
            ),
        ],
    },
    PublishedEntry {
        workload: "SO0062",
        display_name: "Distributed Load Testing on AWS",
        description: "Distributed Load Testing on AWS is a solution to automate software \
                      applications testing at scale and at load to help you identify \
                      bottlenecks before you release your application.",
        documentation_url: "https://docs.aws.amazon.com/solutions/latest/\
                            distributed-load-testing-on-aws/solution-overview.html",
        owner_display_name: Some("AWS Specialist Engineering"),
        version: "4.3.0",
        patterns: &[
            (
                "ALB-ECS",
                "Distributed Load Testing - ALB Deployed Web Console (ECS)",
                "Deploys the load testing infrastructure behind an Application Load \
                 Balancer with ECS-hosted web console, suitable for environments \
                 requiring private network access without CloudFront.",
            ),
            (
                "Default",
                "Distributed Load Testing - CloudFront Deployed Web Console",
                "Deploys a fully serverless load testing infrastructure using Fargate \
                 containers for JMeter, K6, and Locust test frameworks and executes \
                 tests across AWS regions to simulate millions of users.",
            ),
            // UNVERIFIED, pending a recording of this row.
            (
                "Headless",
                "Distributed Load Testing - Headless",
                "Deploys the load testing infrastructure without a web console, for test \
                 runs driven entirely through the solution's API.",
            ),
        ],
    },
    PublishedEntry {
        workload: "RDGW",
        display_name: "Remote Desktop Gateway",
        description: "AWS Launch Wizard for Remote Desktop Gateway guides you through \
                      sizing, configuration, and deployment of Remote Desktop Gateway \
                      workloads on EC2.",
        // UNVERIFIED, pending a recording of this entry's published metadata: a page name
        // of the Launch Wizard user guide for this application, which no recording has
        // confirmed (see the row's comment in `state::CATALOGUE`). The row is here so the
        // whole catalogue is asserted, not because this address is a recorded one.
        documentation_url: "https://docs.aws.amazon.com/launchwizard/latest/userguide/\
                            launch-wizard-rdgw.html",
        owner_display_name: Some("AWS Launch Wizard"),
        version: "1.1.0",
        patterns: &[
            // The patterns of this entry differ only in the network they deploy into, so
            // each is published under the display name of that network — and the
            // existing-network one carries the blank description the catalogue publishes
            // for it rather than prose restating its display name.
            ("RDGWExistingVpc", "Existing VPC", " "),
            (
                "RDGWNewVpc",
                "New VPC",
                "Builds a new AWS environment (VPC and other components), and deploys \
                 Remote Desktop Gateway.",
            ),
        ],
    },
];

/// The `workloadDeploymentPatterns` the per-workload listing reports for `workload`.
async fn patterns_of(harness: &Harness, workload: &str) -> Vec<Value> {
    let body = harness
        .ok(workload, PATTERNS_PATH, json!({"workloadName": workload}))
        .await;
    body["workloadDeploymentPatterns"]
        .as_array()
        .unwrap_or_else(|| panic!("case {workload:?}: no workloadDeploymentPatterns: {body}"))
        .clone()
}

/// The `workloads` the catalogue listing reports, in the order it reports them.
async fn listed_entries(harness: &Harness) -> Vec<Value> {
    let body = harness.ok("listWorkloads", WORKLOADS_PATH, json!({})).await;
    body["workloads"]
        .as_array()
        .unwrap_or_else(|| panic!("ListWorkloads must report a workloads list: {body}"))
        .clone()
}

/// A string member of a reported record.
fn text(case: &str, record: &Value, member: &str) -> String {
    record[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {member} must be reported as text, got {record}"))
        .to_string()
}

#[tokio::test]
async fn the_listing_reports_every_published_entry_with_the_metadata_the_catalogue_publishes() {
    let harness = Harness::new();
    let listed = listed_entries(&harness).await;

    // One row per published entry, in publication order: the listing reports the whole
    // catalogue, in the catalogue's order, and nothing beside it.
    let reported: Vec<String> = listed
        .iter()
        .map(|summary| text("listWorkloads", summary, "workloadName"))
        .collect();
    let expected: Vec<String> = PUBLISHED_CATALOGUE
        .iter()
        .map(|entry| entry.workload.to_string())
        .collect();
    assert_eq!(
        reported, expected,
        "case \"listWorkloads\": expected the published catalogue in publication order \
         {expected:?}, got {reported:?}"
    );

    for (entry, summary) in PUBLISHED_CATALOGUE.iter().zip(&listed) {
        let case = entry.workload;
        for (member, published) in [
            ("workloadName", entry.workload),
            ("displayName", entry.display_name),
            ("description", entry.description),
            ("documentationUrl", entry.documentation_url),
            ("status", ACTIVE),
        ] {
            let got = text(case, summary, member);
            assert_eq!(
                got, published,
                "case {case:?}: expected {member} {published:?}, got {got:?}"
            );
        }
        // The owner is published per entry, and the catalogue names one for some entries
        // only: an entry it names no owner for reports the member by leaving it out,
        // rather than standing in the name of the team that publishes the entries that do
        // carry one.
        let reported_owner = summary.get("workloadOwnerDisplayName").and_then(Value::as_str);
        assert_eq!(
            reported_owner, entry.owner_display_name,
            "case {case:?}: expected workloadOwnerDisplayName {:?}, got {reported_owner:?}",
            entry.owner_display_name
        );
        // `accountConstraints`' list admits zero elements, so an entry no constraint
        // applies to reports it as the empty list rather than by leaving it out.
        assert_eq!(
            summary["accountConstraints"],
            json!([]),
            "case {case:?}: expected accountConstraints [], got {}",
            summary["accountConstraints"]
        );

        // One record behind both workload views: the entry's own read reports the same
        // metadata the listing carries, so a client that enumerated the catalogue and one
        // that read an entry render the same thing.
        let read = harness
            .ok(case, WORKLOAD_PATH, json!({"workloadName": entry.workload}))
            .await;
        let data = read["workload"].clone();
        for member in [
            "workloadName",
            "displayName",
            "description",
            "documentationUrl",
            "status",
        ] {
            assert_eq!(
                data[member], summary[member],
                "case {case:?}: the entry read's {member} must be the listing's, got {} vs {}",
                data[member], summary[member]
            );
        }
    }
}

#[tokio::test]
async fn the_listing_pages_the_catalogue_in_publication_order_at_every_page_size() {
    let harness = Harness::new();
    let expected: Vec<String> = PUBLISHED_CATALOGUE
        .iter()
        .map(|entry| entry.workload.to_string())
        .collect();

    // Rows differ along the page size the order has to survive: one entry at a time,
    // every size in between, the whole catalogue, and one past its end.
    for page_size in 1..=expected.len() + 1 {
        let case = format!("listWorkloads maxResults={page_size}");
        let paged = walk_pages(
            &harness,
            &case,
            WORKLOADS_PATH,
            &json!({}),
            "workloads",
            page_size,
        )
        .await;
        let reported: Vec<String> = paged
            .iter()
            .map(|summary| text(&case, summary, "workloadName"))
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the catalogue paged in publication order {expected:?}, \
             got {reported:?}"
        );
    }
}

#[tokio::test]
async fn every_entry_publishes_its_patterns_under_the_names_versions_and_text_it_publishes() {
    let harness = Harness::new();
    for entry in PUBLISHED_CATALOGUE {
        let summaries = patterns_of(&harness, entry.workload).await;
        let reported: Vec<String> = summaries
            .iter()
            .map(|summary| text(entry.workload, summary, "deploymentPatternName"))
            .collect();
        let expected: Vec<String> = entry
            .patterns
            .iter()
            .map(|(name, _, _)| (*name).to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected the entry's published pattern set {expected:?}, got \
             {reported:?}",
            entry.workload
        );

        for ((name, display_name, description), summary) in entry.patterns.iter().zip(&summaries) {
            let case = format!("{}/{name}", entry.workload);
            for (member, published) in [
                ("workloadName", entry.workload),
                ("deploymentPatternName", *name),
                ("displayName", *display_name),
                ("description", *description),
                // A pattern is published AT a version of its workload, so both version
                // members carry that entry's published version.
                ("workloadVersionName", entry.version),
                ("deploymentPatternVersionName", entry.version),
                ("status", ACTIVE),
            ] {
                let got = text(&case, summary, member);
                assert_eq!(
                    got, published,
                    "case {case:?}: expected {member} {published:?}, got {got:?}"
                );
            }

            // The pattern read resolves the published name and reports the same record,
            // and the version listing leads with the version the listing published — so
            // the name and the version a client took out of the listing are usable in the
            // next calls of the discovery flow.
            let read = harness
                .ok(
                    &case,
                    PATTERN_PATH,
                    json!({"workloadName": entry.workload, "deploymentPatternName": name}),
                )
                .await;
            let data = read["workloadDeploymentPattern"].clone();
            for member in [
                "workloadName",
                "deploymentPatternName",
                "displayName",
                "description",
                "workloadVersionName",
                "deploymentPatternVersionName",
                "status",
            ] {
                assert_eq!(
                    data[member], summary[member],
                    "case {case:?}: the pattern read's {member} must be the listing's, got \
                     {} vs {}",
                    data[member], summary[member]
                );
            }
            let versions = harness
                .ok(
                    &case,
                    VERSIONS_PATH,
                    json!({"workloadName": entry.workload, "deploymentPatternName": name}),
                )
                .await;
            let newest = versions["deploymentPatternVersions"]
                .as_array()
                .and_then(|listed| listed.first())
                .map(|summary| text(&case, summary, "deploymentPatternVersionName"))
                .unwrap_or_else(|| panic!("case {case:?}: no version page: {versions}"));
            assert_eq!(
                newest, entry.version,
                "case {case:?}: expected the published version {:?} to lead the version \
                 listing, got {newest:?}",
                entry.version
            );
        }
    }
}

#[tokio::test]
async fn a_name_the_catalogue_does_not_publish_resolves_nowhere() {
    let harness = Harness::new();
    // Every entry the listing reports is served by the per-workload listing: that is the
    // next call a client that walked the catalogue makes.
    for workload in catalogue(&harness).await {
        assert!(
            !patterns_of(&harness, &workload).await.is_empty(),
            "case {workload:?}: a published entry must offer at least one deployment pattern"
        );
    }

    // And the refusal is reserved for a name the catalogue publishes nothing under. The
    // rows span the forms `WorkloadName` admits (len 1..100, `^[A-Za-z][a-zA-Z0-9-_]*$`),
    // including names that LOOK like published ones: a product name where the catalogue
    // publishes the engine's, a solution id it does not publish, and a published name
    // with one character added.
    let published: BTreeSet<String> = catalogue(&harness).await.into_iter().collect();
    let mut unpublished: Vec<(String, String)> = vec![
        ("plain unknown".to_string(), "NotAPublishedWorkload".to_string()),
        ("minimum length 1".to_string(), "Q".to_string()),
        ("maximum length 100".to_string(), format!("Z{}", "y".repeat(99))),
        ("a product name, not the published one".to_string(), "SQLServer".to_string()),
        ("a solution id the catalogue does not publish".to_string(), "SO9999".to_string()),
    ];
    for workload in &published {
        unpublished.push((
            format!("one character past the published name {workload}"),
            format!("{workload}x"),
        ));
    }
    for (label, absent) in unpublished {
        assert!(
            !published.contains(&absent),
            "case {label:?}: {absent:?} must not be a published entry for this row to \
             assert the refusal"
        );
        harness
            .refused(
                &format!("unpublished workload ({label})"),
                PATTERNS_PATH,
                json!({"workloadName": absent}),
                NOT_FOUND,
                NOT_FOUND_CODE,
            )
            .await;
    }

    // A pattern name no entry publishes is refused the same way, including one another
    // entry publishes and one this entry published before the catalogue was corrected.
    for (workload, pattern) in [
        ("SQL", "SqlServerHA"),
        ("SQL", "SapHanaSingle"),
        ("MicrosoftActiveDirectory", "AWSManagedADExistingVPC"),
        ("SO0062", "fargate-deployment"),
        ("SAP", "SapHanaHAx"),
    ] {
        harness
            .refused(
                &format!("unpublished pattern {workload}/{pattern}"),
                PATTERN_PATH,
                json!({"workloadName": workload, "deploymentPatternName": pattern}),
                NOT_FOUND,
                NOT_FOUND_CODE,
            )
            .await;
    }
}
