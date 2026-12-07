// SPDX-License-Identifier: CC0-1.0

//! An environment manifest's `EnvironmentLinks` wire NOTHING up.
//!
//! The rule under test: "Links provide connection information in system
//! properties that can be used to connect to another environment in the same
//! group", and a group is what the withdrawn compose used to create — so with
//! that path no longer served, nothing reads a manifest's `EnvironmentLinks`:
//! the composition answers no environment at all, and the launch this service
//! does perform, `CreateEnvironment`, reports no `EnvironmentLinks` for the
//! environment it creates from a version whose manifest declares them.
//!
//! The rows span what a manifest can declare: one link, several links, a link
//! whose target is a plain environment name, and one whose target ends in the `+`
//! a group name would complete.
//!
//! The manifest writer, the version upload and the composition call are the ones
//! the `composed_environments` suite owns; the harness (the router, the form
//! encoder, the XML reader and the polls) is `lifecycle`'s.

use crate::composed_environments::{
    compose, composed_environment_names, given_application, given_version, manifest, APPLICATION,
    WORKER_TIER_TYPE,
};
use crate::harness::{wait_for_described_environment, Answer, Emulator, SOLUTION_STACK};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The group the composition names, which completes a target ending in the
/// placeholder.
const GROUP_NAME: &str = "dev";

/// The link name a manifest declares, as Elastic Beanstalk's environment-manifest
/// reference writes one: the caller's own name for the connection.
const LINK_NAME: &str = "WORKERQUEUE";

/// The web tier and the worker tier, as a manifest's `EnvironmentTier` declares
/// them.
const WEB_SERVER_TIER: Option<(&str, &str)> = Some((
    eb::state::TIER_NAME_WEB_SERVER,
    eb::state::TIER_TYPE_STANDARD,
));
/// See [`WEB_SERVER_TIER`].
const WORKER_TIER: Option<(&str, &str)> = Some((eb::state::TIER_NAME_WORKER, WORKER_TIER_TYPE));

/// One row: the version label whose manifest declares the links, the
/// `EnvironmentName` that manifest declares, the tier it declares and the links
/// it declares as the manifest writes them.
struct Row {
    case: &'static str,
    version_label: &'static str,
    manifest_name: &'static str,
    tier: Option<(&'static str, &'static str)>,
    links: &'static [(&'static str, &'static str)],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one link whose target a group completes",
            version_label: "cel-v-front",
            manifest_name: "cel-front+",
            tier: WEB_SERVER_TIER,
            links: &[(LINK_NAME, "cel-worker+")],
        },
        Row {
            case: "one link whose target is a plain environment name",
            version_label: "cel-v-api",
            manifest_name: "cel-api",
            tier: WEB_SERVER_TIER,
            links: &[(LINK_NAME, "cel-worker")],
        },
        Row {
            case: "several links at once",
            version_label: "cel-v-hub",
            manifest_name: "cel-hub",
            tier: WORKER_TIER,
            links: &[(LINK_NAME, "cel-worker"), ("CACHE", "cel-cache+")],
        },
        Row {
            case: "a manifest that declares no link",
            version_label: "cel-v-plain",
            manifest_name: "cel-plain",
            tier: None,
            links: &[],
        },
    ]
}

/// The links an `EnvironmentDescription` reports, as `(LinkName,
/// EnvironmentName)` pairs.
fn links_of(environment: &Answer) -> Vec<(String, String)> {
    environment
        .elements_at("EnvironmentLinks/member")
        .iter()
        .map(|link| {
            (
                link.value("LinkName").unwrap_or_default().to_string(),
                link.value("EnvironmentName").unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// RULE: the composition wires nothing up, and neither does the launch that
/// reads the same manifest.
#[tokio::test]
async fn a_manifests_links_are_wired_up_by_nothing() {
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, "setup").await;
    let stack = SOLUTION_STACK.as_str().to_string();

    for row in rows() {
        let case = row.case;
        given_version(
            &emulator,
            case,
            row.version_label,
            &[(
                "env.yaml",
                &manifest(row.manifest_name, Some(&stack), row.tier, &[], row.links),
            )],
        )
        .await;

        // The composition reads the manifest's links for nothing: it answers no
        // environment, so there is no description to carry a link.
        let composed = compose(&emulator, Some(GROUP_NAME), &[row.version_label]).await;
        assert_eq!(
            composed.status, 200,
            "case {case:?}: expected HTTP 200 from ComposeEnvironments, got {} and body {}",
            composed.status, composed.body
        );
        assert!(
            composed_environment_names(&composed).is_empty(),
            "case {case:?}: expected no environment description, got body {}",
            composed.body
        );
        assert!(
            links_of(&composed).is_empty(),
            "case {case:?}: expected the answer to report no link, got {:?} and body {}",
            links_of(&composed),
            composed.body
        );

        // And the launch that takes its definition from the same manifest
        // reports no link either: the environment it creates belongs to no
        // group.
        let environment_name = format!("{}-launched", row.manifest_name.trim_end_matches('+'));
        let launched = emulator
            .call(
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", environment_name.as_str()),
                    ("VersionLabel", row.version_label),
                    ("SolutionStackName", &stack),
                ],
            )
            .await;
        assert_eq!(
            launched.status, 200,
            "case {case:?}: expected 200 from CreateEnvironment, got {} and body {}",
            launched.status, launched.body
        );
        assert!(
            links_of(&launched).is_empty(),
            "case {case:?}: a launch reports no link, got {:?} and body {}",
            links_of(&launched),
            launched.body
        );
        let described = wait_for_described_environment(&emulator, case, &environment_name).await;
        assert!(
            links_of(&described).is_empty(),
            "case {case:?}: the stored environment reports no link, got {:?} and body {}",
            links_of(&described),
            described.body
        );
    }
}
