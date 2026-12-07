// SPDX-License-Identifier: CC0-1.0

//! After a `ComposeEnvironments` call there is NO group to tear down.
//!
//! The rule under test: the call creates no environment, so the teardown a client
//! runs after it finds nothing — `TerminateEnvironment` for a name one of the
//! manifests asked for is refused as a name no environment answers to, with the
//! service's own not-found statement for the member the request named, and
//! `DescribeEnvironments` reports nothing under those names even with
//! `IncludeDeleted`, since there is no terminated record either.
//!
//! The rows span how the teardown addresses what it believes the composition
//! created: a plain environment name a manifest declared, a name the request's
//! `GroupName` completed, and an environment id of the shape this service issues
//! — and, for the first two, a termination that also asks for the resources to go
//! and one that forces it.
//!
//! The manifest writer, the version upload and the composition call are the ones
//! the `composed_environments` suite owns; the harness (the router, the form
//! encoder and the XML reader) is `lifecycle`'s.

use crate::composed_environments::{
    compose, composed_environment_names, given_application, given_version, manifest,
};
use crate::harness::{Emulator, SOLUTION_STACK};

/// The group the composition names.
const GROUP_NAME: &str = "ops";

/// The two manifests the composition names, and the environment each one asks
/// for once the group has completed its name — written out rather than
/// recomputed.
const MANIFESTS: [(&str, &str, &str); 2] = [
    ("cgt-v-front", "cgt-front", "cgt-front"),
    ("cgt-v-worker", "cgt-worker+", "cgt-worker-ops"),
];

/// The service's statement for an identifier no environment answers to, in the
/// template the operations that act on an environment's own lifecycle use: the
/// kind of identifier the request carried, its value, and the account the lookup
/// was made in.
fn no_environment_found(member: &str, value: &str) -> String {
    let kind = member.trim_start_matches("Environment");
    format!(
        "Environment not found with {kind}: {value} in account '{}'",
        crate::lifecycle::account()
    )
}

/// One teardown attempt: how it addresses the environment and what else it asks
/// for.
struct Teardown {
    case: &'static str,
    member: &'static str,
    value: &'static str,
    extra: &'static [(&'static str, &'static str)],
}

fn teardowns() -> Vec<Teardown> {
    vec![
        Teardown {
            case: "the plain name a manifest declared",
            member: "EnvironmentName",
            value: MANIFESTS[0].2,
            extra: &[],
        },
        Teardown {
            case: "the name the group completed",
            member: "EnvironmentName",
            value: MANIFESTS[1].2,
            extra: &[("TerminateResources", "true")],
        },
        Teardown {
            case: "the name the group completed, forced",
            member: "EnvironmentName",
            value: MANIFESTS[1].2,
            extra: &[("ForceTerminate", "true")],
        },
        Teardown {
            // An id of the shape this service issues, which it never issued:
            // the composition minted no environment to carry one.
            case: "an environment id of this service's own shape",
            member: "EnvironmentId",
            value: "e-cgtexample1",
            extra: &[],
        },
    ]
}

/// RULE: nothing of the group the manifests describe can be terminated, because
/// the composition created none of it.
#[tokio::test]
async fn a_composition_leaves_nothing_to_terminate() {
    let case = "a two-component group";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    let stack = SOLUTION_STACK.as_str().to_string();
    for (version_label, manifest_name, _) in MANIFESTS {
        given_version(
            &emulator,
            case,
            version_label,
            &[(
                "env.yaml",
                &manifest(manifest_name, Some(&stack), None, &[], &[]),
            )],
        )
        .await;
    }

    let labels: Vec<&str> = MANIFESTS
        .iter()
        .map(|(version_label, _, _)| *version_label)
        .collect();
    let composed = compose(&emulator, Some(GROUP_NAME), &labels).await;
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

    for row in teardowns() {
        let case = row.case;
        let mut params: Vec<(&str, &str)> = vec![(row.member, row.value)];
        params.extend(row.extra.iter().copied());
        let refused = emulator.call("TerminateEnvironment", &params).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} and body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "InvalidParameterValue",
            "case {case:?}: expected InvalidParameterValue, got body {}",
            refused.body
        );
        let expected = no_environment_found(row.member, row.value);
        assert_eq!(
            refused.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.error_message()
        );
    }

    // Not even a terminated record exists under the names the manifests asked
    // for: there was never an environment to terminate.
    for (_, _, requested_name) in MANIFESTS {
        let described = emulator
            .call(
                "DescribeEnvironments",
                &[
                    ("EnvironmentNames.member.1", requested_name),
                    ("IncludeDeleted", "true"),
                ],
            )
            .await;
        assert_eq!(
            described.status, 200,
            "case {requested_name:?}: expected 200 from DescribeEnvironments, got {} and body {}",
            described.status, described.body
        );
        assert!(
            composed_environment_names(&described).is_empty(),
            "case {requested_name:?}: no record may exist under the name, got body {}",
            described.body
        );
    }
}
