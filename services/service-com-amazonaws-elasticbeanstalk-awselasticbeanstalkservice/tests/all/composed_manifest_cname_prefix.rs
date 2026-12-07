// SPDX-License-Identifier: CC0-1.0

//! What an environment MANIFEST (`env.yaml`) decides about the environment a
//! launch creates.
//!
//! The rules under test, both over `CreateEnvironment` — the launch this service
//! performs, and the one that takes its definition from a manifest for every
//! member the request leaves out:
//!
//! * The environment is published under the CNAME prefix the manifest declares in
//!   `CName`; a `CNAMEPrefix` the request states is the caller's own statement and
//!   wins over it ("if not specified, the CNAME is generated automatically by
//!   appending a random alphanumeric string to the environment name").
//! * The environment is NAMED by the manifest's `EnvironmentName` when the request
//!   states none, with a trailing `+` completed by the request's `GroupName`:
//!   "specify a group name only if the environment's name is specified in an
//!   environment manifest and not with the environment name parameter".
//!
//! The rows span what the manifest and the request can each say: a declared
//! prefix and none, a declared name and one ending in the placeholder, a request
//! that names a group and one that does not, and a request that states its own
//! prefix.
//!
//! The manifest writer, the version upload and the application fixture are the
//! ones the `composed_environments` suite owns; the harness (the router, the form
//! encoder, the XML reader and the polls) is `lifecycle`'s.

use crate::composed_environments::{given_application, given_version, manifest, APPLICATION};
use crate::harness::{wait_for_described_environment, wait_for_status, Emulator, SOLUTION_STACK};
use crate::lifecycle::TEST_REGION;

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The `EnvironmentStatus` a launch settles in, from the service's own constant.
const READY: &str = eb::state::STATUS_READY;

/// An environment manifest that declares `CName` beside everything the shared
/// writer puts in one.
///
/// `CName` is a member of Elastic Beanstalk's environment-manifest reference,
/// which documents it beside `EnvironmentName`, `SolutionStack`,
/// `EnvironmentTier`, `OptionSettings` and `EnvironmentLinks`, so it is written
/// as a top-level mapping key like those.
fn manifest_with_cname(environment_name: &str, declared_cname: Option<&str>) -> Vec<u8> {
    let mut text = manifest(
        environment_name,
        Some(SOLUTION_STACK.as_str()),
        None,
        &[],
        &[],
    );
    if let Some(declared_cname) = declared_cname {
        text.extend_from_slice(format!("CName: {declared_cname}\n").as_bytes());
    }
    text
}

/// The prefix the published `CNAME` of `environment_name` names, read back the
/// one way this service reads a published value.
async fn published_prefix(emulator: &Emulator, case: &str, environment_name: &str) -> String {
    let described = wait_for_described_environment(emulator, case, environment_name).await;
    let cname = described.value("CNAME").unwrap_or_default().to_string();
    let (region, prefix) = eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
        panic!("case {case:?}: expected the published CNAME to name a prefix, got {cname:?}")
    });
    assert_eq!(
        region, TEST_REGION,
        "case {case:?}: the published CNAME must name this Region, got {cname:?}"
    );
    prefix.to_string()
}

/// RULE: `CreateEnvironment` publishes under the manifest's declared prefix when
/// the request states no `CNAMEPrefix` of its own, and under the request's prefix
/// when it states one — the caller's own statement wins.
#[tokio::test]
async fn a_launch_that_states_no_prefix_takes_the_one_its_manifest_declares() {
    let case = "CreateEnvironment from a version whose manifest declares a prefix";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    given_version(
        &emulator,
        case,
        "v-cml",
        &[(
            "env.yaml",
            &manifest_with_cname("cml-declared", Some("cml-declared-live")),
        )],
    )
    .await;

    // Row 1: no `CNAMEPrefix`, so the manifest's `CName` is the prefix.
    // Row 2: a `CNAMEPrefix` the request states, which wins over the manifest's.
    let rows: [(&str, &str, Option<&str>, &str); 2] = [
        (
            "the manifest's prefix",
            "cml-declared",
            None,
            "cml-declared-live",
        ),
        (
            "the request's own prefix",
            "cml-stated",
            Some("cml-stated-live"),
            "cml-stated-live",
        ),
    ];
    for (row, environment_name, stated_prefix, expected_prefix) in rows {
        let mut params = vec![
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", environment_name),
            ("VersionLabel", "v-cml"),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(stated_prefix) = stated_prefix {
            params.push(("CNAMEPrefix", stated_prefix));
        }
        let created = emulator.call("CreateEnvironment", &params).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}/{row}: expected 200 from CreateEnvironment, got {} and body {}",
            created.status, created.body
        );
        wait_for_status(&emulator, case, environment_name, READY).await;
        let held = published_prefix(&emulator, case, environment_name).await;
        assert_eq!(
            held,
            service_common::data_plane_addressing::dns_label(expected_prefix),
            "case {case:?}/{row}: expected the published prefix {expected_prefix:?}, got {held:?}"
        );
    }
}

/// One row of the naming table: the manifest's `EnvironmentName` as written, the
/// group the request names, and the environment name the launch must take —
/// written out, not recomputed.
struct NameRow {
    case: &'static str,
    version_label: &'static str,
    manifest_name: &'static str,
    group_name: Option<&'static str>,
    environment_name: &'static str,
}

/// RULE: a launch that states no `EnvironmentName` is named by its manifest, and
/// the request's `GroupName` completes a name ending in the placeholder.
#[tokio::test]
async fn a_launch_that_states_no_name_is_named_by_its_manifest() {
    let rows: [NameRow; 3] = [
        NameRow {
            case: "a manifest name the group completes",
            version_label: "v-cmn-group",
            manifest_name: "cmn-api+",
            group_name: Some("ops"),
            environment_name: "cmn-api-ops",
        },
        NameRow {
            case: "a manifest name as written, with no group",
            version_label: "v-cmn-plain",
            manifest_name: "cmn-plain",
            group_name: None,
            environment_name: "cmn-plain",
        },
        NameRow {
            // A request that names no group has no group to complete the
            // placeholder with, so the name is the stem the manifest wrote.
            case: "a manifest name ending in the placeholder, with no group",
            version_label: "v-cmn-stem",
            manifest_name: "cmn-stem+",
            group_name: None,
            environment_name: "cmn-stem",
        },
    ];

    let emulator = Emulator::with_object_storage();
    given_application(&emulator, "setup").await;
    for row in rows {
        let case = row.case;
        given_version(
            &emulator,
            case,
            row.version_label,
            &[("env.yaml", &manifest_with_cname(row.manifest_name, None))],
        )
        .await;

        let mut params = vec![
            ("ApplicationName", APPLICATION),
            ("VersionLabel", row.version_label),
            ("SolutionStackName", SOLUTION_STACK.as_str()),
        ];
        if let Some(group_name) = row.group_name {
            params.push(("GroupName", group_name));
        }
        let created = emulator.call("CreateEnvironment", &params).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected 200 from CreateEnvironment, got {} and body {}",
            created.status, created.body
        );
        assert_eq!(
            created.value("EnvironmentName"),
            Some(row.environment_name),
            "case {case:?}: expected the launch to be named {:?}, got body {}",
            row.environment_name,
            created.body
        );
        // The stored record carries that name too, which is what a later read
        // addresses it by.
        let described =
            wait_for_described_environment(&emulator, case, row.environment_name).await;
        assert_eq!(
            described.value("EnvironmentName"),
            Some(row.environment_name),
            "case {case:?}: the stored environment must carry the manifest's name, got body {}",
            described.body
        );
    }
}
