// SPDX-License-Identifier: CC0-1.0

//! WHEN the environments a `ComposeEnvironments` call composes exist, and WHAT
//! the call answers about them.
//!
//! The rule under test: this operation "creates or updates a group of
//! environments that each run a separate component of a single application", so
//! which half of it a supplied version label is depends on whether the group
//! already runs the environment that label's `env.yaml` manifest names — and the
//! group's environments are created BY the call either way.
//!
//! * An environment the group does NOT run yet is LAUNCHED by the call: it
//!   EXISTS, `Launching`, at the instant the call answers, so the call describes
//!   it and so does a `DescribeEnvironments` taken right after it, with no
//!   further call needed to bring it into existence. It carries the name its
//!   manifest gave it (a group template completed by the group), that manifest's
//!   tier, links and configuration, and reaches `Ready` like every other launch.
//! * An environment the group ALREADY runs is UPDATED by the call: the
//!   manifest's version is deployed to it and the call answers its description.
//! * A name counts once however often it is composed: a second composition of a
//!   name the first one created deploys to that same environment rather than
//!   creating a second one under the same name.
//!
//! The table spans what the rule generalises over: how many labels one call
//! names, whether a manifest's name is a group template or a plain name and
//! whether a group name is supplied at all, which tier each manifest declares
//! (or none), and whether a manifest declares links.
//!
//! The manifest writer, the version upload and the composition call are the ones
//! the `composed_environments` suite owns; the harness (the router, the form
//! encoder, the XML reader and the polls) is `lifecycle`'s. What each composed
//! environment carries once it exists is that suite's subject — this one owns
//! WHEN it exists and what the call says about it.

use crate::composed_environments::{
    compose, composed_environment_names, described_environments, given_application, given_version,
    manifest, WORKER_TIER_TYPE,
};
use crate::harness::{wait_for_described_environment, wait_for_status, Emulator, SOLUTION_STACK};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The group every composition that names one below names.
const GROUP_NAME: &str = "ops";

/// The `EnvironmentStatus` a composed launch settles in, from the service's own
/// constant.
const READY: &str = eb::state::STATUS_READY;

/// And the one it starts in, the instant the composing call answers.
const LAUNCHING: &str = eb::state::STATUS_LAUNCHING;

/// One manifest of a row: the version label whose source bundle carries it, its
/// `EnvironmentName`, the tier it declares (none where it is `None`), the links
/// it declares as the manifest writes them, and the environment name it must be
/// created under — written out, not recomputed.
type ManifestRow = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
    &'static [(&'static str, &'static str)],
    &'static str,
);

/// One row of the table: the case, the group name the request carries, and the
/// manifests it composes.
struct Creation {
    case: &'static str,
    group_name: Option<&'static str>,
    manifests: &'static [ManifestRow],
}

/// The web tier, as a manifest's `EnvironmentTier` declares it.
const WEB_SERVER_TIER: Option<(&str, &str)> = Some((
    eb::state::TIER_NAME_WEB_SERVER,
    eb::state::TIER_TYPE_STANDARD,
));
/// The worker tier, beside [`WEB_SERVER_TIER`].
const WORKER_TIER: Option<(&str, &str)> = Some((eb::state::TIER_NAME_WORKER, WORKER_TIER_TYPE));

/// Upload one version per manifest of the row.
async fn given_manifests(emulator: &Emulator, case: &str, manifests: &[ManifestRow]) {
    for (version_label, manifest_name, tier, links, _) in manifests {
        given_version(
            emulator,
            case,
            version_label,
            &[(
                "env.yaml",
                &manifest(
                    manifest_name,
                    Some(SOLUTION_STACK.as_str()),
                    *tier,
                    &[],
                    links,
                ),
            )],
        )
        .await;
    }
}

/// A composition CREATES the group's environments, describes every one of them
/// and leaves each one readable straight away: the rows naming ONE label.
///
/// Split from [`a_composition_creates_every_environment_of_a_group`]
/// below only so the two halves of the table run beside each other rather than
/// one after the other; both drive [`creates_the_group_it_describes`].
#[tokio::test]
async fn a_composition_creates_the_environment_it_describes() {
    let rows: [Creation; 2] = [
        Creation {
            case: "one label, a plain name, no group name",
            group_name: None,
            manifests: &[("v-solo", "cg-solo", None, &[], "cg-solo")],
        },
        Creation {
            case: "one label whose template name the group completes",
            group_name: Some(GROUP_NAME),
            manifests: &[("v-api", "cg-api+", WEB_SERVER_TIER, &[], "cg-api-ops")],
        },
    ];
    for row in rows {
        creates_the_group_it_describes(row).await;
    }
}

/// The same rule where one call composes SEVERAL manifests — see
/// [`a_composition_creates_the_environment_it_describes`].
#[tokio::test]
async fn a_composition_creates_every_environment_of_a_group() {
    let rows: [Creation; 2] = [
        Creation {
            case: "two labels, both templates, the web one linking the worker",
            group_name: Some(GROUP_NAME),
            manifests: &[
                (
                    "v-front",
                    "cg-front+",
                    WEB_SERVER_TIER,
                    &[("WORKERQUEUE", "cg-worker+")],
                    "cg-front-ops",
                ),
                ("v-worker", "cg-worker+", WORKER_TIER, &[], "cg-worker-ops"),
            ],
        },
        Creation {
            case: "two labels, a template beside a plain name",
            group_name: Some(GROUP_NAME),
            manifests: &[
                ("v-edge", "cg-edge+", WEB_SERVER_TIER, &[], "cg-edge-ops"),
                ("v-store", "cg-store", None, &[], "cg-store"),
            ],
        },
    ];
    for row in rows {
        creates_the_group_it_describes(row).await;
    }
}

/// One row of the table: compose it, and assert the call describes every
/// environment of the group as a launch, that each one exists the moment it
/// answers, and that each then carries what the row states and reaches `Ready`.
async fn creates_the_group_it_describes(row: Creation) {
    let Creation {
        case,
        group_name,
        manifests,
    } = row;
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    given_manifests(&emulator, case, manifests).await;

    let labels = manifests
        .iter()
        .map(|(version_label, _, _, _, _)| *version_label)
        .collect::<Vec<_>>();
    let composed = compose(&emulator, group_name, &labels).await;
    assert_eq!(
        composed.status, 200,
        "case {case:?}: expected 200 from ComposeEnvironments, got {} and body {}",
        composed.status, composed.body
    );
    // The group's environments are created by this call, so it describes every
    // one of them — in the order its labels named them — each in the status a
    // launch starts in.
    let answered = composed_environment_names(&composed);
    let expected = manifests
        .iter()
        .map(|(_, _, _, _, environment_name)| (*environment_name).to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        answered, expected,
        "case {case:?}: a composition must describe the environments it composed, got \
         {answered:?} and body {}",
        composed.body
    );
    let statuses = composed.values_at("Environments/member/Status");
    assert_eq!(
        statuses,
        vec![LAUNCHING; manifests.len()],
        "case {case:?}: every environment the composition launched reports {LAUNCHING}, got \
         {statuses:?} and body {}",
        composed.body
    );
    assert!(
        composed.value("NextToken").is_none(),
        "case {case:?}: every composed environment is reported, so there is no page to continue, \
         got body {}",
        composed.body
    );
    // And each one EXISTS from the instant the call answered: the very next read
    // reports it, with no further call needed to bring it into existence.
    let (described, answer) = described_environments(&emulator, case).await;
    let mut existing = described
        .iter()
        .map(|environment| {
            environment
                .value("EnvironmentName")
                .unwrap_or_default()
                .to_string()
        })
        .collect::<Vec<_>>();
    existing.sort_unstable();
    let mut expected_existing = expected.clone();
    expected_existing.sort_unstable();
    assert_eq!(
        existing, expected_existing,
        "case {case:?}: every environment of the group must exist when the call answers, got \
         {existing:?} and body {}",
        answer.body
    );

    // Each one then carries the tier and links its own manifest declared and
    // reaches `Ready` like every other launch.
    for (_, _, tier, links, environment_name) in manifests {
        let created = wait_for_described_environment(&emulator, case, environment_name).await;
        assert_eq!(
            created.value("EnvironmentName"),
            Some(*environment_name),
            "case {case:?}: expected the environment the manifest named, got body {}",
            created.body
        );
        let (tier_name, tier_type) = tier.unwrap_or((
            eb::state::TIER_NAME_WEB_SERVER,
            eb::state::TIER_TYPE_STANDARD,
        ));
        assert_eq!(
            (created.value("Tier/Name"), created.value("Tier/Type")),
            (Some(tier_name), Some(tier_type)),
            "case {case:?}: {environment_name} must report its manifest's tier, got body {}",
            created.body
        );
        let declared = created.elements_at("EnvironmentLinks/member");
        let wired = declared
            .iter()
            .map(|link| link.value("LinkName").unwrap_or_default())
            .collect::<Vec<_>>();
        let expected = links
            .iter()
            .map(|(link_name, _)| *link_name)
            .collect::<Vec<_>>();
        assert_eq!(
            wired, expected,
            "case {case:?}: {environment_name} must report the links its manifest declared, got \
             {wired:?} and body {}",
            created.body
        );
        wait_for_status(&emulator, case, environment_name, READY).await;
    }

    // The group the application holds is exactly the environments the
    // composition created.
    let (described, answer) = described_environments(&emulator, case).await;
    let mut stored = described
        .iter()
        .map(|environment| environment.value("EnvironmentName").unwrap_or_default())
        .collect::<Vec<_>>();
    stored.sort_unstable();
    let mut expected = manifests
        .iter()
        .map(|(_, _, _, _, environment_name)| *environment_name)
        .collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(
        stored, expected,
        "case {case:?}: expected the application to hold {expected:?}, got {stored:?} and body {}",
        answer.body
    );
}

/// The UPDATE half: a composition of a group that already RUNS the environment
/// its manifest names deploys to that environment and answers its description,
/// because that environment exists.
#[tokio::test]
async fn a_composition_of_a_running_environment_answers_the_environment_it_updated() {
    let case = "a group composed again once it is running";
    let manifests: &[ManifestRow] = &[("v-up", "cg-up", WEB_SERVER_TIER, &[], "cg-up")];
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    given_manifests(&emulator, case, manifests).await;
    given_version(
        &emulator,
        case,
        "v-up-2",
        &[(
            "env.yaml",
            &manifest("cg-up", Some(SOLUTION_STACK.as_str()), WEB_SERVER_TIER, &[], &[]),
        )],
    )
    .await;

    let created = compose(&emulator, None, &["v-up"]).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200 from the first ComposeEnvironments, got {} and body {}",
        created.status, created.body
    );
    wait_for_status(&emulator, case, "cg-up", READY).await;
    let running = wait_for_described_environment(&emulator, case, "cg-up").await;
    let environment_id = running
        .value("EnvironmentId")
        .unwrap_or_default()
        .to_string();

    let updated = compose(&emulator, None, &["v-up-2"]).await;
    assert_eq!(
        updated.status, 200,
        "case {case:?}: expected 200 from the second ComposeEnvironments, got {} and body {}",
        updated.status, updated.body
    );
    assert_eq!(
        (
            updated.value("Environments/member/EnvironmentName"),
            updated.value("Environments/member/EnvironmentId"),
            updated.value("Environments/member/VersionLabel"),
        ),
        (
            Some("cg-up"),
            Some(environment_id.as_str()),
            Some("v-up-2")
        ),
        "case {case:?}: an update must answer the environment it deployed to, got body {}",
        updated.body
    );
    wait_for_status(&emulator, case, "cg-up", READY).await;
    let (described, answer) = described_environments(&emulator, case).await;
    assert_eq!(
        described.len(),
        1,
        "case {case:?}: the group must still hold one environment, got body {}",
        answer.body
    );
}

/// A name counts ONCE: a second composition naming the environment the first one
/// created deploys to that same environment — even while that environment is
/// still `Launching` — so the group ends up with one environment under that name
/// running the version the later composition deployed.
#[tokio::test]
async fn composing_a_name_twice_deploys_to_that_same_environment() {
    let case = "two compositions of one name while it is still launching";
    let emulator = Emulator::with_object_storage();
    given_application(&emulator, case).await;
    for version_label in ["v-race-1", "v-race-2"] {
        given_version(
            &emulator,
            case,
            version_label,
            &[(
                "env.yaml",
                &manifest(
                    "cg-race+",
                    Some(SOLUTION_STACK.as_str()),
                    WEB_SERVER_TIER,
                    &[],
                    &[],
                ),
            )],
        )
        .await;
    }

    // The first call CREATES the environment the manifest names and the second
    // one, arriving while it is still launching, composes that SAME environment
    // — so both describe one environment under that name, with the same id.
    let mut composed_ids = Vec::new();
    for version_label in ["v-race-1", "v-race-2"] {
        let composed = compose(&emulator, Some(GROUP_NAME), &[version_label]).await;
        assert_eq!(
            composed.status, 200,
            "case {case:?}: expected 200 from ComposeEnvironments for {version_label}, got {} and \
             body {}",
            composed.status, composed.body
        );
        let answered = composed_environment_names(&composed);
        assert_eq!(
            answered,
            vec!["cg-race-ops".to_string()],
            "case {case:?}: the composition of {version_label} describes the environment it \
             composed, got {answered:?} and body {}",
            composed.body
        );
        composed_ids.push(
            composed
                .value("Environments/member/EnvironmentId")
                .unwrap_or_default()
                .to_string(),
        );
    }
    assert_eq!(
        composed_ids[0], composed_ids[1],
        "case {case:?}: a name composed twice is ONE environment, got {composed_ids:?}"
    );
    assert!(
        !composed_ids[0].is_empty(),
        "case {case:?}: a composed environment must report an id, got {composed_ids:?}"
    );

    wait_for_status(&emulator, case, "cg-race-ops", READY).await;
    let (described, answer) = described_environments(&emulator, case).await;
    let stored = described
        .iter()
        .map(|environment| {
            (
                environment.value("EnvironmentName").unwrap_or_default(),
                environment.value("VersionLabel").unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        stored,
        vec![("cg-race-ops", "v-race-2")],
        "case {case:?}: expected one environment running the version composed last, got \
         {stored:?} and body {}",
        answer.body
    );
}
