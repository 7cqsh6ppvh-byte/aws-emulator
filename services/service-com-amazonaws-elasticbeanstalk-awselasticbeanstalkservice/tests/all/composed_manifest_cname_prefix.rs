// SPDX-License-Identifier: CC0-1.0

//! The CNAME PREFIX a composed environment is published under, and WHEN that
//! environment exists.
//!
//! The rules under test, both over `ComposeEnvironments`:
//!
//! * An environment whose definition comes from an environment manifest
//!   (`env.yaml`) is published under the prefix that manifest declares in
//!   `CName`, with a trailing `+` completed by the request's `GroupName` exactly
//!   as the manifest's `EnvironmentName` is — so the published `CNAME` names the
//!   DECLARED prefix and `CheckDNSAvailability` reports that prefix taken. Only a
//!   manifest that declares none leaves the launch the prefix a launch that
//!   states none gets ("if not specified, the CNAME is generated automatically by
//!   appending a random alphanumeric string to the environment name").
//! * The environments of the group are created BY the composing call: each one
//!   EXISTS when the call answers, so the call describes it and the very next
//!   `DescribeEnvironments` reports it, with no second call needed to bring it
//!   into existence — and it reaches `Ready` on the service's own clock from
//!   there.
//!
//! The first table spans what the prefix rule generalises over: a declared prefix
//! that is nothing like the environment's name, one whose group placeholder the
//! request's group completes, one written in mixed case (a prefix is a host name
//! label, and DNS compares labels case-insensitively), one at the published
//! minimum length of `CNAMEPrefix`, and a manifest that declares none at all. A
//! declared prefix is caller content, so the second table holds it to the
//! conditions every prefix a caller states is held to — the published length of a
//! CNAME prefix, the syntax a host name label carries, and the one-holder claim
//! on a DNS name — one row per condition, at one character outside each published
//! bound, and a test of its own holds two manifests of ONE call to that same
//! one-holder claim. The same rule is then asserted through the OTHER launch that
//! takes its definition from a manifest, `CreateEnvironment`, whose own
//! `CNAMEPrefix` parameter is the caller's statement and wins over the
//! manifest's.
//!
//! The manifest writer, the version upload and the composition call are the ones
//! the `composed_environments` suite owns; the harness (the router, the form
//! encoder, the XML reader and the polls) is `lifecycle`'s.

use crate::composed_environments::{
    compose, composed_environment_names, given_application, given_version, manifest,
};
use crate::harness::{wait_for_described_environment, wait_for_status, Answer, Emulator, SOLUTION_STACK};
use crate::lifecycle::TEST_REGION;

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every version below is created under — the one
/// `composed_environments` uploads into and composes.
const APPLICATION: &str = "composed-app";

/// The `EnvironmentStatus` a composed launch settles in, and the one it starts
/// in, from the service's own constants.
const READY: &str = eb::state::STATUS_READY;
/// See [`READY`].
const LAUNCHING: &str = eb::state::STATUS_LAUNCHING;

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

/// One row of the prefix table: the manifest a version carries, the group the
/// composition names, and the environment and published prefix the row expects —
/// both written out rather than recomputed from the service.
struct PrefixRow {
    case: &'static str,
    version_label: &'static str,
    /// `EnvironmentName`, as the manifest writes it.
    manifest_name: &'static str,
    /// `CName`, as the manifest writes it, or `None` for a manifest that
    /// declares none.
    declared_cname: Option<&'static str>,
    group_name: Option<&'static str>,
    environment_name: &'static str,
    published_prefix: &'static str,
}

/// The prefix the published `CNAME` of `environment_name` names, read back the
/// one way this service reads a published value.
async fn published_prefix(emulator: &Emulator, case: &str, environment_name: &str) -> String {
    let described = wait_for_described_environment(emulator, case, environment_name).await;
    let cname = described
        .value("CNAME")
        .unwrap_or_default()
        .to_string();
    let (region, prefix) = eb::state::environment_address_parts(&cname).unwrap_or_else(|| {
        panic!("case {case:?}: expected the published CNAME to name a prefix, got {cname:?}")
    });
    assert_eq!(
        region, TEST_REGION,
        "case {case:?}: the published CNAME must name this Region, got {cname:?}"
    );
    prefix.to_string()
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

/// RULE: a composed environment is published under the CNAME prefix its own
/// manifest declared (group placeholder completed by the request's group), and
/// only a manifest that declares none leaves it the generated prefix. The prefix
/// it holds is the one `CheckDNSAvailability` then reports as taken.
#[tokio::test]
async fn a_composed_environment_takes_the_cname_prefix_its_manifest_declares() {
    let rows = [
        PrefixRow {
            case: "a declared prefix unlike the environment's name",
            version_label: "cmp-front",
            manifest_name: "cmp-front",
            declared_cname: Some("cmp-shop-live"),
            group_name: None,
            environment_name: "cmp-front",
            published_prefix: "cmp-shop-live",
        },
        PrefixRow {
            // The documented example writes the member with the group-name
            // placeholder (`CName: front-A08G28LG+`), so the group completes a
            // declared prefix exactly as it completes a declared name.
            case: "a declared prefix the group completes",
            version_label: "cmp-api",
            manifest_name: "cmp-api+",
            declared_cname: Some("cmp-api-live+"),
            group_name: Some("ops"),
            environment_name: "cmp-api-ops",
            published_prefix: "cmp-api-live-ops",
        },
        PrefixRow {
            case: "a declared prefix in mixed case",
            version_label: "cmp-mixed",
            manifest_name: "cmp-mixed",
            declared_cname: Some("CMP-Mixed-Live"),
            group_name: None,
            environment_name: "cmp-mixed",
            published_prefix: "CMP-Mixed-Live",
        },
        PrefixRow {
            // Four characters: the published minimum length of a CNAME prefix.
            case: "a declared prefix at the shortest usable length",
            version_label: "cmp-short",
            manifest_name: "cmp-short",
            declared_cname: Some("cmp4"),
            group_name: None,
            environment_name: "cmp-short",
            published_prefix: "cmp4",
        },
        PrefixRow {
            case: "a manifest that declares no prefix",
            version_label: "cmp-plain",
            manifest_name: "cmp-plain",
            declared_cname: None,
            group_name: None,
            environment_name: "cmp-plain",
            published_prefix: "cmp-plain",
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
            &[(
                "env.yaml",
                &manifest_with_cname(row.manifest_name, row.declared_cname),
            )],
        )
        .await;
        let composed = compose(&emulator, row.group_name, &[row.version_label]).await;
        assert_eq!(
            composed.status, 200,
            "case {case:?}: expected 200 from ComposeEnvironments, got {} and body {}",
            composed.status, composed.body
        );
        assert_eq!(
            composed_environment_names(&composed),
            vec![row.environment_name.to_string()],
            "case {case:?}: the composition must describe the environment it composed, got body {}",
            composed.body
        );

        // The launch RESERVES the name from the moment it is composed, so the
        // prefix is already taken here — before the environment is assigned the
        // address it answers at.
        let reserved = dns_availability(&emulator, case, row.published_prefix).await;
        assert_eq!(
            reserved.value("Available"),
            Some("false"),
            "case {case:?}: the prefix {:?} the manifest declared must be held by the composed \
             environment, got body {}",
            row.published_prefix,
            reserved.body
        );

        // And the address it is assigned carries that prefix: as ONE DNS label,
        // since a prefix is a host name label and this service folds it the way
        // it compares it.
        wait_for_status(&emulator, case, row.environment_name, READY).await;
        let held = published_prefix(&emulator, case, row.environment_name).await;
        assert_eq!(
            held,
            service_common::data_plane_addressing::dns_label(row.published_prefix),
            "case {case:?}: expected the published prefix {:?}, got {held:?}",
            row.published_prefix
        );
    }
}

/// RULE: a prefix a manifest declares is held to the conditions every prefix a
/// caller states is held to — the published length of a CNAME prefix, the syntax
/// a host name label carries, and the one-holder claim on a DNS name — so a
/// manifest declaring one no environment can be published under is refused
/// rather than composed under a prefix it did not ask for.
#[tokio::test]
async fn a_declared_prefix_no_environment_can_be_published_under_is_refused() {
    let case = "a manifest declaring an unusable prefix";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;

    // The environment that HOLDS a prefix, so a later manifest declaring the
    // same one is refused for it.
    given_version(
        &emulator,
        case,
        "v-cmr-held",
        &[(
            "env.yaml",
            &manifest_with_cname("cmr-held", Some("cmr-held-live")),
        )],
    )
    .await;
    let held = compose(&emulator, None, &["v-cmr-held"]).await;
    assert_eq!(
        held.status, 200,
        "case {case:?}: expected 200 from the composition that takes the prefix, got {} and body \
         {}",
        held.status, held.body
    );
    wait_for_status(&emulator, case, "cmr-held", READY).await;
    let held_cname = wait_for_described_environment(&emulator, case, "cmr-held")
        .await
        .value("CNAME")
        .unwrap_or_default()
        .to_string();

    // One row per condition a declared prefix can fail, each with the refusal
    // the service states for it. The lengths are the published bounds of a CNAME
    // prefix, one character outside each.
    let rows: Vec<(&str, &str, String, String)> = vec![
        (
            "a prefix no host name label can carry",
            "cmr-illegal",
            "cmr illegal!".to_string(),
            "Invalid CNAME prefix: cmr illegal!. A CNAME prefix can contain only letters, \
             numbers, and hyphens, and cannot start or end with a hyphen."
                .to_string(),
        ),
        (
            "a prefix one character under the published minimum",
            "cmr-short",
            "abc".to_string(),
            "Invalid CNAME prefix: abc. A CNAME prefix must be between 4 and 63 characters."
                .to_string(),
        ),
        (
            "a prefix one character over the published maximum",
            "cmr-long",
            "z".repeat(64),
            format!(
                "Invalid CNAME prefix: {}. A CNAME prefix must be between 4 and 63 characters.",
                "z".repeat(64)
            ),
        ),
        (
            "a prefix a live environment already holds",
            "cmr-taken",
            "cmr-held-live".to_string(),
            format!("DNS name ({held_cname}) is not available."),
        ),
    ];

    for (row, environment_name, declared_cname, expected) in rows {
        let version_label = format!("v-{environment_name}");
        given_version(
            &emulator,
            case,
            &version_label,
            &[(
                "env.yaml",
                &manifest_with_cname(environment_name, Some(&declared_cname)),
            )],
        )
        .await;
        let refused = compose(&emulator, None, &[&version_label]).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}/{row}: expected HTTP 400 from ComposeEnvironments, got {} and body {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "InvalidParameterValue",
            "case {case:?}/{row}: expected InvalidParameterValue, got body {}",
            refused.body
        );
        assert_eq!(
            refused.error_message(),
            expected,
            "case {case:?}/{row}: expected the refusal {expected:?}, got {:?}",
            refused.error_message()
        );
        // And nothing was composed for it: a refused composition leaves no
        // environment behind.
        let described = emulator
            .call(
                "DescribeEnvironments",
                &[("EnvironmentNames.member.1", environment_name)],
            )
            .await;
        assert!(
            described.elements_at("Environments/member").is_empty(),
            "case {case:?}/{row}: a refused composition composes nothing, got body {}",
            described.body
        );
    }
}

/// RULE through the request itself: the one-holder claim on a DNS name covers
/// the prefixes this request has already taken, since the environments it is
/// composing do not exist yet while it resolves them — so two manifests composed
/// in the SAME call that declare one prefix name one DNS name, and the second is
/// refused.
#[tokio::test]
async fn two_manifests_of_one_call_cannot_declare_one_prefix() {
    let case = "two manifests of one call declaring one prefix";
    let shared_prefix = "cms-shared-live";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    let labels = ["v-cms-first", "v-cms-second"];
    for (environment_name, version_label) in ["cms-first", "cms-second"].iter().zip(labels) {
        given_version(
            &emulator,
            case,
            version_label,
            &[(
                "env.yaml",
                &manifest_with_cname(environment_name, Some(shared_prefix)),
            )],
        )
        .await;
    }

    let refused = compose(&emulator, None, &labels).await;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected HTTP 400 from ComposeEnvironments, got {} and body {}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "InvalidParameterValue",
        "case {case:?}: expected InvalidParameterValue, got body {}",
        refused.body
    );
    // The name the shared prefix forms is the one the refusal names: the
    // environment that would carry it does not exist yet, so the name is the one
    // the service reports for the prefix itself in this Region — the very name an
    // environment taking that prefix publishes.
    let message = refused.error_message();
    let named = message
        .strip_prefix("DNS name (")
        .and_then(|rest| rest.strip_suffix(") is not available."))
        .unwrap_or_default();    assert!(
        !named.is_empty(),
        "case {case:?}: expected the refusal to name the DNS name the prefix forms, got {message:?}"
    );
    crate::lifecycle::assert_published_cname(case, named, TEST_REGION, shared_prefix);
    // And the call composed nothing: not even the manifest that named the prefix
    // first.
    for environment_name in ["cms-first", "cms-second"] {
        let described = emulator
            .call(
                "DescribeEnvironments",
                &[("EnvironmentNames.member.1", environment_name)],
            )
            .await;
        assert!(
            described.elements_at("Environments/member").is_empty(),
            "case {case:?}: a refused composition composes nothing, got body {}",
            described.body
        );
    }
}

/// RULE: the environments a composition composes EXIST when the call answers —
/// the call describes them as launches, and the very next read reports them, with
/// no further call needed to bring them into existence — after which they reach
/// `Ready` on the service's clock and the two published addresses can be
/// exchanged.
#[tokio::test]
async fn a_composed_group_exists_when_the_call_answers_and_can_swap_its_declared_cnames() {
    let case = "a two-component group composed in one call";
    let group: [(&str, &str, &str); 2] = [
        ("cmg-front", "cmg-front-live", "v-cmg-front"),
        ("cmg-worker", "cmg-worker-live", "v-cmg-worker"),
    ];
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    for (environment_name, declared_cname, version_label) in group {
        given_version(
            &emulator,
            case,
            version_label,
            &[(
                "env.yaml",
                &manifest_with_cname(environment_name, Some(declared_cname)),
            )],
        )
        .await;
    }

    let labels = group
        .iter()
        .map(|(_, _, version_label)| *version_label)
        .collect::<Vec<_>>();
    let composed = compose(&emulator, None, &labels).await;
    assert_eq!(
        composed.status, 200,
        "case {case:?}: expected 200 from ComposeEnvironments, got {} and body {}",
        composed.status, composed.body
    );
    let names = group
        .iter()
        .map(|(environment_name, _, _)| (*environment_name).to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        composed_environment_names(&composed),
        names,
        "case {case:?}: the composition must describe both environments it composed, got body {}",
        composed.body
    );
    assert_eq!(
        composed.values_at("Environments/member/Status"),
        vec![LAUNCHING; group.len()],
        "case {case:?}: a composed launch reports {LAUNCHING} when the call answers, got body {}",
        composed.body
    );

    // ONE read, taken straight after the composition and never repeated: both
    // environments are there, because the composing call created them.
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[
                ("EnvironmentNames.member.1", names[0].as_str()),
                ("EnvironmentNames.member.2", names[1].as_str()),
            ],
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
        described.status, described.body
    );
    let mut reported = composed_environment_names(&described);
    reported.sort_unstable();
    let mut expected = names.clone();
    expected.sort_unstable();
    assert_eq!(
        reported, expected,
        "case {case:?}: both composed environments must exist on the first read after the call, \
         got {reported:?} and body {}",
        described.body
    );

    // Each then reaches `Ready` on the service's own clock and is published
    // under the prefix ITS manifest declared.
    for (environment_name, declared_cname, _) in group {
        wait_for_status(&emulator, case, environment_name, READY).await;
        let held = published_prefix(&emulator, case, environment_name).await;
        assert_eq!(
            held,
            service_common::data_plane_addressing::dns_label(declared_cname),
            "case {case:?}: expected {environment_name} to publish the declared prefix \
             {declared_cname:?}, got {held:?}"
        );
    }

    // And the two declared addresses can be exchanged, which is what a group's
    // blue/green swap rests on: each environment answers at the other's name.
    let swapped = emulator
        .call(
            "SwapEnvironmentCNAMEs",
            &[
                ("SourceEnvironmentName", names[0].as_str()),
                ("DestinationEnvironmentName", names[1].as_str()),
            ],
        )
        .await;
    assert_eq!(
        swapped.status, 200,
        "case {case:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        swapped.status, swapped.body
    );
    for (environment_name, _, _) in group {
        let traded = group
            .iter()
            .find(|(other, _, _)| *other != environment_name)
            .map(|(_, declared_cname, _)| *declared_cname)
            .expect("the other environment of the pair");
        let held = published_prefix(&emulator, case, environment_name).await;
        assert_eq!(
            held,
            service_common::data_plane_addressing::dns_label(traded),
            "case {case:?}: after the swap {environment_name} must answer at {traded:?}, got \
             {held:?}"
        );
    }
}

/// The same rule through the OTHER launch that takes its definition from a
/// manifest: `CreateEnvironment` publishes under the manifest's declared prefix
/// when the request states no `CNAMEPrefix` of its own, and under the request's
/// prefix when it states one — the caller's own statement wins.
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
