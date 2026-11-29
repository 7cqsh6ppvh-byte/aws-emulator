// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the engine releases an instance family the published catalog
//! carries no prerequisite for is offered on.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`]
//! the listing reader from [`super::instance_type_catalog`] and the limits reader from
//! [`super::instance_type_limits`]; this suite adds no second copy of any of them.
//!
//! The rule under test: the catalog keys a family on the engine RELEASE it was introduced
//! for and on nothing else, so a family with no published prerequisite is offered on
//! every release the service publishes — the OpenSearch line as much as the legacy
//! Elasticsearch one — and a cluster naming one of its types is provisioned on either
//! line. The previous generations are such families: the service still publishes them
//! after the generations that succeeded them, and a previous generation is not an engine
//! prerequisite.
//!
//! So the assertions span SETS of inputs: a table of releases covering both engine lines
//! from the oldest release the service publishes to a current one, crossed with a table of
//! instance types drawn from several previous-generation families — every size the
//! burstable previous generation is published in, plus a general-purpose and a
//! compute-optimized previous generation, so the rule is not stated about one family — and
//! for each row the three places the pairing shows: the catalog listing, the published
//! limits of the pairing, and `CreateDomain` itself, read back through `DescribeDomain`.

use serde_json::{json, Value};

use super::domain_lifecycle::{error_code, Emulator};
use super::instance_type_catalog::{instance_types, whole_listing};
use super::instance_type_limits::{describe_limits, limits_by_role};

/// The engine releases every table below spans: the oldest Elasticsearch release the
/// service publishes, the last release of that line, the first OpenSearch release and
/// current ones — so each row is asked on both sides of the engine-line crossing. Source
/// of the set: the engine versions `ListVersions` publishes, which
/// [`super::version_catalog`] holds.
const RELEASES: [&str; 5] = [
    "Elasticsearch_1.5",
    "Elasticsearch_7.10",
    "OpenSearch_1.0",
    "OpenSearch_2.11",
    "OpenSearch_2.19",
];

/// Instance types of families the catalog publishes with no engine prerequisite: two of
/// the three sizes the burstable previous generation is published in, and one size each of
/// a general-purpose and a compute-optimized previous generation — families the issue's own
/// case did not cite, so the rule is read over a set rather than over one family.
///
/// The smallest size of the burstable previous generation is NOT here: the service scopes
/// that one size to the oldest Elasticsearch releases on its own, which is
/// [`super::burstable_size_release_scope`]'s subject — a size with a published scope is
/// not a family with none.
///
/// Source of the sizes: `OpenSearchPartitionInstanceType`
/// (`smithy_query(query="shape",shape="OpenSearchPartitionInstanceType")`), which declares
/// each of them; that the catalog offers them on every release is what
/// [`the_catalog_offers_them_on_every_release_it_publishes`] reads off the listing itself.
const NO_PREREQUISITE: [&str; 4] = [
    "t2.small.search",
    "t2.medium.search",
    "m3.medium.search",
    "c4.large.search",
];

/// A domain name of the modelled shape (`^[a-z][a-z0-9\-]+$`, 3..28) for one row.
fn domain_name(release: usize, row: usize) -> String {
    format!("line-agnostic-{release}-{row}")
}

/// The cluster a single-node sandbox domain is created with, which is the smallest
/// configuration one of these types is provisioned in: one data node, no dedicated master
/// quorum and no zone awareness, on an EBS volume of the sub-type the previous generations
/// publish.
fn sandbox_cluster(instance_type: &str) -> Value {
    json!({
        "InstanceType": instance_type,
        "InstanceCount": 1,
        "DedicatedMasterEnabled": false,
        "ZoneAwarenessEnabled": false,
    })
}

#[tokio::test]
async fn the_catalog_offers_them_on_every_release_it_publishes() {
    let emulator = Emulator::new();

    for release in RELEASES {
        let offered = instance_types(&whole_listing(&emulator, release, "").await);
        for instance_type in NO_PREREQUISITE {
            assert!(
                offered.contains(&instance_type.to_string()),
                "case {instance_type} on {release}: expected a family with no published \
                 prerequisite to be offered on every release, got {} entries",
                offered.len()
            );
        }
    }
}

#[tokio::test]
async fn the_published_limits_of_the_pairing_are_reported_on_every_release() {
    let emulator = Emulator::new();

    // The limits are published PER pairing of release and instance type, so a release that
    // offers the type has limits to report for it rather than the unsupported-type refusal.
    for release in RELEASES {
        for instance_type in NO_PREREQUISITE {
            let case = format!("DescribeInstanceTypeLimits({release}, {instance_type})");
            let answer = describe_limits(&emulator, release, instance_type, "").await;
            let roles = limits_by_role(&answer, &case);
            assert!(
                roles.as_object().is_some_and(|roles| !roles.is_empty()),
                "case {case}: expected the pairing's published limits, got {roles:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_create_on_either_engine_line_is_provisioned_and_reads_back() {
    let emulator = Emulator::new();

    for (release_row, release) in RELEASES.into_iter().enumerate() {
        for (row, instance_type) in NO_PREREQUISITE.into_iter().enumerate() {
            let name = domain_name(release_row, row);
            let case = format!("CreateDomain({name}, {release}, {instance_type})");
            let answer = emulator
                .create(json!({
                    "DomainName": name,
                    "EngineVersion": release,
                    "ClusterConfig": sandbox_cluster(instance_type),
                    "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10 },
                }))
                .await;
            assert_eq!(
                answer.status, 200,
                "case {case}: expected the create to be served, got {} {:?} ({})",
                answer.status,
                answer.body,
                error_code(&answer)
            );
            let arn = answer.body["DomainStatus"]["ARN"].as_str().unwrap_or_default();
            assert!(
                arn.contains(&name),
                "case {case}: expected the created domain's ARN, got {arn:?}"
            );

            // Round trip: the domain reads back on the release and the instance type it
            // was created with, so the create provisioned what it reported.
            let read = emulator.describe(&name).await;
            assert_eq!(
                read.body["DomainStatus"]["EngineVersion"],
                json!(release),
                "case {case}: expected the stored domain to run the created release, got {:?}",
                read.body["DomainStatus"]
            );
            assert_eq!(
                read.body["DomainStatus"]["ClusterConfig"]["InstanceType"],
                json!(instance_type),
                "case {case}: expected the stored cluster to run the created type, got {:?}",
                read.body["DomainStatus"]["ClusterConfig"]
            );
            assert_eq!(
                read.body["DomainStatus"]["ARN"].as_str().unwrap_or_default(),
                arn,
                "case {case}: expected the read to report the ARN the create minted, got {:?}",
                read.body["DomainStatus"]
            );
        }
    }
}

#[tokio::test]
async fn an_update_onto_such_a_type_is_applied_on_either_engine_line() {
    let emulator = Emulator::new();

    // The release a domain runs is not a member of `UpdateDomainConfig`, so an update is
    // judged on the merged cluster against the release the domain was created with: a type
    // offered on that release is applied, whichever engine line it is.
    for (release_row, release) in RELEASES.into_iter().enumerate() {
        let name = format!("line-agnostic-update-{release_row}");
        let created = emulator
            .create(json!({
                "DomainName": name,
                "EngineVersion": release,
                "ClusterConfig": sandbox_cluster("m4.large.search"),
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case CreateDomain({name}, {release}): expected the create to be served, got {} {:?}",
            created.status, created.body
        );
        // The service applies one change of a domain at a time, so the change the create
        // started has to land before an update can start another: the case waits for THAT
        // condition through the harness's own poll for a settled domain.
        super::domain_lifecycle::settled_domain(&emulator, &name).await;

        let instance_type = "t2.medium.search";
        let case = format!("UpdateDomainConfig({name}, {release}, {instance_type})");
        let answer = emulator
            .update_config(
                &name,
                json!({ "ClusterConfig": sandbox_cluster(instance_type) }),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected the update to be served, got {} {:?} ({})",
            answer.status,
            answer.body,
            error_code(&answer)
        );
        let stored = emulator.describe_config(&name).await;
        assert_eq!(
            stored.body["DomainConfig"]["ClusterConfig"]["Options"]["InstanceType"],
            json!(instance_type),
            "case {case}: expected the applied change to be stored, got {:?}",
            stored.body["DomainConfig"]["ClusterConfig"]
        );
    }
}
