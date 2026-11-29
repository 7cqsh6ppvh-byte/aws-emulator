// SPDX-License-Identifier: CC0-1.0

//! Tests for WHICH base-image release an unpinned build is placed on, driven over the
//! same router the emulator boots.
//!
//! RULE: `baseImageVersion` is "the specific version of the base MicroVM image to use"
//! (`smithy_query(query="operation",operation="CreateMicrovmImage,UpdateMicrovmImage")`),
//! optional on the request, so a request that pins one is recorded with the version it
//! pinned, verbatim, and a request that pins NONE is resolved from the base image it
//! NAMED: for an AWS-managed base image, the release shipped by the newest generation of
//! that base image the catalogue had PUBLISHED at the instant the build was accepted —
//! both the generation's release and the instant AWS published it are the catalogue's own
//! data (`state::MANAGED_BASE_IMAGE_VERSIONS`), so a build accepted while an earlier
//! generation was the newest sits on that earlier release and one accepted after AWS
//! publishes a further generation sits on the newer one, and a build is never placed on a
//! generation that was not published yet.
//!
//! RULE: the resolution is taken ONCE, when the version record is written, and stored, so
//! the create response, the configuration update that mints a further version, the status
//! update, the single-version read and the version listing row all report the one
//! pedigree — which is why both versions of one image carry the same base release even
//! though their own `imageVersion`s differ.
//!
//! Each test states its rule and exercises it over a SET of inputs; the values any one row
//! happens to carry are examples, not the specification. The catalogue rows the instant
//! table is built from are read off `state::MANAGED_BASE_IMAGE_VERSIONS` rather than
//! written out here. The wire harness (`emulator`, `call`, `image_body`, …) is the one
//! `microvm_lifecycle` owns.

use std::time::SystemTime;

use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::state::{
    image_state_admits_update, managed_base_image_arn, managed_base_image_release_as_of,
    FIRST_IMAGE_VERSION, MANAGED_BASE_IMAGE_IDS, MANAGED_BASE_IMAGE_VERSIONS,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::microvm_lifecycle::{as_uri_value, call, emulator, image_body, poll_until, REGION};

/// The catalogue rows for the base image `image_id`, as `(generation, release,
/// published at as epoch milliseconds)` ordered by the instant AWS published them —
/// read off the catalogue's own table ([`MANAGED_BASE_IMAGE_VERSIONS`]), which is the
/// data the resolution under test reads.
fn published_generations(image_id: &str) -> Vec<(&'static str, &'static str, i64)> {
    let mut rows: Vec<(&'static str, &'static str, i64)> = MANAGED_BASE_IMAGE_VERSIONS
        .iter()
        .filter(|(id, ..)| *id == image_id)
        .map(|(_, generation, release, published_at, _)| (*generation, *release, *published_at))
        .collect();
    rows.sort_by_key(|(_, _, published_at)| *published_at);
    rows
}

/// `millis` since the Unix epoch as the wire instant type this service keeps.
fn at_millis(millis: i64) -> DateTime {
    DateTime::from_millis(millis)
}

/// RULE: the release an unpinned build on a managed base image is placed on is the one
/// shipped by the newest generation the catalogue had published AS OF the call — read from
/// the catalogue's own publication instants, so the answer moves only when AWS publishes
/// a generation, and a call that precedes every generation of that base image resolves
/// nothing at all.
#[test]
fn an_unpinned_build_resolves_the_release_published_as_of_the_call() {
    for image_id in MANAGED_BASE_IMAGE_IDS {
        let generations = published_generations(image_id);
        assert!(
            !generations.is_empty(),
            "case {image_id:?}: the catalogue publishes at least one generation of it"
        );

        // Rows: each published generation's own instant, the millisecond BEFORE it (where
        // the generation before it is still the newest), the millisecond after it, the
        // instant before the catalogue published anything at all, and an instant far past
        // the newest generation.
        let mut rows: Vec<(String, DateTime, Option<&'static str>)> = Vec::new();
        let (_, _, first_published) = generations[0];
        rows.push((
            "the millisecond before the first generation was published".to_string(),
            at_millis(first_published - 1),
            None,
        ));
        for (index, (generation, release, published_at)) in generations.iter().enumerate() {
            let previous = index
                .checked_sub(1)
                .map(|earlier| generations[earlier].1);
            rows.push((
                format!("the instant generation {generation:?} was published"),
                at_millis(*published_at),
                Some(release),
            ));
            rows.push((
                format!("a millisecond after generation {generation:?} was published"),
                at_millis(published_at + 1),
                Some(release),
            ));
            rows.push((
                format!("the millisecond before generation {generation:?} was published"),
                at_millis(published_at - 1),
                previous,
            ));
        }
        let (newest_generation, newest_release, newest_published) = generations[generations.len() - 1];
        rows.push((
            format!("a year past the newest generation {newest_generation:?}"),
            at_millis(newest_published + 365 * 24 * 60 * 60 * 1_000),
            Some(newest_release),
        ));

        for (case, at, expected) in rows {
            let resolved = managed_base_image_release_as_of(image_id, at);
            assert_eq!(
                resolved, expected,
                "case {image_id:?} / {case}: expected {expected:?}, got {resolved:?}"
            );
        }
    }

    // A base image the catalogue does not publish ships nothing at any instant, so there
    // is no release to resolve for it whatever the clock says.
    for case in ["al2023-99", "not-a-base-image", ""] {
        let resolved = managed_base_image_release_as_of(case, DateTime::from(SystemTime::now()));
        assert_eq!(
            resolved, None,
            "case {case:?}: an unpublished base image resolves no release, got {resolved:?}"
        );
    }
}

/// Look at the image `identifier` names until its own lifecycle work has SETTLED, which
/// is the condition a configuration update needs (`state::image_state_admits_update`).
/// Polled rather than waited out: what is under test is the pedigree a version records,
/// never how quickly a build settles.
async fn poll_until_updatable(router: &MultiServiceRouter, identifier: &str, case: &str) {
    poll_until(
        case,
        &format!("the image {identifier} settles its own lifecycle work"),
        || async {
            let (status, body) = call(
                router,
                "GET",
                &format!("/2025-09-09/microvm-images/{}", as_uri_value(identifier)),
                None,
            )
            .await;
            status == 200
                && body["state"]
                    .as_str()
                    .is_some_and(image_state_admits_update)
        },
    )
    .await;
}

/// `PUT /2025-09-09/microvm-images/{imageIdentifier}`, which mints a further version of
/// the image, with whatever `extra` adds to the configuration.
async fn update_image(
    router: &MultiServiceRouter,
    identifier: &str,
    name: &str,
    extra: Value,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/2025-09-09/microvm-images/{}", as_uri_value(identifier)),
        Some(image_body(name, extra)),
    )
    .await
}

/// `GET /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion}`.
async fn get_version(
    router: &MultiServiceRouter,
    identifier: &str,
    version: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!(
            "/2025-09-09/microvm-images/{}/versions/{version}",
            as_uri_value(identifier)
        ),
        None,
    )
    .await
}

/// `PATCH /2025-09-09/microvm-images/{imageIdentifier}/versions/{imageVersion}` with the
/// `status` the request publishes.
async fn update_version_status(
    router: &MultiServiceRouter,
    identifier: &str,
    version: &str,
    status: &str,
) -> (u16, Value) {
    call(
        router,
        "PATCH",
        &format!(
            "/2025-09-09/microvm-images/{}/versions/{version}",
            as_uri_value(identifier)
        ),
        Some(json!({"status": status})),
    )
    .await
}

/// The `baseImageVersion` of every row the version listing of `identifier` pages, keyed
/// by the row's own `imageVersion`.
async fn listed_pedigrees(
    router: &MultiServiceRouter,
    identifier: &str,
    case: &str,
) -> Vec<(String, String)> {
    let (status, body) = call(
        router,
        "GET",
        &format!(
            "/2025-09-09/microvm-images/{}/versions",
            as_uri_value(identifier)
        ),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the version listing got {status} {body}"
    );
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: items is a list, got {body}"))
        .iter()
        .map(|row| {
            (
                row["imageVersion"].as_str().unwrap_or_default().to_string(),
                row["baseImageVersion"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// RULE: one resolved pedigree is stored per version and reported by every projection of
/// it — the create, the configuration update that mints the next version, the status
/// publication, the single-version read and the listing row — and a request that PINNED a
/// version is recorded with exactly what it pinned.
#[tokio::test]
async fn one_resolved_pedigree_is_reported_by_every_projection() {
    let router = emulator();
    let image_id = MANAGED_BASE_IMAGE_IDS[0];
    let base_image_arn = managed_base_image_arn(REGION, image_id);
    let now = DateTime::from(SystemTime::now());
    let resolved = managed_base_image_release_as_of(image_id, now)
        .unwrap_or_else(|| panic!("the catalogue publishes a release of {image_id:?} by now"))
        .to_string();
    let oldest = published_generations(image_id)[0];

    // Rows differ along WHAT the create says about the base-image version: nothing at all
    // (so the service resolves it), a release label of an older generation, and the bare
    // generation COUNTER a client discovers through the managed catalogue listing — the
    // two pinned rows must come back verbatim and the unpinned one resolved.
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "pinned nothing",
            json!({"baseImageArn": base_image_arn}),
            resolved.clone(),
        ),
        (
            "pinned an older generation's release label",
            json!({"baseImageArn": base_image_arn, "baseImageVersion": oldest.1}),
            oldest.1.to_string(),
        ),
        (
            "pinned the catalogue's bare generation counter",
            json!({"baseImageArn": base_image_arn, "baseImageVersion": oldest.0}),
            oldest.0.to_string(),
        ),
    ];

    for (index, (case, extra, expected)) in rows.into_iter().enumerate() {
        let name = format!("pedigree-{index}");
        let (status, created) = call(
            &router,
            "POST",
            "/2025-09-09/microvm-images",
            Some(image_body(&name, extra.clone())),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateMicrovmImage got {status} {created}"
        );
        assert_eq!(
            created["baseImageVersion"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: the create reports the pedigree {expected:?}, got {created}"
        );
        let image_arn = created["imageArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create answers an imageArn, got {created}"))
            .to_string();

        // The single-version read of the version the create minted.
        let (status, read) = get_version(&router, &image_arn, FIRST_IMAGE_VERSION).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetMicrovmImageVersion got {status} {read}"
        );
        assert_eq!(
            read["baseImageVersion"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: the version read reports {expected:?}, got {read}"
        );

        // The status publication reports the stored record, so it reports that pedigree
        // too rather than resolving a second one.
        let (status, published) =
            update_version_status(&router, &image_arn, FIRST_IMAGE_VERSION, "INACTIVE").await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateMicrovmImageVersion got {status} {published}"
        );
        assert_eq!(
            published["baseImageVersion"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: the status update reports {expected:?}, got {published}"
        );

        // A configuration update mints the image's NEXT version. Its own `imageVersion`
        // moves; the base-image pedigree it records is resolved from the base image it
        // names, so an update that pins nothing carries the resolved release whatever the
        // create pinned.
        poll_until_updatable(&router, &image_arn, case).await;
        let (status, updated) = update_image(
            &router,
            &image_arn,
            &name,
            json!({"baseImageArn": base_image_arn, "description": "revision two"}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateMicrovmImage got {status} {updated}"
        );
        assert_eq!(
            updated["baseImageVersion"].as_str(),
            Some(resolved.as_str()),
            "case {case:?}: the unpinned update resolves {resolved:?}, got {updated}"
        );
        let next_version = updated["imageVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the update mints a version, got {updated}"))
            .to_string();
        assert_ne!(
            next_version, FIRST_IMAGE_VERSION,
            "case {case:?}: the update mints a FURTHER version of the image, got {updated}"
        );

        // Every listing row carries the pedigree its own version recorded, so the two
        // versions of this image are reported exactly as the create and the update were.
        let listed = listed_pedigrees(&router, &image_arn, case).await;
        let mut expected_rows: Vec<(String, String)> = vec![
            (FIRST_IMAGE_VERSION.to_string(), expected.clone()),
            (next_version.clone(), resolved.clone()),
        ];
        expected_rows.sort();
        let mut got_rows = listed.clone();
        got_rows.sort();
        assert_eq!(
            got_rows, expected_rows,
            "case {case:?}: every listing row carries its version's own pedigree, got {listed:?}"
        );
    }
}

/// RULE: the pedigree a version records is the BASE image's release and not the image's
/// own version, so every version of an unpinned image carries one and the same base
/// release however many versions the image has.
#[tokio::test]
async fn every_unpinned_version_of_one_image_carries_one_base_release() {
    let router = emulator();
    let image_id = MANAGED_BASE_IMAGE_IDS[0];
    let base_image_arn = managed_base_image_arn(REGION, image_id);
    let name = "one-base-release";

    let (status, created) = call(
        &router,
        "POST",
        "/2025-09-09/microvm-images",
        Some(image_body(name, json!({"baseImageArn": base_image_arn}))),
    )
    .await;
    assert_eq!(status, 201, "the create got {status} {created}");
    let image_arn = created["imageArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let pedigree = created["baseImageVersion"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Rows: each further configuration update of the same image, so the image's own
    // version moves on every row while the base release it was built from does not.
    for revision in 0..3 {
        let case = format!("revision {revision}");
        poll_until_updatable(&router, &image_arn, &case).await;
        let (status, updated) = update_image(
            &router,
            &image_arn,
            name,
            json!({
                "baseImageArn": base_image_arn,
                "description": format!("revision {revision}"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateMicrovmImage got {status} {updated}"
        );
        assert_eq!(
            updated["baseImageVersion"].as_str(),
            Some(pedigree.as_str()),
            "case {case:?}: the pedigree stays {pedigree:?}, got {updated}"
        );
    }

    let listed = listed_pedigrees(&router, &image_arn, "every version").await;
    assert!(
        listed.len() > 1,
        "the image holds a version per update, got {listed:?}"
    );
    for (version, carried) in &listed {
        assert_eq!(
            carried, &pedigree,
            "case version {version:?}: every version carries the one base release \
             {pedigree:?}, got {carried:?}"
        );
    }
    // The pedigree is the base image's release, not a copy of the image's own version:
    // the versions differ from one another while they all carry the one base release.
    let versions: Vec<&String> = listed.iter().map(|(version, _)| version).collect();
    assert!(
        versions.len() > 1 && versions.iter().any(|version| *version != &pedigree),
        "the image's own versions move independently of its base release, got {listed:?}"
    );
}
