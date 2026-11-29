// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for a published instance SIZE whose engine-release scope is narrower
//! than its family's.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`],
//! the listing reader from [`super::instance_type_catalog`] and the limits reader from
//! [`super::instance_type_limits`]; this suite adds no second copy of any of them.
//!
//! The rule under test: a release offers an instance type when the catalog publishes it
//! AND the release is one of those the service offers THAT INSTANCE TYPE on — the family's
//! releases where the family is what carries a scope, and the size's own where the service
//! scopes one size of a family more narrowly. So the smallest size the burstable previous
//! generation is published in is offered on the two oldest Elasticsearch releases alone
//! and on no later release of either line, while the larger sizes of the same family keep
//! the family's scope and are offered on every release the service publishes. A pairing a
//! release does not offer is refused everywhere the two meet — the limits read and a
//! cluster configuration alike — with the modelled `InvalidTypeException` (`errorKind`
//! client, `httpError` 409, from
//! `smithy_query(query="shape",shape="InvalidTypeException")`) whose message is the fixed
//! text `Invalid instance type: ` plus the instance type the request named.
//!
//! So the assertions span SETS of inputs: a table of releases from the oldest the service
//! publishes to a current one, crossed with each size of the family — the scoped one, the
//! sizes that keep the family's scope, and the smallest size of ANOTHER burstable family,
//! which is offered on a current release, so the rule is read as a published scope of one
//! size rather than as a rule about small instances — and for each pairing the three
//! places the two meet: the catalog listing, the published limits, and `CreateDomain`,
//! read back through `DescribeDomain`.

use serde_json::{json, Value};

use super::domain_lifecycle::{error_code, Answer, Emulator};
use super::instance_type_catalog::{instance_types, whole_listing};
use super::instance_type_limits::{describe_limits, limits_by_role};

/// The releases every table below spans: the two oldest Elasticsearch releases the
/// service publishes, releases of that line after them, the first OpenSearch release and
/// current ones — so each pairing is asked on both sides of the scope's boundary and on
/// both engine lines. Source of the set: the engine versions `ListVersions` publishes,
/// which [`super::version_catalog`] holds.
const RELEASES: [&str; 9] = [
    "Elasticsearch_1.5",
    "Elasticsearch_2.3",
    "Elasticsearch_5.1",
    "Elasticsearch_6.8",
    "Elasticsearch_7.10",
    "OpenSearch_1.0",
    "OpenSearch_2.11",
    "OpenSearch_2.19",
    "OpenSearch_3.7",
];

/// The size the service scopes on its own: the smallest size the burstable previous
/// generation is published in, which AWS publishes as supported on the two oldest
/// Elasticsearch releases alone.
///
/// Shared with the sibling suites whose growth rules carry it as their one exception.
pub(crate) const SCOPED_SIZE: &str = "t2.micro.search";

/// The releases that scope carries, which is this suite's OWN statement of it — restated
/// here rather than imported from the service, so changing it in the service fails this
/// suite instead of being asserted against itself.
const SCOPED_SIZE_RELEASES: [&str; 2] = ["Elasticsearch_1.5", "Elasticsearch_2.3"];

/// The instance types every table below spans: the scoped size, the two sizes of the same
/// family that keep the family's scope, and the smallest size of the burstable family that
/// succeeded it — a size the published catalog offers on every release from the one its
/// family arrived in, so a small instance is not withdrawn for being small.
///
/// Source of the sizes: `OpenSearchPartitionInstanceType`
/// (`smithy_query(query="shape",shape="OpenSearchPartitionInstanceType")`), which declares
/// each of them.
const SIZES: [&str; 4] = [
    SCOPED_SIZE,
    "t2.small.search",
    "t2.medium.search",
    "t3.nano.search",
];

/// The Elasticsearch release the family that succeeded the burstable previous generation
/// is offered from, which is the release `t3.nano.search` is published from: the counterpart
/// premise of [`SIZES`]'s last row, stated so a row is never expected on a release that
/// predates its family.
const SUCCESSOR_FAMILY_FROM: (u32, u32) = (5, 1);

/// Whether the published catalog is expected to offer `instance_type` on `release`.
///
/// The scoped size is offered on the releases its own scope carries and on no other; a
/// size of the previous generation that carries no scope of its own is offered on every
/// release the service publishes; and the successor family's size is offered from the
/// release that family arrived in.
fn expected_offered(release: &str, instance_type: &str) -> bool {
    match instance_type {
        SCOPED_SIZE => SCOPED_SIZE_RELEASES.contains(&release),
        "t3.nano.search" => {
            let (engine, major, minor) = parse(release);
            engine == "OpenSearch" || (major, minor) >= SUCCESSOR_FAMILY_FROM
        }
        _ => true,
    }
}

/// A release read apart, as this suite states the successor family's premise against it.
fn parse(release: &str) -> (&str, u32, u32) {
    let (engine, numbers) = release
        .split_once('_')
        .unwrap_or_else(|| panic!("the release table holds <Engine>_<X.Y> values, got {release}"));
    let (major, minor) = numbers
        .split_once('.')
        .unwrap_or_else(|| panic!("the release table holds <Engine>_<X.Y> values, got {release}"));
    (
        engine,
        major.parse().expect("a numeric major release"),
        minor.parse().expect("a numeric minor release"),
    )
}

/// This suite's OWN statement of the refusal text: the fixed sentence, whose single
/// variable part is the instance type the request named.
fn expected_message(instance_type: &str) -> String {
    format!("Invalid instance type: {instance_type}")
}

/// Assert one answer IS the refusal the rule prescribes for a pairing the release does
/// not offer.
fn assert_refused(answer: &Answer, instance_type: &str, case: &str) {
    assert_eq!(
        answer.status, 409,
        "case {case}: expected HTTP 409 for a pairing the release does not offer, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        error_code(answer),
        "InvalidTypeException",
        "case {case}: expected the modelled unsupported-type refusal, got {:?}",
        answer.body
    );
    let message = answer.body["message"]
        .as_str()
        .or_else(|| answer.body["Message"].as_str())
        .unwrap_or_else(|| panic!("case {case}: expected an error message, got {:?}", answer.body))
        .to_owned();
    assert_eq!(
        message,
        expected_message(instance_type),
        "case {case}: expected the refusal to name the instance type alone, got {message:?}"
    );
}

/// A domain name of the modelled shape (`^[a-z][a-z0-9\-]+$`, 3..28) for one pairing.
fn domain_name(release_row: usize, size_row: usize) -> String {
    format!("size-scope-{release_row}-{size_row}")
}

/// The cluster a single-node sandbox domain is created with, which is the smallest
/// configuration a burstable type is provisioned in.
fn sandbox_cluster(instance_type: &str) -> Value {
    json!({
        "InstanceType": instance_type,
        "InstanceCount": 1,
        "DedicatedMasterEnabled": false,
        "ZoneAwarenessEnabled": false,
    })
}

#[tokio::test]
async fn the_listing_offers_a_size_on_the_releases_that_size_is_published_for() {
    let emulator = Emulator::new();

    for release in RELEASES {
        let offered = instance_types(&whole_listing(&emulator, release, "").await);
        for instance_type in SIZES {
            let case = format!("ListInstanceTypeDetails({release}) for {instance_type}");
            let listed = offered.contains(&instance_type.to_string());
            assert_eq!(
                listed,
                expected_offered(release, instance_type),
                "case {case}: expected the release's catalog to follow the published scope \
                 of the size, got listed={listed} among {} entries",
                offered.len()
            );
        }
    }

    // The scoped size is not vacuously absent: it IS published on the releases its scope
    // carries, so the rule narrows the catalog rather than dropping the size from it.
    for release in SCOPED_SIZE_RELEASES {
        let offered = instance_types(&whole_listing(&emulator, release, "").await);
        assert!(
            offered.contains(&SCOPED_SIZE.to_string()),
            "case ListInstanceTypeDetails({release}): expected the scope's own releases to \
             publish {SCOPED_SIZE}, got {} entries",
            offered.len()
        );
    }
}

#[tokio::test]
async fn the_limits_read_follows_the_size_scope_and_not_the_family() {
    let emulator = Emulator::new();

    for release in RELEASES {
        for instance_type in SIZES {
            let case = format!("DescribeInstanceTypeLimits({release}, {instance_type})");
            let answer = describe_limits(&emulator, release, instance_type, "").await;
            if expected_offered(release, instance_type) {
                let roles = limits_by_role(&answer, &case);
                assert!(
                    roles.as_object().is_some_and(|roles| !roles.is_empty()),
                    "case {case}: expected the pairing's published limits, got {roles:?}"
                );
            } else {
                assert_refused(&answer, instance_type, &case);
            }
        }
    }
}

#[tokio::test]
async fn a_create_follows_the_size_scope_on_both_engine_lines() {
    let emulator = Emulator::new();

    // One release per side of the scope's boundary, on both engine lines: a release the
    // scope carries, the next Elasticsearch release after it, the last release of that
    // line and a current OpenSearch one.
    let releases = [
        "Elasticsearch_2.3",
        "Elasticsearch_5.1",
        "Elasticsearch_7.10",
        "OpenSearch_2.19",
    ];

    for (release_row, release) in releases.into_iter().enumerate() {
        for (size_row, instance_type) in SIZES.into_iter().enumerate() {
            if !expected_offered(release, instance_type) && instance_type != SCOPED_SIZE {
                continue;
            }
            let name = domain_name(release_row, size_row);
            let case = format!("CreateDomain({name}, {release}, {instance_type})");
            let answer = emulator
                .create(json!({
                    "DomainName": name,
                    "EngineVersion": release,
                    "ClusterConfig": sandbox_cluster(instance_type),
                    "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10 },
                }))
                .await;

            if !expected_offered(release, instance_type) {
                assert_refused(&answer, instance_type, &case);
                // A refused create mints nothing: the name is still free of any record.
                let read = emulator.describe(&name).await;
                assert_eq!(
                    error_code(&read),
                    "ResourceNotFoundException",
                    "case {case}: a refused create stores no domain, got {} {:?}",
                    read.status,
                    read.body
                );
                continue;
            }

            assert_eq!(
                answer.status, 200,
                "case {case}: expected a release the size is published for to create, got {} \
                 {:?} ({})",
                answer.status,
                answer.body,
                error_code(&answer)
            );
            // Round trip: the domain reads back on the release and the size it was created
            // with, so the create provisioned what it reported.
            let read = emulator.describe(&name).await;
            let status = read.body["DomainStatus"].clone();
            assert_eq!(
                status["ClusterConfig"]["InstanceType"],
                json!(instance_type),
                "case {case}: expected the stored cluster to run the created size, got {:?}",
                status["ClusterConfig"]
            );
            assert_eq!(
                status["EngineVersion"],
                json!(release),
                "case {case}: expected the stored domain to run the created release, got \
                 {status:?}"
            );
        }
    }
}
