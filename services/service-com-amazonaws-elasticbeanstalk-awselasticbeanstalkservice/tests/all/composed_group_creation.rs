// SPDX-License-Identifier: CC0-1.0

//! A `ComposeEnvironments` call creates NO group: every name and every published
//! CNAME prefix its manifests ask for is still free afterwards.
//!
//! The rule under test: the grouped-environment compose is no longer served, so
//! the call reserves nothing. The environment names the manifests
//! (`env.yaml`) declare — a plain name as written, and a name ending in the `+`
//! a `GroupName` would complete — name no environment after the call, not even a
//! terminated one, and the CNAME prefixes those manifests declare are still
//! AVAILABLE. What proves they were never reserved is that the very names and
//! prefixes the manifests asked for can then be taken: `CreateEnvironment` is
//! served for them, and only THEN does `CheckDNSAvailability` report the prefix
//! taken.
//!
//! The rows span what the manifests can ask for: a plain environment name and one
//! a group completes, a declared prefix as written and one the group completes.
//!
//! The manifest writer, the version upload and the composition call are the ones
//! the `composed_environments` suite owns; the harness (the router, the form
//! encoder, the XML reader and the polls) is `lifecycle`'s.

use crate::composed_environments::{
    compose, composed_environment_names, given_application, given_version, manifest, APPLICATION,
};
use crate::harness::{wait_for_status, Answer, Emulator, SOLUTION_STACK};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The group the composition names, completing every manifest name that ends in
/// the placeholder.
const GROUP_NAME: &str = "ops";

/// One manifest of the group: the version label whose source bundle carries it,
/// the `EnvironmentName` and the `CName` it declares as the manifest writes them,
/// and the environment name and prefix those two ask for once the group has
/// completed them — written out rather than recomputed.
struct Manifest {
    case: &'static str,
    version_label: &'static str,
    manifest_name: &'static str,
    declared_cname: &'static str,
    requested_name: &'static str,
    requested_prefix: &'static str,
}

fn manifests() -> Vec<Manifest> {
    vec![
        Manifest {
            case: "a plain name and a prefix as written",
            version_label: "cgc-v-front",
            manifest_name: "cgc-front",
            declared_cname: "cgc-front-live",
            requested_name: "cgc-front",
            requested_prefix: "cgc-front-live",
        },
        Manifest {
            case: "a name and a prefix the group completes",
            version_label: "cgc-v-worker",
            manifest_name: "cgc-worker+",
            declared_cname: "cgc-worker-live+",
            requested_name: "cgc-worker-ops",
            requested_prefix: "cgc-worker-live-ops",
        },
    ]
}

/// An environment manifest declaring `CName` beside everything the shared writer
/// puts in one: `CName` is a member of Elastic Beanstalk's environment-manifest
/// reference, documented beside `EnvironmentName`, so it is written as a
/// top-level mapping key like those.
fn manifest_with_cname(environment_name: &str, declared_cname: &str) -> Vec<u8> {
    let mut text = manifest(environment_name, Some(SOLUTION_STACK.as_str()), None, &[], &[]);
    text.extend_from_slice(format!("CName: {declared_cname}\n").as_bytes());
    text
}

/// What `CheckDNSAvailability` answers for `prefix`.
async fn dns_availability(emulator: &Emulator, case: &str, prefix: &str) -> Answer {
    let checked = emulator
        .call("CheckDNSAvailability", &[("CNAMEPrefix", prefix)])
        .await;
    assert_eq!(
        checked.status, 200,
        "case {case:?}: expected 200 from CheckDNSAvailability, got {} and body {}",
        checked.status, checked.body
    );
    checked
}

/// The environments `DescribeEnvironments` reports under `name`, deleted ones
/// included — so an environment the call created and the clock then terminated
/// would be reported too.
async fn described_by_name(emulator: &Emulator, case: &str, name: &str) -> Answer {
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[
                ("EnvironmentNames.member.1", name),
                ("IncludeDeleted", "true"),
            ],
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
        described.status, described.body
    );
    described
}

/// RULE: the call creates no environment of the group and reserves none of the
/// prefixes its manifests declare — and the names it left free can then be taken.
#[tokio::test]
async fn a_composition_creates_no_environment_and_leaves_its_names_free() {
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, "setup").await;
    let manifests = manifests();
    for row in &manifests {
        given_version(
            &emulator,
            row.case,
            row.version_label,
            &[(
                "env.yaml",
                &manifest_with_cname(row.manifest_name, row.declared_cname),
            )],
        )
        .await;
        // Nothing holds the prefix this manifest declares before the call.
        let before = dns_availability(&emulator, row.case, row.requested_prefix).await;
        assert_eq!(
            before.value("Available"),
            Some("true"),
            "case {:?}: the declared prefix must be free before the call, got body {}",
            row.case,
            before.body
        );
    }

    let labels: Vec<&str> = manifests.iter().map(|row| row.version_label).collect();
    let composed = compose(&emulator, Some(GROUP_NAME), &labels).await;
    assert_eq!(
        composed.status, 200,
        "case \"the group\": expected HTTP 200 from ComposeEnvironments, got {} and body {}",
        composed.status, composed.body
    );
    assert!(
        composed_environment_names(&composed).is_empty(),
        "case \"the group\": expected no environment description, got body {}",
        composed.body
    );

    for row in &manifests {
        let case = row.case;
        let described = described_by_name(&emulator, case, row.requested_name).await;
        assert!(
            composed_environment_names(&described).is_empty(),
            "case {case:?}: no environment may exist under {:?}, got body {}",
            row.requested_name,
            described.body
        );
        let after = dns_availability(&emulator, case, row.requested_prefix).await;
        assert_eq!(
            after.value("Available"),
            Some("true"),
            "case {case:?}: the declared prefix must still be free after the call, got body {}",
            after.body
        );
    }

    // What says the call reserved nothing: the names and the prefixes its
    // manifests asked for can be taken by the launch this service does perform,
    // and only then is the prefix reported as held.
    for row in &manifests {
        let case = row.case;
        let launched = emulator
            .call(
                "CreateEnvironment",
                &[
                    ("ApplicationName", APPLICATION),
                    ("EnvironmentName", row.requested_name),
                    ("SolutionStackName", SOLUTION_STACK.as_str()),
                    ("CNAMEPrefix", row.requested_prefix),
                ],
            )
            .await;
        assert_eq!(
            launched.status, 200,
            "case {case:?}: the name {:?} the manifest asked for must still be free, got {} and \
             body {}",
            row.requested_name,
            launched.status,
            launched.body
        );
        wait_for_status(&emulator, case, row.requested_name, eb::state::STATUS_READY).await;
        let held = dns_availability(&emulator, case, row.requested_prefix).await;
        assert_eq!(
            held.value("Available"),
            Some("false"),
            "case {case:?}: the launch that took the prefix must hold it, got body {}",
            held.body
        );
    }
}
