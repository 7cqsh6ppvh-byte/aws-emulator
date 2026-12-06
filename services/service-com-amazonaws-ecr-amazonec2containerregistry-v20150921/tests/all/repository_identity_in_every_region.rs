// SPDX-License-Identifier: CC0-1.0

//! ONE repository name held by SEVERAL of this account's registries at once, end to end over
//! the wire.
//!
//! The rule under test: **an Amazon ECR registry is one account's in one Region, so the same
//! `repositoryName` created against N Regions is N repositories, and each of the N reports an
//! identity of its OWN — its own `Repository$repositoryArn` and its own
//! `Repository$repositoryUri` ("The URI for the repository. You can use this URI for container
//! image `push` and `pull` operations"), whose authority is the address this emulator serves
//! THAT registry at, so the Region a reference was written for is recoverable from the value
//! alone and no two of the N values coincide.**
//!
//! The documented sources the rows are read against:
//!
//! ```text
//! smithy_query(query="doc",shape="Repository",member="repositoryUri",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="doc",shape="Repository",member="repositoryArn",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! smithy_query(query="shape",shape="RepositoryName",model_path="services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json")
//! ```
//!
//! What this adds to its siblings: `crate::repository_registry_uri` and
//! `crate::repository_uri_identifies_its_registry` drive ONE Region at a time, and their
//! collision walk a PAIR of them. The dimension here is the COUNT — an estate of two, three
//! and five registries holding the one name — so a value that told two Regions apart by
//! accident (an address handed out once and reused, a port reassigned under a later create)
//! cannot pass: the N authorities have to be N different addresses, and each one has to resolve
//! back to the Region whose registry it serves. That last reading is the one ANOTHER service
//! performs on a reference a caller brings in
//! (`state::registry_region_served_at`, used by the compute services to decide which registry
//! of this emulator an image reference addresses), so it is asserted here as a consumer asks
//! it rather than against the composed string.
//!
//! The rows differ along what the rule generalises over: how MANY registries hold the one name
//! (2, 3, 5), which Regions and partitions they are, and the form of the shared repository
//! name. The walk each row makes is the one a multi-Region estate makes: create the name in
//! every Region, have the duplicate create refused in every Region, read every Region back,
//! and then remove the repository from one Region and check the others kept their own
//! identity.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use service_com_amazonaws_ecr_amazonec2containerregistry_v20150921 as ecr;

use crate::wire::{
    assert_published_registry_authority, at, call_in_region, dialled_repository_uri,
    emulator_with_engine, ok_in_region, published_repository_uri, REGISTRY_ID,
};

/// The error a create for a name the ADDRESSED registry already holds is refused with
/// (`CreateRepository` models `RepositoryAlreadyExistsException`).
const ALREADY_EXISTS: &str = "RepositoryAlreadyExistsException";

/// The tag mutability every repository of these rows is created with, so a refused duplicate
/// that quietly rewrote the stored record would show up as a changed setting.
const MUTABILITY: &str = "IMMUTABLE";

/// One estate: the Regions whose registries all hold the same repository name, and that name.
struct Estate {
    case: &'static str,
    /// The Regions the one name is created in, in the order the row creates them.
    regions: &'static [&'static str],
    /// The shared repository name, in one of the forms `RepositoryName`'s pattern admits.
    name: &'static str,
}

/// The estates the rows drive: the COUNT of registries holding one name is what varies —
/// a pair, three, and five — crossed with Regions of four partitions in no sorted order and
/// a different name form each time.
const ESTATES: &[Estate] = &[
    Estate {
        case: "two Regions of one partition",
        regions: &["us-east-2", "ap-south-1"],
        name: "pair",
    },
    Estate {
        case: "three Regions, one of them GovCloud, a namespaced name",
        regions: &["eu-north-1", "us-gov-west-1", "ca-central-1"],
        name: "org/team/service",
    },
    Estate {
        case: "five Regions of four partitions, a punctuated name",
        regions: &[
            "sa-east-1",
            "cn-northwest-1",
            "us-gov-east-1",
            "me-south-1",
            "eusc-de-east-1",
        ],
        name: "a__b.c-1",
    },
];

/// The string at `pointer` in `body`, or a panic naming the case and the body that carried
/// nothing there.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// What one registry of an estate reported for the shared name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    /// `Repository$repositoryUri`, as reported.
    uri: String,
    /// `Repository$repositoryArn`, as reported.
    arn: String,
}

/// Assert the reported `uri` is an address of THIS emulator serving the registry of `region`,
/// with the repository's own name as its path, and that a consumer holding nothing but the
/// authority recovers the Region whose registry answers there.
fn assert_identifies_its_registry(
    case: &str,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    uri: &str,
    region: &str,
    name: &str,
) {
    let (authority, path) = dialled_repository_uri(case, uri);
    assert_eq!(
        path, name,
        "case {case:?}: expected the path of {uri:?} to be the repository's own name {name:?}, \
         got {path:?}"
    );
    assert_published_registry_authority(case, &authority);
    let served = ecr::state::registry_region_served_at(&**engine, &authority);
    assert_eq!(
        served.as_deref(),
        Some(region),
        "case {case:?}: expected the authority {authority:?} of {uri:?} to serve the registry \
         of {region:?}, got {served:?}"
    );
    // The composed value every operation reporting this repository answers with, read off the
    // engine's own record of the socket serving that registry.
    let expected = published_repository_uri(engine, region, name);
    assert_eq!(
        uri, expected,
        "case {case:?}: expected {expected:?}, got {uri:?}"
    );
}

/// Create the shared `name` in every Region of `estate` and answer what each registry
/// reported for it, keyed by Region.
async fn given_the_estate(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    estate: &Estate,
) -> BTreeMap<String, Identity> {
    let mut reported: BTreeMap<String, Identity> = BTreeMap::new();
    for region in estate.regions {
        let case = format!("{}, {} in {region}", estate.case, estate.name);
        let created = ok_in_region(
            router,
            &case,
            region,
            "CreateRepository",
            &json!({"repositoryName": estate.name, "imageTagMutability": MUTABILITY}),
        )
        .await;
        let uri = text(&case, &created, "/repository/repositoryUri");
        let arn = text(&case, &created, "/repository/repositoryArn");
        assert_identifies_its_registry(&case, engine, &uri, region, estate.name);
        let owner = text(&case, &created, "/repository/registryId");
        assert_eq!(
            owner, REGISTRY_ID,
            "case {case:?}: expected the registry of this account, got {owner:?}"
        );
        // Every registry of the estate is the SAME account's, so the Region is what tells one
        // from another, and the ARN names it ("the `arn:aws:ecr` namespace, followed by the
        // region of the repository, Amazon Web Services account ID of the repository owner,
        // repository namespace, and repository name").
        let tail = format!(":ecr:{region}:{REGISTRY_ID}:repository/{}", estate.name);
        assert!(
            arn.starts_with("arn:") && arn.ends_with(&tail),
            "case {case:?}: expected an ARN ending in {tail:?}, got {arn:?}"
        );
        reported.insert((*region).to_string(), Identity { uri, arn });
    }
    reported
}

#[tokio::test]
async fn one_name_in_many_regions_is_many_repositories_with_many_identities() {
    // The estate a multi-Region client builds: the one name created in every Region. No two of
    // the N repositories may share either half of the identity a client addresses them by — the
    // ARN it keys on and the URI it pushes and pulls at — and each URI has to lead back to the
    // registry that holds its own repository.
    for estate in ESTATES {
        let (router, engine) = emulator_with_engine();
        let reported = given_the_estate(&router, &engine, estate).await;
        assert_eq!(
            reported.len(),
            estate.regions.len(),
            "case {:?}: expected one repository per Region, got {reported:?}",
            estate.case
        );

        // Injective in both members: the Region each value was reported for is recovered from
        // the value, so a second Region reporting one already seen is a collapsed identity.
        let mut by_uri: BTreeMap<&str, &str> = BTreeMap::new();
        let mut by_arn: BTreeMap<&str, &str> = BTreeMap::new();
        for (region, identity) in &reported {
            if let Some(seen) = by_uri.insert(identity.uri.as_str(), region.as_str()) {
                panic!(
                    "case {:?}: expected every Region's repositoryUri to differ, but {:?} and \
                     {region:?} both report {:?}",
                    estate.case, seen, identity.uri
                );
            }
            if let Some(seen) = by_arn.insert(identity.arn.as_str(), region.as_str()) {
                panic!(
                    "case {:?}: expected every Region's repositoryArn to differ, but {:?} and \
                     {region:?} both report {:?}",
                    estate.case, seen, identity.arn
                );
            }
        }

        // Every Region reads its own repository back, with the identity its create reported and
        // the settings that create asked for, and holds exactly one repository of the name.
        for (region, identity) in &reported {
            let case = format!("{}, {} read back in {region}", estate.case, estate.name);
            let described = ok_in_region(
                &router,
                &case,
                region,
                "DescribeRepositories",
                &json!({"repositoryNames": [estate.name]}),
            )
            .await;
            let held = at(&described, "/repositories")
                .as_array()
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                held, 1,
                "case {case:?}: expected exactly one repository of this name, got {described}"
            );
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryUri"),
                identity.uri,
                "case {case:?}: expected the read to report the URI the create did, got \
                 {described}"
            );
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryArn"),
                identity.arn,
                "case {case:?}: expected the read to report the ARN the create did, got \
                 {described}"
            );
            assert_eq!(
                text(&case, &described, "/repositories/0/imageTagMutability"),
                MUTABILITY,
                "case {case:?}: expected the stored mutability the create asked for, got \
                 {described}"
            );
            let listed = ok_in_region(
                &router,
                &case,
                region,
                "ListImages",
                &json!({"repositoryName": estate.name}),
            )
            .await;
            let images = at(&listed, "/imageIds")
                .as_array()
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                images, 0,
                "case {case:?}: expected a new repository to hold no images, got {listed}"
            );
            assert_identifies_its_registry(&case, &engine, &identity.uri, region, estate.name);
        }
    }
}

#[tokio::test]
async fn a_refused_duplicate_and_a_removal_leave_every_other_regions_identity_alone() {
    // What the estate does next: the duplicate create is refused in EVERY Region that holds
    // the name, with the code and the sentence AWS words it with, and the repository is then
    // removed from the first Region. Neither touches another Region's repository: each keeps
    // the identity it reported, and the removed one's Region is free to take the name again —
    // at its own registry's address, still unlike every other Region's.
    for estate in ESTATES {
        let (router, engine) = emulator_with_engine();
        let reported = given_the_estate(&router, &engine, estate).await;
        let expected_message = format!(
            "The repository with name '{}' already exists in the registry with id \
             '{REGISTRY_ID}'",
            estate.name
        );

        for region in estate.regions {
            let case = format!("{}, {} refused again in {region}", estate.case, estate.name);
            let refused = call_in_region(
                &router,
                region,
                "CreateRepository",
                &json!({"repositoryName": estate.name}),
            )
            .await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400 for a name this registry holds, got {} with \
                 {:?}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                ALREADY_EXISTS,
                "case {case:?}: expected {ALREADY_EXISTS}, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.message(),
                expected_message,
                "case {case:?}: expected {expected_message:?}, got {:?}",
                refused.message()
            );
        }

        // The refusals changed nothing: every Region still reports its own identity.
        for (region, identity) in &reported {
            let case = format!(
                "{}, {} after the refusals in {region}",
                estate.case, estate.name
            );
            let described = ok_in_region(
                &router,
                &case,
                region,
                "DescribeRepositories",
                &json!({"repositoryNames": [estate.name]}),
            )
            .await;
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryUri"),
                identity.uri,
                "case {case:?}: expected the refused create to leave the published URI alone, \
                 got {described}"
            );
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryArn"),
                identity.arn,
                "case {case:?}: expected the refused create to leave the ARN alone, got \
                 {described}"
            );
        }

        // Remove the repository from the Region the row created first. The echo names that
        // Region's own repository.
        let removed_region = estate.regions[0];
        let case = format!(
            "{}, {} removed in {removed_region}",
            estate.case, estate.name
        );
        let deleted = ok_in_region(
            &router,
            &case,
            removed_region,
            "DeleteRepository",
            &json!({"repositoryName": estate.name}),
        )
        .await;
        let gone = reported
            .get(removed_region)
            .unwrap_or_else(|| panic!("case {case:?}: the estate holds {removed_region:?}"));
        assert_eq!(
            text(&case, &deleted, "/repository/repositoryUri"),
            gone.uri,
            "case {case:?}: expected the delete to echo the repository's own URI, got {deleted}"
        );
        assert_eq!(
            text(&case, &deleted, "/repository/repositoryArn"),
            gone.arn,
            "case {case:?}: expected the delete to echo the repository's own ARN, got {deleted}"
        );

        // Every OTHER Region still holds its own repository, unchanged.
        for region in &estate.regions[1..] {
            let case = format!(
                "{}, {} still in {region} after the removal",
                estate.case, estate.name
            );
            let identity = reported
                .get(*region)
                .unwrap_or_else(|| panic!("case {case:?}: the estate holds {region:?}"));
            let described = ok_in_region(
                &router,
                &case,
                region,
                "DescribeRepositories",
                &json!({"repositoryNames": [estate.name]}),
            )
            .await;
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryUri"),
                identity.uri,
                "case {case:?}: expected another Region's removal to leave this one's URI \
                 alone, got {described}"
            );
            assert_eq!(
                text(&case, &described, "/repositories/0/repositoryArn"),
                identity.arn,
                "case {case:?}: expected another Region's removal to leave this one's ARN \
                 alone, got {described}"
            );
            assert_identifies_its_registry(&case, &engine, &identity.uri, region, estate.name);
        }

        // The name is free again where it was removed, and the repository created for it is
        // published at that registry's address — still its own, unlike every other Region's.
        let case = format!(
            "{}, {} retaken in {removed_region}",
            estate.case, estate.name
        );
        let retaken = ok_in_region(
            &router,
            &case,
            removed_region,
            "CreateRepository",
            &json!({"repositoryName": estate.name}),
        )
        .await;
        let retaken_uri = text(&case, &retaken, "/repository/repositoryUri");
        assert_identifies_its_registry(&case, &engine, &retaken_uri, removed_region, estate.name);
        for region in &estate.regions[1..] {
            let other = reported
                .get(*region)
                .unwrap_or_else(|| panic!("case {case:?}: the estate holds {region:?}"));
            assert_ne!(
                retaken_uri, other.uri,
                "case {case:?}: expected the retaken name to stay unlike {region:?}'s, got \
                 {retaken_uri:?} for both"
            );
        }
    }
}
