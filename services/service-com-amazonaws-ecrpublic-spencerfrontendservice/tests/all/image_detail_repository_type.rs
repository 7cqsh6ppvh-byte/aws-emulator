// SPDX-License-Identifier: CC0-1.0

//! The registry TIER of a repository: the `repositoryType` a request selects a repository
//! in, and the one every image of that repository is reported with.
//!
//! The rules under test:
//!
//! 1. A described image reports the tier of the repository that holds it, so the member is
//!    on every entry of every page whatever the image is and however the request selected
//!    it — it is a property of the repository, not of the manifest, of the tag set or of
//!    the request.
//! 2. Every operation that names a repository in both tiers carries an optional
//!    `repositoryType` that SELECTS which repository the call acts on, and a request that
//!    names none acts in the default tier ("If you don't specify a type, Amazon ECR uses
//!    `FREE`", `smithy_query(query="doc", shape="CompleteLayerUploadRequest",
//!    member="repositoryType")`). A name this registry holds in the other tier answers
//!    nothing: the repository the request asked for does not exist. Where the response
//!    declares the member, it echoes the tier the call acted in.
//!
//! A repository is created in a tier rather than asked for one — `CreateRepository` carries
//! no tier member and makes a free repository, and a premium repository is created by its
//! own operation — so the tier a repository of this registry carries is the default one,
//! which is also the only tier a repository here can be found in.
//!
//! Every row of the tables below differs along what those rules generalise over: the form
//! of the repository name, how many images the repository holds, whether an image carries
//! tags, whether it is an image manifest or a manifest list, which of the four ways a
//! caller can select entries asked for them, and — for the selection rule — which
//! operation named the tier and whether it named the tier it is held in, the other tier, or
//! none at all. The boundary is pinned too: `ReferencedImageDetail`, the shape
//! `DescribeImageTags` reports a tag's manifest with, declares no such member
//! (`smithy_query(query="shape", shape="ReferencedImageDetail")`), so that reader must not
//! grow one.
//!
//! Everything goes through the front door a client uses, via the harness in
//! [`crate::repository_image_lifecycle`]: nothing reaches into the state struct.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};
use service_com_amazonaws_ecrpublic_spencerfrontendservice::ops::types::REPOSITORY_TYPE_VALUES;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{given_manifest_blobs, image_manifest, layer_digest, manifest_list};
use crate::repository_image_lifecycle::{call, digest_of, ok, refused, service, text, REGISTRY_ID};

/// The tier a repository of this registry is hosted in, stated here rather than read from
/// the service: it is the tier a repository `CreateRepository` inserts carries, which
/// [`REPOSITORY_TYPE_VALUES`] must declare and the cases below cross-check against.
const EXPECTED_TIER: &str = "FREE";

/// The tier this registry holds no repository in, because the operation that creates one is
/// not the one these cases create with.
const OTHER_TIER: &str = "PREMIUM";

/// The published model snapshot this crate is generated from, embedded at compile time so
/// what the service reports is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-ecrpublic-spencerfrontendservice.json"
));

/// The shape a described image is reported as.
const IMAGE_DETAIL_SHAPE: &str = "com.amazonaws.ecrpublic#ImageDetail";

/// The shape the tier member targets.
const REPOSITORY_TYPE_SHAPE: &str = "com.amazonaws.ecrpublic#RepositoryType";

/// The member under test.
const TIER_MEMBER: &str = "repositoryType";

/// The config-blob size every manifest this suite builds carries. Nothing here asserts on
/// a reported image size, so one size serves every row; the documents themselves are the
/// shared builders' ([`crate::harness::image_manifest`] / [`manifest_list`]).
const CONFIG_SIZE: i64 = 7;

/// One image of a repository under test.
struct Image {
    /// What this row varies: the manifest kind, the layer count and the tag set.
    case: &'static str,
    manifest: String,
    /// The tags this image is pushed under, in push order; empty for an untagged push.
    tags: &'static [&'static str],
    /// The `ImageDetail` members the entry for this image must carry — the tier among
    /// them, and nothing gained or lost beside it.
    members: &'static [&'static str],
}

/// Every `ImageDetail` member an image manifest pushed with at least one tag reports.
const TAGGED_IMAGE_MEMBERS: &[&str] = &[
    "artifactMediaType",
    "imageDigest",
    "imageManifestMediaType",
    "imagePushedAt",
    "imageSizeInBytes",
    "imageTags",
    "registryId",
    "repositoryName",
    "repositoryType",
];

/// The same, for a manifest pushed without a tag: `imageTags` is a member the service has
/// nothing to state.
const UNTAGGED_IMAGE_MEMBERS: &[&str] = &[
    "artifactMediaType",
    "imageDigest",
    "imageManifestMediaType",
    "imagePushedAt",
    "imageSizeInBytes",
    "registryId",
    "repositoryName",
    "repositoryType",
];

/// The same, for a tagged manifest LIST: it references no config blob, so it states no
/// artifact media type.
const TAGGED_LIST_MEMBERS: &[&str] = &[
    "imageDigest",
    "imageManifestMediaType",
    "imagePushedAt",
    "imageSizeInBytes",
    "imageTags",
    "registryId",
    "repositoryName",
    "repositoryType",
];

/// One repository of the table: the `repositoryName` form it exercises and its images.
struct Case {
    case: &'static str,
    repository: &'static str,
    images: Vec<Image>,
}

/// Create one repository.
async fn repository(router: &MultiServiceRouter, name: &str, case: &str) {
    ok(
        router,
        "CreateRepository",
        json!({"repositoryName": name}),
        case,
    )
    .await;
}

/// Push `manifest` into `repository_name` under each of `tags` (once, untagged, when
/// `tags` is empty), after putting every blob it names into the repository, and answer
/// its digest.
async fn push(
    router: &MultiServiceRouter,
    repository_name: &str,
    manifest: &str,
    tags: &[&str],
    case: &str,
) -> String {
    given_manifest_blobs(router, repository_name, manifest, case).await;
    if tags.is_empty() {
        ok(
            router,
            "PutImage",
            json!({"repositoryName": repository_name, "imageManifest": manifest}),
            case,
        )
        .await;
    }
    for tag in tags {
        ok(
            router,
            "PutImage",
            json!({
                "repositoryName": repository_name,
                "imageManifest": manifest,
                "imageTag": tag,
            }),
            case,
        )
        .await;
    }
    digest_of(manifest)
}

/// The `imageDetails` list of one `DescribeImages` call.
async fn describe(
    router: &MultiServiceRouter,
    request: Value,
    case: &str,
) -> (Vec<Value>, Option<String>) {
    let body = ok(router, "DescribeImages", request, case).await;
    let details = body["imageDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an imageDetails list, got {body}"))
        .clone();
    let next = body["nextToken"].as_str().map(ToString::to_string);
    (details, next)
}

/// Assert that `entry` reports the repository's tier, and carries exactly `members`.
fn assert_entry(entry: &Value, repository: &str, members: &[&str], case: &str) {
    let actual = entry["repositoryType"].as_str();
    assert_eq!(
        actual,
        Some(EXPECTED_TIER),
        "case {case:?}: expected repositoryType {EXPECTED_TIER:?} on the entry, got {entry}"
    );
    assert!(
        REPOSITORY_TYPE_VALUES.contains(&EXPECTED_TIER),
        "case {case:?}: expected {EXPECTED_TIER:?} to be a modelled RepositoryType value, \
         got {REPOSITORY_TYPE_VALUES:?}"
    );
    assert_eq!(
        entry["repositoryName"].as_str(),
        Some(repository),
        "case {case:?}: expected the entry to name its repository, got {entry}"
    );
    assert_eq!(
        entry["registryId"].as_str(),
        Some(REGISTRY_ID),
        "case {case:?}: expected the entry to name this registry, got {entry}"
    );
    let reported: BTreeSet<&str> = entry
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected an ImageDetail object, got {entry}"))
        .keys()
        .map(String::as_str)
        .collect();
    let expected: BTreeSet<&str> = members.iter().copied().collect();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected exactly the members {expected:?}, got {reported:?} in {entry}"
    );
}

/// The table: three repository-name forms, holding one to three images between them, with
/// tagged, multiply-tagged and untagged manifests and a manifest list.
fn cases() -> Vec<Case> {
    let child_one = image_manifest("tier-child-one", CONFIG_SIZE, &[11]);
    let child_two = image_manifest("tier-child-two", CONFIG_SIZE, &[12, 13]);
    let children = [digest_of(&child_one), digest_of(&child_two)];
    let index = manifest_list(&[children[0].as_str(), children[1].as_str()]);

    vec![
        Case {
            case: "the shortest name the pattern admits, one tagged image",
            // `repositoryName` is modelled `@length(2..205)`.
            repository: "ab",
            images: vec![Image {
                case: "one layer, one tag",
                manifest: image_manifest("tier-single", CONFIG_SIZE, &[209]),
                tags: &["tag-primary"],
                members: TAGGED_IMAGE_MEMBERS,
            }],
        },
        Case {
            case: "a namespaced name with every separator, three images",
            repository: "team/app.v1_beta-2",
            images: vec![
                Image {
                    case: "no layers at all, two tags",
                    manifest: image_manifest("tier-no-layers", CONFIG_SIZE, &[]),
                    tags: &["first", "second"],
                    members: TAGGED_IMAGE_MEMBERS,
                },
                Image {
                    case: "many layers, untagged",
                    manifest: image_manifest("tier-many-layers", CONFIG_SIZE, &[1, 2, 3, 4, 5]),
                    tags: &[],
                    members: UNTAGGED_IMAGE_MEMBERS,
                },
                Image {
                    case: "a layer past the 32-bit range, one tag",
                    manifest: image_manifest("tier-big-layer", CONFIG_SIZE, &[4_294_967_296]),
                    tags: &["big"],
                    members: TAGGED_IMAGE_MEMBERS,
                },
            ],
        },
        Case {
            case: "a manifest list beside the images it references",
            repository: "lists",
            images: vec![
                Image {
                    case: "the first child",
                    manifest: child_one,
                    tags: &["child-one"],
                    members: TAGGED_IMAGE_MEMBERS,
                },
                Image {
                    case: "the second child",
                    manifest: child_two,
                    tags: &["child-two"],
                    members: TAGGED_IMAGE_MEMBERS,
                },
                Image {
                    case: "the list itself, which references no config blob",
                    manifest: index,
                    tags: &["index"],
                    members: TAGGED_LIST_MEMBERS,
                },
            ],
        },
    ]
}

#[tokio::test]
async fn every_described_image_reports_the_tier_of_the_repository_that_holds_it() {
    let router = service();

    for case in cases() {
        repository(&router, case.repository, case.case).await;
        let mut digests = Vec::new();
        for image in &case.images {
            digests.push(
                push(
                    &router,
                    case.repository,
                    &image.manifest,
                    image.tags,
                    image.case,
                )
                .await,
            );
        }

        // 1. The whole repository: one entry per stored manifest, each reporting the tier.
        let whole = format!("{}: the whole repository", case.case);
        let (details, next) = describe(
            &router,
            json!({"repositoryName": case.repository}),
            &whole,
        )
        .await;
        assert_eq!(
            details.len(),
            case.images.len(),
            "case {whole:?}: expected one entry per pushed manifest, got {details:?}"
        );
        for (image, digest) in case.images.iter().zip(&digests) {
            let entry = details
                .iter()
                .find(|entry| entry["imageDigest"].as_str() == Some(digest.as_str()))
                .unwrap_or_else(|| {
                    panic!("case {whole:?}: expected an entry for {digest}, got {details:?}")
                });
            assert_entry(
                entry,
                case.repository,
                image.members,
                &format!("{whole}, {}", image.case),
            );
        }

        // 2. Selected by digest, every manifest named in one request.
        let by_digest = format!("{}: selected by digest", case.case);
        let (selected, _) = describe(
            &router,
            json!({
                "repositoryName": case.repository,
                "imageIds": digests
                    .iter()
                    .map(|digest| json!({"imageDigest": digest}))
                    .collect::<Vec<Value>>(),
            }),
            &by_digest,
        )
        .await;
        assert_eq!(
            selected.len(),
            case.images.len(),
            "case {by_digest:?}: expected one entry per named digest, got {selected:?}"
        );
        for entry in &selected {
            let digest = entry["imageDigest"].as_str().unwrap_or_default().to_string();
            let position = digests
                .iter()
                .position(|pushed| *pushed == digest)
                .unwrap_or_else(|| {
                    panic!("case {by_digest:?}: unexpected digest {digest} in {selected:?}")
                });
            assert_entry(
                entry,
                case.repository,
                case.images[position].members,
                &format!("{by_digest}, {}", case.images[position].case),
            );
        }

        // 3. Selected by tag: the tier is the repository's, so a tag-keyed selection
        //    reports the same value as a digest-keyed one.
        for image in &case.images {
            for tag in image.tags {
                let by_tag = format!("{}: selected by tag {tag:?}", case.case);
                let (tagged, _) = describe(
                    &router,
                    json!({
                        "repositoryName": case.repository,
                        "imageIds": [{"imageTag": tag}],
                    }),
                    &by_tag,
                )
                .await;
                assert_eq!(
                    tagged.len(),
                    1,
                    "case {by_tag:?}: expected the one tagged image, got {tagged:?}"
                );
                assert_entry(&tagged[0], case.repository, image.members, &by_tag);
            }
        }

        // 4. One entry per page: the member is on every page, not only the first.
        let paged = format!("{}: one entry per page", case.case);
        let mut token: Option<String> = None;
        let mut seen = 0usize;
        for _ in 0..=case.images.len() {
            let mut request = json!({"repositoryName": case.repository, "maxResults": 1});
            if let Some(token) = &token {
                request["nextToken"] = json!(token);
            }
            let (page, next_token) = describe(&router, request, &paged).await;
            assert!(
                page.len() <= 1,
                "case {paged:?}: expected at most one entry per page, got {page:?}"
            );
            for entry in &page {
                let digest = entry["imageDigest"].as_str().unwrap_or_default().to_string();
                let position = digests
                    .iter()
                    .position(|pushed| *pushed == digest)
                    .unwrap_or_else(|| {
                        panic!("case {paged:?}: unexpected digest {digest} in {page:?}")
                    });
                assert_entry(
                    entry,
                    case.repository,
                    case.images[position].members,
                    &format!("{paged}, {}", case.images[position].case),
                );
                seen += 1;
            }
            token = next_token;
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {paged:?}: expected the pages to run out, got a further token {token:?}"
        );
        assert_eq!(
            seen,
            case.images.len(),
            "case {paged:?}: expected every image to be paged through exactly once"
        );

        // 5. A read states the tier without changing it: the second read of the whole
        //    repository answers exactly what the first did.
        let (again, _) = describe(
            &router,
            json!({"repositoryName": case.repository}),
            &format!("{whole}, read again"),
        )
        .await;
        assert_eq!(
            again, details,
            "case {whole:?}: expected two reads to report the same entries, got {again:?} \
             after {details:?}"
        );
        assert!(
            next.is_none(),
            "case {whole:?}: expected a page holding every image to carry no token, got \
             {next:?}"
        );

        // 6. Naming the tier the repository is held in is the same request as naming none.
        let selected_tier = format!("{}: the tier named explicitly", case.case);
        let (named_tier, _) = describe(
            &router,
            json!({"repositoryName": case.repository, "repositoryType": EXPECTED_TIER}),
            &selected_tier,
        )
        .await;
        assert_eq!(
            named_tier, details,
            "case {selected_tier:?}: expected the same entries as the request that named no \
             tier, got {named_tier:?} after {details:?}"
        );
    }
}

#[tokio::test]
async fn the_tag_entries_of_describe_image_tags_report_no_repository_tier() {
    // `ReferencedImageDetail` — the shape `DescribeImageTags` reports a tag's manifest
    // with — declares imageDigest, imageSizeInBytes, imagePushedAt,
    // imageManifestMediaType, artifactMediaType, imageStatus and scheduledDeletionAt, and
    // no member for the tier, so this reader states nothing about it. The last two
    // describe an image deprecated by `SetImageStatus`, which nothing here has done, so
    // the service states neither.
    const REFERENCED_MEMBERS: &[&str] = &[
        "artifactMediaType",
        "imageDigest",
        "imageManifestMediaType",
        "imagePushedAt",
        "imageSizeInBytes",
    ];

    let router = service();
    let case = "a tagged image, read through DescribeImageTags";
    repository(&router, "tag-entries", case).await;
    let manifest = image_manifest("tier-tag-entry", CONFIG_SIZE, &[42]);
    push(&router, "tag-entries", &manifest, &["only"], case).await;

    let body = ok(
        &router,
        "DescribeImageTags",
        json!({"repositoryName": "tag-entries"}),
        case,
    )
    .await;
    let entries = body["imageTagDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an imageTagDetails list, got {body}"))
        .clone();
    assert_eq!(
        entries.len(),
        1,
        "case {case:?}: expected the one tag entry, got {entries:?}"
    );
    let detail = &entries[0]["imageDetail"];
    let reported: BTreeSet<&str> = detail
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ReferencedImageDetail, got {detail}"))
        .keys()
        .map(String::as_str)
        .collect();
    let expected: BTreeSet<&str> = REFERENCED_MEMBERS.iter().copied().collect();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected exactly the members {expected:?}, got {reported:?} in {detail}"
    );
}

/// One operation that selects a repository by name AND tier, with a request body that is
/// otherwise serveable against the repository this suite creates.
struct TierSelecting {
    case: &'static str,
    operation: &'static str,
    /// The request, bar the tier member each case adds.
    body: Value,
    /// The response member that echoes the tier the call acted in, when the output
    /// declares one.
    echoes_tier: bool,
}

/// The `shapes` object of the model snapshot.
fn snapshot_shapes() -> Value {
    let parsed: Value = serde_json::from_str(SNAPSHOT).expect("the model snapshot must be JSON");
    Value::Object(
        parsed["shapes"]
            .as_object()
            .expect("the model snapshot carries a shapes object")
            .clone(),
    )
}

#[tokio::test]
async fn naming_the_other_tier_names_a_repository_this_registry_does_not_hold() {
    let router = service();
    let case = "a repository of the default tier";
    repository(&router, "tier-selection", case).await;
    let manifest = image_manifest("tier-selection-image", CONFIG_SIZE, &[5]);
    push(&router, "tier-selection", &manifest, &["only"], case).await;
    let digest = digest_of(&manifest);
    let other = image_manifest("tier-selection-other", CONFIG_SIZE, &[6]);
    given_manifest_blobs(&router, "tier-selection", &other, case).await;
    // The bytes the layer-part rows send, and the digest the registry computes over them:
    // what must decide those rows is the tier, so everything else about them is serveable.
    let part: &[u8] = b"part";
    let part_digest = layer_digest(part);

    // An upload of this registry, so the two layer-upload rows name one that really
    // exists: what must decide their answer is the tier, not the upload id.
    let opened = ok(
        &router,
        "InitiateLayerUpload",
        json!({"repositoryName": "tier-selection"}),
        case,
    )
    .await;
    let upload_id = text(&opened, &["uploadId"], case);

    let rows = vec![
        TierSelecting {
            case: "the images of a repository",
            operation: "DescribeImages",
            body: json!({"repositoryName": "tier-selection"}),
            echoes_tier: false,
        },
        TierSelecting {
            case: "the image tags of a repository",
            operation: "DescribeImageTags",
            body: json!({"repositoryName": "tier-selection"}),
            echoes_tier: false,
        },
        TierSelecting {
            case: "the layers a repository holds",
            operation: "BatchCheckLayerAvailability",
            body: json!({
                "repositoryName": "tier-selection",
                "layerDigests": [part_digest.clone()],
            }),
            echoes_tier: false,
        },
        TierSelecting {
            case: "opening a layer upload",
            operation: "InitiateLayerUpload",
            body: json!({"repositoryName": "tier-selection"}),
            echoes_tier: false,
        },
        TierSelecting {
            case: "sending a layer part",
            operation: "UploadLayerPart",
            body: json!({
                "repositoryName": "tier-selection",
                "uploadId": upload_id,
                "partFirstByte": 0,
                "partLastByte": i64::try_from(part.len()).expect("a part length fits") - 1,
                "layerPartBlob": aws_smithy_types::base64::encode(part),
            }),
            echoes_tier: true,
        },
        TierSelecting {
            case: "completing a layer upload",
            operation: "CompleteLayerUpload",
            body: json!({
                "repositoryName": "tier-selection",
                "uploadId": upload_id,
                "layerDigests": [part_digest.clone()],
            }),
            echoes_tier: true,
        },
        TierSelecting {
            case: "pushing a manifest",
            operation: "PutImage",
            body: json!({"repositoryName": "tier-selection", "imageManifest": other}),
            // `PutImage` reports the tier on the image it stored rather than at the top
            // level, which the case after this table asserts.
            echoes_tier: false,
        },
        TierSelecting {
            case: "deleting an image",
            operation: "BatchDeleteImage",
            body: json!({
                "repositoryName": "tier-selection",
                "imageIds": [{"imageDigest": digest}],
            }),
            echoes_tier: false,
        },
    ];

    for row in &rows {
        // The other tier: this registry holds no repository of that name there, so the
        // call is refused rather than served from the tier it was not asked for.
        let mut request = row.body.clone();
        request["repositoryType"] = json!(OTHER_TIER);
        let refusal = refused(
            &router,
            row.operation,
            request,
            "RepositoryNotFoundException",
            row.case,
        )
        .await;
        assert!(
            !refusal["message"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "case {:?}: expected the refusal to state why, got {refusal}",
            row.case
        );

        // A tier outside the modelled value set is not a tier at all.
        for rejected in ["free", "", "GOLD"] {
            let mut request = row.body.clone();
            request["repositoryType"] = json!(rejected);
            refused(
                &router,
                row.operation,
                request,
                "InvalidParameterException",
                &format!("{}: the tier {rejected:?}", row.case),
            )
            .await;
        }
    }

    // Every refusal above left the repository exactly as it was: the image it held is
    // still there, and nothing of the other tier was created.
    let (details, _) = describe(
        &router,
        json!({"repositoryName": "tier-selection"}),
        "after the refusals",
    )
    .await;
    assert_eq!(
        details.len(),
        1,
        "expected the one pushed image to be untouched by the refused calls, got {details:?}"
    );

    // The tier the repository IS held in serves the same calls, and every response that
    // declares the member echoes it.
    for row in &rows {
        let mut request = row.body.clone();
        request["repositoryType"] = json!(EXPECTED_TIER);
        let served = ok(
            &router,
            row.operation,
            request,
            &format!("{}: the tier it is held in", row.case),
        )
        .await;
        if row.echoes_tier {
            assert_eq!(
                served["repositoryType"].as_str(),
                Some(EXPECTED_TIER),
                "case {:?}: expected the answer to echo the tier it acted in, got {served}",
                row.case
            );
        }
    }

    // `PutImage` reports the tier on the image it stored rather than at the top level.
    let third = image_manifest("tier-selection-third", CONFIG_SIZE, &[7]);
    given_manifest_blobs(&router, "tier-selection", &third, "the pushed image").await;
    let pushed = ok(
        &router,
        "PutImage",
        json!({
            "repositoryName": "tier-selection",
            "imageManifest": third,
            "repositoryType": EXPECTED_TIER,
        }),
        "the pushed image",
    )
    .await;
    assert_eq!(
        pushed["image"]["repositoryType"].as_str(),
        Some(EXPECTED_TIER),
        "expected the pushed image to report the tier it was pushed into, got {pushed}"
    );
}

#[tokio::test]
async fn a_call_against_a_name_held_in_neither_tier_is_refused_in_both() {
    // The tier does not invent a repository: a name this registry never held answers
    // nothing in either tier, so the member narrows the lookup rather than widening it.
    let router = service();
    for tier in [None, Some(EXPECTED_TIER), Some(OTHER_TIER)] {
        let case = format!("an unknown repository, tier {tier:?}");
        let mut request = json!({"repositoryName": "never-created"});
        if let Some(tier) = tier {
            request["repositoryType"] = json!(tier);
        }
        refused(
            &router,
            "DescribeImages",
            request,
            "RepositoryNotFoundException",
            &case,
        )
        .await;
    }
}

#[test]
fn the_reported_tier_is_the_modelled_member_and_one_of_its_modelled_values() {
    // The member and its value set come from the snapshot, so a refreshed model that drops
    // the member, renames it or changes its value set fails here rather than leaving the
    // service reporting something the model does not declare.
    let shapes = snapshot_shapes();
    let members = shapes[IMAGE_DETAIL_SHAPE]["members"]
        .as_object()
        .unwrap_or_else(|| panic!("the snapshot must declare {IMAGE_DETAIL_SHAPE} with members"))
        .clone();
    assert_eq!(
        members[TIER_MEMBER]["target"].as_str(),
        Some(REPOSITORY_TYPE_SHAPE),
        "the snapshot must declare {TIER_MEMBER} on {IMAGE_DETAIL_SHAPE}, targeting \
         {REPOSITORY_TYPE_SHAPE}; declared members {:?}",
        members.keys().collect::<Vec<_>>()
    );

    // Every member a described image reports is one the snapshot declares. The reverse
    // does not hold: a member this registry has nothing to state is absent, which the
    // behaviour cases above pin member by member.
    for member in TAGGED_IMAGE_MEMBERS
        .iter()
        .chain(UNTAGGED_IMAGE_MEMBERS)
        .chain(TAGGED_LIST_MEMBERS)
    {
        assert!(
            members.contains_key(*member),
            "a described image reports {member}, which {IMAGE_DETAIL_SHAPE} does not declare; \
             declared members {:?}",
            members.keys().collect::<Vec<_>>()
        );
    }

    let shape = &shapes[REPOSITORY_TYPE_SHAPE];
    assert_eq!(
        shape["type"], "enum",
        "{REPOSITORY_TYPE_SHAPE} must be declared as an enum, got {shape}"
    );
    let declared: Vec<String> = shape["members"]
        .as_object()
        .unwrap_or_else(|| panic!("{REPOSITORY_TYPE_SHAPE} must declare members, got {shape}"))
        .values()
        .map(|member| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or_else(|| panic!("every enum member carries a value, got {member}"))
                .to_string()
        })
        .collect();
    let catalogue: BTreeSet<&str> = REPOSITORY_TYPE_VALUES.iter().copied().collect();
    let modelled: BTreeSet<&str> = declared.iter().map(String::as_str).collect();
    assert_eq!(
        catalogue, modelled,
        "the catalogue must be the modelled value set, got {REPOSITORY_TYPE_VALUES:?}"
    );
    for tier in [EXPECTED_TIER, OTHER_TIER] {
        assert!(
            modelled.contains(tier),
            "the tier {tier:?} this suite exercises must be a modelled value, got {modelled:?}"
        );
    }
}

#[tokio::test]
async fn a_request_that_names_no_tier_reads_the_repository_the_default_tier_holds() {
    // The default is the tier `CreateRepository` inserts into, so a client that never
    // mentions the member reaches the repository it created — the behaviour every other
    // suite of this target relies on, pinned here against the documented default.
    let router = service();
    let case = "a create and a read, neither naming a tier";
    repository(&router, "default-tier", case).await;
    let body = ok(
        &router,
        "DescribeRepositories",
        json!({"repositoryNames": ["default-tier"]}),
        case,
    )
    .await;
    assert_eq!(
        body["repositories"][0]["repositoryName"].as_str(),
        Some("default-tier"),
        "case {case:?}: expected the created repository to be readable, got {body}"
    );

    let (status, parsed) = call(
        &router,
        "DescribeImages",
        json!({"repositoryName": "default-tier", "repositoryType": EXPECTED_TIER}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the default tier to hold the repository, got {status} \
         with {parsed}"
    );

    // The declaration order of the two members is nothing a caller can get wrong: an
    // object carries its members unordered, and the service reads the tier it names.
    let mut request = Map::new();
    request.insert("repositoryType".to_string(), json!(EXPECTED_TIER));
    request.insert("repositoryName".to_string(), json!("default-tier"));
    let (status, parsed) = call(&router, "DescribeImages", Value::Object(request)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the same answer whichever order the members arrived in, \
         got {status} with {parsed}"
    );
}
