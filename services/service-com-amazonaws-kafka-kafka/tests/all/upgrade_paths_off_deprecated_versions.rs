// SPDX-License-Identifier: CC0-1.0

//! The upgrade path `GetCompatibleKafkaVersions` publishes OFF a version the
//! service has deprecated.
//!
//! RULE: the published matrix carries the upgrade ladder of a version the catalog
//! publishes whatever lifecycle status its rows carry — targets on that source's own
//! build line and strictly newer, plus the one crossing to the `.kraft` line at the
//! final release still offered in ZooKeeper mode. Deprecating a version narrows what
//! an upgrade may LAND on and never what it may start FROM: publishing the path off a
//! deprecated version is how a cluster still running one is moved forward. A source
//! carries an empty ladder only when its line has nothing offered above it, when its
//! line carries no path at all, or when its release is below the oldest one the
//! service publishes a path off.
//!
//! WHICH rows the service publishes, and in which order, is its own published table
//! (`published_compatibility_matrix_rows.rs`): it may publish several rows for a
//! source and none for another, so this suite reads the ladder a row carries rather
//! than the row sequence.
//!
//! Asserted over a TABLE whose rows differ along what the rule generalises over —
//! the source's lifecycle status, its build line (ZooKeeper mode, the `.tiered`
//! storage spelling, `.kraft`, the `link` line), how many components its version
//! string has, and where it sits on its line — and then EXHAUSTIVELY over every row
//! the matrix publishes, the input space being the catalog itself. The same ladder
//! is read back through the per-cluster form of the operation, which shares the
//! derivation.
//!
//! Driven end to end over the same `MultiServiceRouter` the emulator serves from
//! (the shared harness in `tests/all/kafka_harness.rs`).

use std::collections::{BTreeMap, BTreeSet};

use crate::kafka_harness::{
    kafka_version_line as line, kafka_version_release as release, pct, poll_until_active,
    ClusterRequest, Emulator, Reply, KRAFT_LINE,
};

/// A `KafkaVersionStatus` value: a version the service still offers.
const ACTIVE: &str = "ACTIVE";

/// A `KafkaVersionStatus` value: a version the service has deprecated.
const DEPRECATED: &str = "DEPRECATED";

/// The oldest Apache Kafka MAJOR release Amazon MSK publishes an upgrade path OFF:
/// a cluster on an older release has nowhere to go, the releases it would step
/// through one at a time no longer being software the service installs.
///
/// Hand-written from the matrix MSK publishes, where the `1.x` release its catalog
/// still lists carries an empty target list while every later deprecated release
/// carries its line's ladder. Source: `GetCompatibleKafkaVersions` with no
/// `ClusterArn` (`GET /v1/compatible-kafka-versions`).
const OLDEST_UPGRADABLE_MAJOR: u32 = 2;

/// The whole published matrix: `GetCompatibleKafkaVersions` with no `ClusterArn`,
/// as `(sourceVersion, targetVersions)` rows in the order reported.
async fn matrix(emulator: &Emulator) -> Vec<(String, Vec<String>)> {
    let reply = emulator
        .call("GET", "/v1/compatible-kafka-versions", None)
        .await;
    assert_eq!(
        reply.status, 200,
        "the published matrix must succeed, got {} {}",
        reply.status, reply.body
    );
    rows(&reply)
}

/// The ladder the same reader publishes for ONE stored cluster:
/// `GET /v1/compatible-kafka-versions?clusterArn=<arn>`.
async fn ladder_for(emulator: &Emulator, arn: &str) -> (String, Vec<String>) {
    let reply = emulator
        .call(
            "GET",
            &format!("/v1/compatible-kafka-versions?clusterArn={}", pct(arn)),
            None,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "a stored cluster's ladder must succeed, got {} {}",
        reply.status, reply.body
    );
    let rows = rows(&reply);
    assert_eq!(rows.len(), 1, "a cluster's ladder is one row, got {rows:?}");
    rows[0].clone()
}

/// The `(sourceVersion, targetVersions)` rows of a reply.
fn rows(reply: &Reply) -> Vec<(String, Vec<String>)> {
    reply
        .at("/compatibleKafkaVersions")
        .as_array()
        .unwrap_or_else(|| panic!("expected a compatibleKafkaVersions list, got {}", reply.body))
        .iter()
        .map(|entry| {
            let source = entry["sourceVersion"]
                .as_str()
                .unwrap_or_else(|| panic!("a row without a sourceVersion: {entry}"))
                .to_string();
            let targets = entry["targetVersions"]
                .as_array()
                .unwrap_or_else(|| panic!("a row without targetVersions: {entry}"))
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .unwrap_or_else(|| panic!("a non-string target version: {entry}"))
                        .to_string()
                })
                .collect();
            (source, targets)
        })
        .collect()
}

/// The catalog as the wire publishes it: each version with the statuses its rows
/// carry, read from `ListKafkaVersions`.
async fn catalog(emulator: &Emulator) -> BTreeMap<String, Vec<String>> {
    let reply = emulator.call("GET", "/v1/kafka-versions", None).await;
    assert_eq!(
        reply.status, 200,
        "the version catalog must succeed, got {} {}",
        reply.status, reply.body
    );
    let mut published: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in reply
        .at("/kafkaVersions")
        .as_array()
        .unwrap_or_else(|| panic!("expected a kafkaVersions list, got {}", reply.body))
    {
        let version = entry["version"]
            .as_str()
            .unwrap_or_else(|| panic!("a row without a version: {entry}"))
            .to_string();
        let status = entry["status"]
            .as_str()
            .unwrap_or_else(|| panic!("a row without a status: {entry}"))
            .to_string();
        published.entry(version).or_default().push(status);
    }
    assert!(
        !published.is_empty(),
        "the catalog must publish something, got {}",
        reply.body
    );
    published
}

/// Whether the catalog publishes any [`ACTIVE`] row for `version`: whether the
/// service still OFFERS it, which is what makes a version an upgrade TARGET.
fn offered(catalog: &BTreeMap<String, Vec<String>>, version: &str) -> bool {
    catalog
        .get(version)
        .is_some_and(|statuses| statuses.iter().any(|status| status == ACTIVE))
}

/// The versions the service still OFFERS as an upgrade target: every version the
/// catalog publishes an `ACTIVE` row for, read from the listing rather than from the
/// matrix under test, so the expectation below is computed from a different
/// publication than the answer it judges.
fn offered_versions(catalog: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    catalog
        .keys()
        .filter(|version| offered(catalog, version))
        .cloned()
        .collect()
}

/// The ladder the published catalog implies for `source`, computed here from the
/// catalog: every version it still offers on the source's own line
/// naming a strictly newer release, plus — at the one release the crossing is
/// offered at — the `.kraft` version of that release. Independent of the source's
/// lifecycle status, which is the rule under test.
fn implied_ladder(catalog: &BTreeMap<String, Vec<String>>, source: &str) -> BTreeSet<String> {
    if !publishes_a_path_off(source) {
        return BTreeSet::new();
    }
    // The release the crossing to KRaft is offered at: the newest release the
    // catalog publishes an offered ZooKeeper-mode version of, that being the last
    // release published in both metadata modes.
    let crossing = catalog
        .keys()
        .filter(|version| offered(catalog, version) && line(version).is_empty())
        .map(|version| release(version))
        .max()
        .unwrap_or_default();
    offered_versions(catalog)
        .into_iter()
        .filter(|target| match line(target) == line(source) {
            // The same line, further along it.
            true => release(target) > release(source),
            // The one crossing MSK offers, at the one release it offers it at.
            false => {
                line(source).is_empty()
                    && line(target) == KRAFT_LINE
                    && release(target) == release(source)
                    && release(source) == crossing
            }
        })
        .collect()
}

/// Whether the service publishes an upgrade path off `version` at all: whether its
/// line carries one ([`line`] reports a metadata mode rather than a build of its
/// own) and its release is at or above [`OLDEST_UPGRADABLE_MAJOR`].
fn publishes_a_path_off(version: &str) -> bool {
    (line(version).is_empty() || line(version) == KRAFT_LINE)
        && release(version)
            .first()
            .is_some_and(|major| *major >= OLDEST_UPGRADABLE_MAJOR)
}

/// RULE: a source the catalog publishes as `DEPRECATED` carries the ladder of its
/// own line — the service publishes the path OFF it, which is how a cluster still
/// running it is moved forward.
///
/// Rows: deprecated sources differing in version spelling (three components, four
/// components, the `.tiered` storage line), in where they sit on the ZooKeeper line
/// (the oldest `2.x` release, the middle, the patch release just above the oldest
/// installed version) and in release era — including versions the report this rule
/// came from does not cite (`2.6.3`, `2.7.0`, `2.8.2.tiered`, `2.2.1`).
#[tokio::test]
async fn a_deprecated_source_carries_the_ladder_of_its_own_line() {
    let emulator = Emulator::new();
    let catalog = catalog(&emulator).await;
    let matrix = matrix(&emulator).await;

    let rows: &[(&str, &[&str])] = &[
        ("2.1.0", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("2.2.1", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("2.4.1.1", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("2.6.3", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("2.7.0", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("2.8.2.tiered", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
        ("3.5.1", &["3.6.0", "3.7.x", "3.8.x", "3.9.x"]),
    ];

    for (source, ladder) in rows {
        let statuses = catalog
            .get(*source)
            .unwrap_or_else(|| panic!("case source={source:?}: the catalog must publish it"));
        assert!(
            statuses.iter().all(|status| status == DEPRECATED),
            "case source={source:?}: this row needs a version the catalog publishes as \
             {DEPRECATED:?} only, got {statuses:?}"
        );
        let published: Vec<&Vec<String>> = matrix
            .iter()
            .filter(|(row, _)| row.as_str() == *source)
            .map(|(_, targets)| targets)
            .collect();
        assert!(
            !published.is_empty(),
            "case source={source:?}: the matrix must publish a row for every published \
             version, got {matrix:?}"
        );
        let wanted: BTreeSet<&str> = ladder.iter().copied().collect();
        for targets in published {
            let answered: BTreeSet<&str> = targets.iter().map(String::as_str).collect();
            assert_eq!(
                answered, wanted,
                "case source={source:?}: expected the ladder {wanted:?} off a deprecated \
                 source, got {targets:?}"
            );
            assert_eq!(
                answered.len(),
                targets.len(),
                "case source={source:?}: a target is offered once, got {targets:?}"
            );
        }
        // And the ladder is the one the catalog itself implies, status aside.
        let implied = implied_ladder(&catalog, source);
        assert_eq!(
            ladder
                .iter()
                .map(|target| (*target).to_string())
                .collect::<BTreeSet<String>>(),
            implied,
            "case source={source:?}: this row must state what the catalog implies, which is \
             {implied:?}"
        );
    }
}

/// RULE, exhaustively: every row the matrix publishes names targets its line and
/// release permit, whatever status the catalog publishes that source under — and no
/// source is terminal merely because the service stopped offering it: a deprecated
/// source with offered software above it on its line carries a non-empty ladder.
#[tokio::test]
async fn every_published_source_carries_its_lines_ladder_whatever_its_status() {
    let emulator = Emulator::new();
    let catalog = catalog(&emulator).await;
    let matrix = matrix(&emulator).await;

    let mut deprecated_with_a_ladder = 0usize;
    for (source, targets) in &matrix {
        let implied = implied_ladder(&catalog, source);
        let answered: BTreeSet<String> = targets.iter().cloned().collect();
        assert!(
            answered.is_subset(&implied),
            "case source={source:?}: every target must be one its line and release permit \
             ({implied:?}), got {targets:?}"
        );
        if !offered(&catalog, source) {
            assert_eq!(
                targets.is_empty(),
                implied.is_empty(),
                "case source={source:?}: a deprecated source is terminal only when its line \
                 offers nothing above it ({implied:?}), got {targets:?}"
            );
            if !targets.is_empty() {
                deprecated_with_a_ladder += 1;
            }
        }
    }
    assert!(
        deprecated_with_a_ladder > 0,
        "the matrix must publish an upgrade path off a version the service has deprecated, \
         got {matrix:?}"
    );
}

/// RULE: a source carries an EMPTY ladder only for a reason of its own — nothing
/// installed above it on its line, a line carrying no upgrade path at all, or a
/// release below the oldest one the service publishes a path off.
///
/// Rows: the one release below that floor, the `link` line (a build of its own), the
/// top of the installed `.kraft` ladder, and the published `.kraft` row above it
/// that the service no longer installs.
#[tokio::test]
async fn only_a_source_with_nowhere_to_go_is_terminal() {
    let emulator = Emulator::new();
    let matrix = matrix(&emulator).await;

    let rows: &[(&str, &str)] = &[
        ("below-the-oldest-upgradable-release", "1.1.1"),
        ("a-line-with-no-upgrade-path", "3.8.link"),
        ("the-top-of-the-installed-ladder", "4.1.x.kraft"),
        ("a-published-row-no-longer-installed", "4.2.x.kraft"),
    ];

    for (case, source) in rows {
        let published: Vec<&Vec<String>> = matrix
            .iter()
            .filter(|(row, _)| row.as_str() == *source)
            .map(|(_, targets)| targets)
            .collect();
        assert!(
            !published.is_empty(),
            "case {case}: the matrix must publish a row for {source:?}, got {matrix:?}"
        );
        for targets in published {
            assert!(
                targets.is_empty(),
                "case {case}: {source:?} has nowhere to go, so its ladder must be empty, got \
                 {targets:?}"
            );
        }
    }

    // The empty ladders are the exception, not the table: most rows carry one.
    let carried = matrix
        .iter()
        .filter(|(_, targets)| !targets.is_empty())
        .count();
    assert!(
        carried > rows.len(),
        "the matrix must carry more rows with a ladder than terminal ones, got {matrix:?}"
    );
}

/// RULE: the per-cluster form of the same reader answers about the version that
/// cluster RUNS, naming the targets a row the published table carries for that
/// version names — the table's own row order aside, which is the table's publication
/// and not an answer about a version.
///
/// Rows: a cluster on a ZooKeeper-mode source in the middle of its line, one at the
/// release the crossing to KRaft is offered at, and one on the KRaft line.
#[tokio::test]
async fn a_clusters_ladder_is_the_row_the_table_publishes() {
    let emulator = Emulator::new();
    let table = matrix(&emulator).await;

    for (index, source) in ["3.8.x", "3.9.x", "3.8.x.kraft"].iter().enumerate() {
        let case = format!("cluster-{index}-on-{source}");
        let arn = emulator
            .create_ok(&ClusterRequest {
                kafka_version: source,
                ..ClusterRequest::named(&format!("ladder-{index}"))
            })
            .await;
        poll_until_active(&emulator, &arn, &case).await;
        let (reported, ladder) = ladder_for(&emulator, &arn).await;
        assert_eq!(
            reported, *source,
            "case {case}: the row must name the version the cluster runs, got {reported:?}"
        );
        let answered: BTreeSet<&String> = ladder.iter().collect();
        let published: Vec<BTreeSet<&String>> = table
            .iter()
            .filter(|(row, _)| row.as_str() == *source)
            .map(|(_, targets)| targets.iter().collect())
            .collect();
        assert!(
            !published.is_empty(),
            "case {case}: the table must publish a row for {source:?}"
        );
        assert!(
            published.contains(&answered),
            "case {case}: the cluster's ladder must name a published row's targets, got \
             {ladder:?} against {published:?}"
        );
    }
}
