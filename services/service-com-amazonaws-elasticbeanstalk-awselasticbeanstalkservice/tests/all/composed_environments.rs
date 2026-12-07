// SPDX-License-Identifier: CC0-1.0

//! `ComposeEnvironments` answers an EMPTY environment list and composes nothing.
//!
//! The rule under test: the grouped-environment compose this operation once
//! performed is no longer served, so the call is a SUCCESSFUL NO-OP — whatever
//! version labels it carries, and whatever the environment manifests (`env.yaml`)
//! in those versions' source bundles describe, it is answered HTTP 200 with an
//! `EnvironmentDescriptionsMessage` whose `Environments` list is EMPTY and which
//! carries no `NextToken`, and it leaves the account's environments exactly as
//! they were: no environment is created under the name a manifest asks for, so a
//! `DescribeEnvironments` taken straight after it reports none.
//!
//! The table spans what a composition used to be decided by: how many version
//! labels one call names and whether it names any that resolve, whether a label is
//! repeated, whether the request names a group and whether the manifest's own name
//! is a group template the group would complete, which tier each manifest declares
//! (and whether it declares one), whether a manifest declares links to the other
//! environments of its group, and whether the version a label names was
//! successfully pre-processed.
//!
//! This file owns the manifest writer, the version upload and the composition call
//! the other `composed_*` suites share. The harness (the router, the form encoder,
//! the XML reader, the object-storage upload and the polls) is the one
//! `lifecycle.rs` owns in this same test binary; the archive writer is
//! `application_version_processing.rs`'s.

use crate::application_version_processing::zip_of;
use crate::harness::{wait_for_version_status, Answer, Emulator, SOLUTION_STACK};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every version below is created under.
pub(crate) const APPLICATION: &str = "composed-app";

/// The bucket a version's source bundle is uploaded into: one per version, so
/// each upload creates the bucket it writes into and no suite depends on the
/// order its uploads ran in.
fn bundle_bucket(version_label: &str) -> String {
    format!("eb-composed-bundles-{version_label}")
}

/// The key every source bundle is uploaded under in its own bucket.
const BUNDLE_KEY: &str = "bundles/bundle.zip";

/// The `EnvironmentTier$Type` of the worker tier, from that member's own
/// documentation ("For Worker tier — `SQS/HTTP`"): the type a manifest declares
/// beside `EnvironmentTier$Name` `Worker`.
pub(crate) const WORKER_TIER_TYPE: &str = "SQS/HTTP";

/// The namespace and the option that name the IAM instance profile an
/// environment's instances are given, as Elastic Beanstalk's published
/// configuration-option reference spells them
/// (`aws:autoscaling:launchconfiguration` / `IamInstanceProfile`), and the
/// profile every manifest here associates with its environment — what a launch
/// read out of a manifest would need to be provisioned at all.
const LAUNCH_CONFIGURATION: &str = "aws:autoscaling:launchconfiguration";
/// See [`LAUNCH_CONFIGURATION`].
const IAM_INSTANCE_PROFILE: &str = "IamInstanceProfile";
/// See [`LAUNCH_CONFIGURATION`].
const INSTANCE_PROFILE: &str = "eb-ec2-role";

/// An environment manifest, as Elastic Beanstalk's environment-manifest
/// reference lays `env.yaml` out: the configuration-template version, the
/// environment's name, the solution stack to use, the tier, the option settings
/// by namespace and the links to the other environments of the group.
///
/// Every manifest associates [`INSTANCE_PROFILE`] with its environment's
/// instances, so a manifest here is one nothing but the withdrawal of the
/// composition stops.
///
/// Built here rather than held as a constant because the solution stack a
/// manifest names is read off the service's own published catalogue.
pub(crate) fn manifest(
    environment_name: &str,
    solution_stack: Option<&str>,
    tier: Option<(&str, &str)>,
    settings: &[(&str, &str, &str)],
    links: &[(&str, &str)],
) -> Vec<u8> {
    let mut text = String::from("AWSConfigurationTemplateVersion: 1.1.0.0\n");
    text.push_str(&format!("EnvironmentName: {environment_name}\n"));
    if let Some(solution_stack) = solution_stack {
        text.push_str(&format!("SolutionStack: {solution_stack}\n"));
    }
    if let Some((name, kind)) = tier {
        text.push_str(&format!(
            "EnvironmentTier:\n  Name: {name}\n  Type: {kind}\n"
        ));
    }
    text.push_str("OptionSettings:\n");
    text.push_str(&format!(
        "  {LAUNCH_CONFIGURATION}:\n    {IAM_INSTANCE_PROFILE}: '{INSTANCE_PROFILE}'\n"
    ));
    for (namespace, option_name, value) in settings {
        text.push_str(&format!(
            "  {namespace}:\n    {option_name}: '{value}'\n"
        ));
    }
    if !links.is_empty() {
        text.push_str("EnvironmentLinks:\n");
        for (link_name, target) in links {
            text.push_str(&format!("  \"{link_name}\": \"{target}\"\n"));
        }
    }
    text.into_bytes()
}

/// Create the application every version below is created under.
pub(crate) async fn given_application(emulator: &Emulator, case: &str) {
    let created = emulator
        .call("CreateApplication", &[("ApplicationName", APPLICATION)])
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateApplication, got {} and body {}",
        created.status, created.body
    );
}

/// Create a version of the application that nothing pre-processed: no source
/// bundle and no `Process`, so it sits at `Unprocessed`.
async fn given_sampled_version(emulator: &Emulator, case: &str, version_label: &str) {
    let created = emulator
        .call(
            "CreateApplicationVersion",
            &[
                ("ApplicationName", APPLICATION),
                ("VersionLabel", version_label),
            ],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateApplicationVersion for {version_label:?}, got {} \
         and body {}",
        created.status, created.body
    );
}

/// Upload a source bundle carrying `files`, create the application version
/// `version_label` from it with pre-processing turned on, and wait until the
/// version has been successfully processed — the state a client that is about to
/// call this operation has reached, since the manifest a version carries is what
/// its pre-processing validates.
pub(crate) async fn given_version(
    emulator: &Emulator,
    case: &str,
    version_label: &str,
    files: &[(&str, &[u8])],
) {
    let bucket = bundle_bucket(version_label);
    emulator
        .put_object(&bucket, BUNDLE_KEY, &zip_of(files))
        .await;
    let created = emulator
        .call(
            "CreateApplicationVersion",
            &[
                ("ApplicationName", APPLICATION),
                ("VersionLabel", version_label),
                ("SourceBundle.S3Bucket", &bucket),
                ("SourceBundle.S3Key", BUNDLE_KEY),
                ("Process", "true"),
            ],
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from CreateApplicationVersion for {version_label:?}, got {} \
         and body {}",
        created.status, created.body
    );
    wait_for_version_status(
        emulator,
        case,
        APPLICATION,
        version_label,
        eb::state::VERSION_STATUS_PROCESSED,
    )
    .await;
}

/// Call the operation with the `version_labels` the row carries, and with
/// `group_name` where the row names one.
pub(crate) async fn compose(
    emulator: &Emulator,
    group_name: Option<&str>,
    version_labels: &[&str],
) -> Answer {
    let mut params: Vec<(String, String)> = vec![(
        "ApplicationName".to_string(),
        APPLICATION.to_string(),
    )];
    if let Some(group_name) = group_name {
        params.push(("GroupName".to_string(), group_name.to_string()));
    }
    for (index, version_label) in version_labels.iter().enumerate() {
        params.push((
            format!("VersionLabels.member.{}", index + 1),
            (*version_label).to_string(),
        ));
    }
    let params: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    emulator.call("ComposeEnvironments", &params).await
}

/// The environments `DescribeEnvironments` reports for this application, as the
/// elements they were read from, so a read asserts on the STORED record rather
/// than on what the call answered.
pub(crate) async fn described_environments(
    emulator: &Emulator,
    case: &str,
) -> (Vec<Answer>, Answer) {
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[("ApplicationName", APPLICATION)],
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
        described.status, described.body
    );
    let environments = described.elements_at("Environments/member");
    (environments, described)
}

/// The environment names an answer describes, in the order it reported them.
///
/// Read per MEMBER rather than as one flat list of names, because a member that
/// declares links carries an `EnvironmentName` inside each of them too: the
/// environment's own is the first one of its member element.
pub(crate) fn composed_environment_names(answer: &Answer) -> Vec<String> {
    answer
        .elements_at("Environments/member")
        .iter()
        .map(|environment| {
            environment
                .value("EnvironmentName")
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Whether `body` carries an element named `element` at all, including an empty
/// one — so an answer reporting a continuation token with no text still counts
/// as reporting one.
pub(crate) fn reports(body: &str, element: &str) -> bool {
    let needle = format!("<{element}");
    body.match_indices(&needle).any(|(at, _)| {
        body[at + needle.len()..]
            .chars()
            .next()
            .is_some_and(|next| next == '>' || next.is_whitespace())
    })
}

/// The web tier, as a manifest's `EnvironmentTier` declares it.
const WEB_SERVER_TIER: Option<(&str, &str)> = Some((
    eb::state::TIER_NAME_WEB_SERVER,
    eb::state::TIER_TYPE_STANDARD,
));
/// The worker tier, beside [`WEB_SERVER_TIER`].
const WORKER_TIER: Option<(&str, &str)> = Some((eb::state::TIER_NAME_WORKER, WORKER_TIER_TYPE));

/// One manifest a row uploads: the version label whose source bundle carries it,
/// the `EnvironmentName` it declares, the tier it declares (none where it is
/// `None`) and the links it declares as the manifest writes them.
type ManifestRow = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
    &'static [(&'static str, &'static str)],
);

/// One row of the table: the manifests it uploads, the labels the request
/// carries, the group it names, and the environment names the manifests ask for
/// — written out rather than recomputed, since what the row asserts is that no
/// environment exists under any of them.
struct Row {
    case: &'static str,
    manifests: &'static [ManifestRow],
    /// A version label of this application that nothing pre-processed, where the
    /// row has one.
    sampled: Option<&'static str>,
    group_name: Option<&'static str>,
    labels: &'static [&'static str],
    requested: &'static [&'static str],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one manifest naming a plain environment",
            manifests: &[("ce-v-solo", "ce-solo", None, &[])],
            sampled: None,
            group_name: None,
            labels: &["ce-v-solo"],
            requested: &["ce-solo"],
        },
        Row {
            case: "a two-tier manifest set whose names a group completes, linked to each other",
            manifests: &[
                (
                    "ce-v-front",
                    "ce-front+",
                    WEB_SERVER_TIER,
                    &[("WORKERQUEUE", "ce-worker+")],
                ),
                ("ce-v-worker", "ce-worker+", WORKER_TIER, &[]),
            ],
            sampled: None,
            group_name: Some("dev"),
            labels: &["ce-v-front", "ce-v-worker"],
            requested: &["ce-front-dev", "ce-worker-dev"],
        },
        Row {
            case: "the same two manifests under another group",
            manifests: &[],
            sampled: None,
            group_name: Some("prod"),
            labels: &["ce-v-front", "ce-v-worker"],
            requested: &["ce-front-prod", "ce-worker-prod"],
        },
        Row {
            case: "one label repeated, beside a group name the manifest needs none of",
            manifests: &[],
            sampled: None,
            group_name: Some("dev"),
            labels: &["ce-v-solo", "ce-v-solo"],
            requested: &["ce-solo"],
        },
        Row {
            case: "a label no version of the application carries",
            manifests: &[],
            sampled: None,
            group_name: None,
            labels: &["ce-v-never"],
            requested: &[],
        },
        Row {
            case: "a label of a version nothing pre-processed",
            manifests: &[],
            sampled: Some("ce-v-raw"),
            group_name: Some("dev"),
            labels: &["ce-v-raw"],
            requested: &[],
        },
    ]
}

/// RULE: every one of those requests is served, answers an EMPTY environment
/// list with no continuation token, and composes nothing.
#[tokio::test]
async fn a_composition_answers_an_empty_environment_list_and_composes_nothing() {
    // ONE emulator for the whole table: a call that composes nothing cannot
    // leave a row's answer to decide the next one, and the assertions below
    // check exactly that.
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, "the table's application").await;
    let stack = SOLUTION_STACK.as_str().to_string();

    for row in rows() {
        let case = row.case;
        for (version_label, manifest_name, tier, links) in row.manifests {
            given_version(
                &emulator,
                case,
                version_label,
                &[(
                    "env.yaml",
                    &manifest(manifest_name, Some(&stack), *tier, &[], links),
                )],
            )
            .await;
        }
        if let Some(version_label) = row.sampled {
            given_sampled_version(&emulator, case, version_label).await;
        }

        let composed = compose(&emulator, row.group_name, row.labels).await;
        assert_eq!(
            composed.status, 200,
            "case {case:?}: expected HTTP 200 from ComposeEnvironments, got {} and body {}",
            composed.status, composed.body
        );
        assert!(
            composed_environment_names(&composed).is_empty(),
            "case {case:?}: expected no environment description, got {:?} and body {}",
            composed_environment_names(&composed),
            composed.body
        );
        assert!(
            !reports(&composed.body, "NextToken"),
            "case {case:?}: expected no continuation token, got body {}",
            composed.body
        );

        // And nothing was composed: neither under the names the manifests asked
        // for nor anywhere in the application.
        if !row.requested.is_empty() {
            let params: Vec<(String, String)> = row
                .requested
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    (
                        format!("EnvironmentNames.member.{}", index + 1),
                        (*name).to_string(),
                    )
                })
                .chain([("IncludeDeleted".to_string(), "false".to_string())])
                .collect();
            let params: Vec<(&str, &str)> = params
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let described = emulator.call("DescribeEnvironments", &params).await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
                described.status, described.body
            );
            assert!(
                composed_environment_names(&described).is_empty(),
                "case {case:?}: expected none of {:?} to exist, got {:?} and body {}",
                row.requested,
                composed_environment_names(&described),
                described.body
            );
        }
        let (environments, described) = described_environments(&emulator, case).await;
        assert!(
            environments.is_empty(),
            "case {case:?}: expected the application to hold no environment, got body {}",
            described.body
        );
    }
}

/// RULE, through what a client reads next: the call records no activity of its
/// own, so the application's event log carries no event for an environment
/// nothing composed.
#[tokio::test]
async fn a_composition_records_no_environment_event() {
    let case = "a two-tier manifest set";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    let stack = SOLUTION_STACK.as_str().to_string();
    given_version(
        &emulator,
        case,
        "ce-ev-front",
        &[(
            "env.yaml",
            &manifest(
                "ce-ev-front+",
                Some(&stack),
                WEB_SERVER_TIER,
                &[],
                &[("WORKERQUEUE", "ce-ev-worker+")],
            ),
        )],
    )
    .await;
    given_version(
        &emulator,
        case,
        "ce-ev-worker",
        &[(
            "env.yaml",
            &manifest("ce-ev-worker+", Some(&stack), WORKER_TIER, &[], &[]),
        )],
    )
    .await;

    let before = environment_events(&emulator, case).await;
    let composed = compose(&emulator, Some("dev"), &["ce-ev-front", "ce-ev-worker"]).await;
    assert_eq!(
        composed.status, 200,
        "case {case:?}: expected HTTP 200 from ComposeEnvironments, got {} and body {}",
        composed.status, composed.body
    );
    let after = environment_events(&emulator, case).await;
    assert_eq!(
        after, before,
        "case {case:?}: the call must record no environment event, got {after:?} after {before:?}"
    );
    assert!(
        after.is_empty(),
        "case {case:?}: no environment exists to record an event for, got {after:?}"
    );
}

/// The environments the application's event log names: an event an environment
/// of this application produced carries that environment's name, so an empty
/// list is a log with no environment activity in it at all.
async fn environment_events(emulator: &Emulator, case: &str) -> Vec<String> {
    let events = emulator
        .call("DescribeEvents", &[("ApplicationName", APPLICATION)])
        .await;
    assert_eq!(
        events.status, 200,
        "case {case:?}: expected 200 from DescribeEvents, got {} and body {}",
        events.status, events.body
    );
    events
        .values_at("Events/member/EnvironmentName")
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}
