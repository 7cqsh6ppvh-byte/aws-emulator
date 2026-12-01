// SPDX-License-Identifier: CC0-1.0

//! WHEN the environments a `ComposeEnvironments` call composes exist, and WHAT
//! the call answers about them.
//!
//! The rule under test: this operation "creates or updates a group of
//! environments that each run a separate component of a single application", so
//! which half of it a supplied version label is depends on whether the group
//! already runs the environment that label's `env.yaml` manifest names.
//!
//! * An environment the group does NOT run yet has to be CREATED, and creating
//!   the environments of a group is work the call STARTS rather than work it
//!   completes: at the instant the call answers there is no environment under
//!   that name, so the answer describes none of them and neither does a
//!   `DescribeEnvironments` taken right after it. The clock creates each one,
//!   after which it is described under the name its manifest gave it (a group
//!   template completed by the group), carries that manifest's tier, links and
//!   configuration, and reaches `Ready` like every other launch.
//! * An environment the group ALREADY runs is UPDATED by the call: it exists, so
//!   the call deploys the manifest's version to it and ANSWERS its description.
//! * A name counts once however often it is composed: a second composition of a
//!   name whose creation is still outstanding composes that same environment
//!   rather than a second one under the same name.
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
    compose, described_environments, given_application, given_version, manifest, WORKER_TIER_TYPE,
};
use crate::harness::{wait_for_described_environment, wait_for_status, Emulator, SOLUTION_STACK};

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The group every composition that names one below names.
const GROUP_NAME: &str = "ops";

/// The `EnvironmentStatus` a composed launch settles in, from the service's own
/// constant.
const READY: &str = eb::state::STATUS_READY;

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

/// A composition that has to CREATE the group's environments describes none of
/// them and creates every one of them: the rows naming ONE label.
///
/// Split from [`a_composition_starts_creating_every_environment_of_a_group`]
/// below only so the two halves of the table run beside each other rather than
/// one after the other; both drive [`creates_the_group_it_describes_none_of`].
#[tokio::test]
async fn a_composition_starts_creating_the_environment_it_describes_none_of() {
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
        creates_the_group_it_describes_none_of(row).await;
    }
}

/// The same rule where one call composes SEVERAL manifests — see
/// [`a_composition_starts_creating_the_environment_it_describes_none_of`].
#[tokio::test]
async fn a_composition_starts_creating_every_environment_of_a_group() {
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
        creates_the_group_it_describes_none_of(row).await;
    }
}

/// One row of the table: compose it, and assert the call describes nothing of
/// the group, that nothing of the group exists when it answers, and that the
/// clock then creates every environment the row states.
async fn creates_the_group_it_describes_none_of(row: Creation) {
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
    // The group runs none of these environments yet, so the call has nothing of
    // it to describe.
    let answered = composed.values_at("Environments/member/EnvironmentName");
    assert!(
        answered.is_empty(),
        "case {case:?}: a composition that creates the group describes none of it, got \
         {answered:?} and body {}",
        composed.body
    );
    assert!(
        composed.value("NextToken").is_none(),
        "case {case:?}: an answer with no environment has no page to continue, got body {}",
        composed.body
    );
    // And nothing is described under the composed names either: the creation has
    // only been started.
    let (described, answer) = described_environments(&emulator, case).await;
    let existing = described
        .iter()
        .map(|environment| environment.value("EnvironmentName").unwrap_or_default())
        .collect::<Vec<_>>();
    assert!(
        existing.is_empty(),
        "case {case:?}: no environment of the group exists when the call answers, got \
         {existing:?} and body {}",
        answer.body
    );

    // The clock then creates every one of them, under the name the row states,
    // carrying that manifest's tier and links, and each reaches `Ready` like
    // every other launch.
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

/// A name counts ONCE: a second composition naming an environment whose creation
/// the first one has not finished composes that same environment, so the group
/// ends up with one environment under that name running the version the later
/// composition deployed.
#[tokio::test]
async fn composing_a_name_whose_creation_is_outstanding_composes_that_same_environment() {
    let case = "two compositions of one name before either is created";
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

    // Both calls arrive while the environment the first one started creating
    // does not exist yet, so neither describes one.
    for version_label in ["v-race-1", "v-race-2"] {
        let composed = compose(&emulator, Some(GROUP_NAME), &[version_label]).await;
        assert_eq!(
            composed.status, 200,
            "case {case:?}: expected 200 from ComposeEnvironments for {version_label}, got {} and \
             body {}",
            composed.status, composed.body
        );
        let answered = composed.values_at("Environments/member/EnvironmentName");
        assert!(
            answered.is_empty(),
            "case {case:?}: the composition of {version_label} describes no environment yet, got \
             {answered:?} and body {}",
            composed.body
        );
    }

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
