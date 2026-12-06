// SPDX-License-Identifier: CC0-1.0

//! A volume RESTORED FROM A SNAPSHOT cannot be smaller than that snapshot — end to end over
//! the ec2Query wire through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: "if you specify a snapshot, the default is the snapshot size, and you
//! can specify a volume size that is equal to or larger than the snapshot size"
//! (`CreateVolumeRequest$Size`, and the same clause for the `EbsBlockDevice$VolumeSize` of a
//! block device mapping). A volume restores every block its snapshot holds, so one smaller
//! than that snapshot could not hold them: the request is refused, and nothing is created.
//! The refusal names the size asked for, the snapshot it would restore and that snapshot's
//! size; only the CODE differs, because that is a fact of the member at fault — a block device
//! mapping is refused `InvalidBlockDeviceMapping` ("a block device mapping parameter is not
//! valid. The returned message indicates the incorrect parameter", EC2 API "Error codes")
//! while a request that names the size directly is refused `InvalidParameterValue`.
//!
//! The rows span what the rule generalises over rather than the one launch the defect was
//! found through: the operation (`RunInstances`, `RegisterImage`, `CreateVolume`), which
//! device of a launch carries the mapping (the AMI's own root device and a data device the
//! launch adds), where the snapshot comes from (the published catalog's own and one the
//! account took itself), and how the size compares with it (below by one, far below, exactly
//! equal, and larger). A mapping that names no snapshot at all is the contrast: there is no
//! snapshot to be smaller than, so whatever size it asks for is served.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, filters, indexed};
use super::wire::{child, child_text, document, param as p, Param};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-west-2";

/// The zone the account's own volume and its snapshot are created in — the Region's first
/// published zone.
const ZONE: &str = "us-west-2a";

/// A data device the launch adds beside the AMI's own root one.
const DATA_DEVICE: &str = "/dev/sdf";

/// The sentence EC2 refuses a volume smaller than the snapshot it restores with, as this
/// suite expects it on the wire: FIXED text with the size asked for, the snapshot named and
/// that snapshot's own size in it.
fn refusal(size: i64, snapshot_id: &str, snapshot_size: i64) -> String {
    format!(
        "Volume of size {size}GB is smaller than snapshot '{snapshot_id}', \
         expect size >= {snapshot_size}GB"
    )
}

/// One call, as its status and body.
async fn attempt(
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One call that must be served, as its body.
async fn ok(router: &MultiServiceRouter, case: &str, action: &str, params: &[Param]) -> String {
    let (status, body) = attempt(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// What one refused call answered: the HTTP status, the error code and the message.
async fn refused(
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> (u16, String, String) {
    let (status, body) = attempt(router, action, params).await;
    (status, error_code(&body), error_message(&body))
}

/// The published EBS-backed image whose root device restores from a snapshot, as
/// `(image id, root device name, the snapshot it restores, that snapshot's size in GiB)`.
///
/// Read off `DescribeImages` rather than written here: the size the rule is about is the
/// SNAPSHOT's own, so the row that breaks it has to be derived from the catalog the service
/// publishes.
async fn published_root_snapshot(
    router: &MultiServiceRouter,
    case: &str,
) -> (String, String, String, i64) {
    let body = ok(router, case, "DescribeImages", &indexed("Owner", &["amazon"])).await;
    let parsed = document(case, &body);
    let mut best: Option<(String, String, String, i64)> = None;
    for image in parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "imageId").is_some())
    {
        let Some(image_id) = child_text(image, "imageId") else {
            continue;
        };
        let Some(root_device) = child_text(image, "rootDeviceName") else {
            continue;
        };
        let mapping = image
            .descendants()
            .find(|node| node.is_element() && child(*node, "snapshotId").is_some());
        let Some(mapping) = mapping else { continue };
        let Some(snapshot_id) = child_text(mapping, "snapshotId") else {
            continue;
        };
        let size = child_text(mapping, "volumeSize")
            .and_then(|size| size.parse::<i64>().ok())
            .unwrap_or_default();
        // The largest published root volume, so a size BELOW it is still a size EC2 serves
        // for a volume of its own — the row has to be refused for the snapshot, not for the
        // volume type's own floor.
        if size > 1 && best.as_ref().is_none_or(|(_, _, _, held)| size > *held) {
            best = Some((image_id, root_device, snapshot_id, size));
        }
    }
    best.unwrap_or_else(|| {
        panic!("case {case:?}: the catalog must publish an image restoring a snapshot: {body}")
    })
}

/// A snapshot the ACCOUNT took itself, of a volume of `size` GiB, as `(snapshot id, size)`.
async fn own_snapshot(router: &MultiServiceRouter, case: &str, size: i64) -> (String, i64) {
    let volume = ok(
        router,
        case,
        "CreateVolume",
        &[p("AvailabilityZone", ZONE), p("Size", &size.to_string())],
    )
    .await;
    let volume_id = element(&volume, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVolume must mint a volume: {volume}"));
    let snapshot = ok(
        router,
        case,
        "CreateSnapshot",
        &[p("VolumeId", &volume_id)],
    )
    .await;
    let snapshot_id = element(&snapshot, "snapshotId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSnapshot must mint one: {snapshot}"));
    (snapshot_id, size)
}

/// How many instances the account holds.
async fn instance_count(router: &MultiServiceRouter, case: &str) -> usize {
    let body = ok(router, case, "DescribeInstances", &[]).await;
    elements(&body, "instanceId").len()
}

/// The launch parameters of one instance from `image_id`, with `mappings` applied.
fn launch_params(image_id: &str, mappings: &[Param]) -> Vec<Param> {
    let mut params = vec![
        p("ImageId", image_id),
        p("MinCount", "1"),
        p("MaxCount", "1"),
    ];
    params.extend_from_slice(mappings);
    params
}

/// One block device mapping entry, as the `ec2Query` wire spells one.
fn mapping(index: usize, device: &str, snapshot_id: Option<&str>, size: i64) -> Vec<Param> {
    let mut params = vec![
        p(
            &format!("BlockDeviceMapping.{index}.DeviceName"),
            device,
        ),
        p(
            &format!("BlockDeviceMapping.{index}.Ebs.VolumeSize"),
            &size.to_string(),
        ),
    ];
    if let Some(snapshot_id) = snapshot_id {
        params.push(p(
            &format!("BlockDeviceMapping.{index}.Ebs.SnapshotId"),
            snapshot_id,
        ));
    }
    params
}

/// A launch whose block device mapping would restore a snapshot into a volume smaller than it
/// is refused, whatever device carries the mapping — and launches nothing; one asking for the
/// snapshot's own size or more is served.
#[tokio::test]
async fn a_launch_cannot_restore_a_snapshot_into_a_volume_smaller_than_it() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "the published catalog";
    let (image_id, root_device, root_snapshot, root_size) =
        published_root_snapshot(&router, case).await;

    // (case, the mappings the launch names, the refusal it must be answered with)
    let rows: Vec<(String, Vec<Param>, Option<String>)> = vec![
        (
            format!("a root volume one GiB below the {root_size} GiB snapshot"),
            mapping(1, &root_device, None, root_size - 1),
            Some(refusal(root_size - 1, &root_snapshot, root_size)),
        ),
        (
            "a root volume far below the snapshot".to_string(),
            mapping(1, &root_device, None, 1),
            Some(refusal(1, &root_snapshot, root_size)),
        ),
        (
            "a root volume of exactly the snapshot's size".to_string(),
            mapping(1, &root_device, None, root_size),
            None,
        ),
        (
            "a root volume larger than the snapshot".to_string(),
            mapping(1, &root_device, None, root_size + 20),
            None,
        ),
        (
            "a data device restoring the same snapshot, below it".to_string(),
            mapping(1, DATA_DEVICE, Some(&root_snapshot), root_size - 5),
            Some(refusal(root_size - 5, &root_snapshot, root_size)),
        ),
        (
            "a data device restoring the same snapshot, above it".to_string(),
            mapping(1, DATA_DEVICE, Some(&root_snapshot), root_size + 10),
            None,
        ),
        (
            // No snapshot named, so there is nothing for the volume to be smaller than.
            "a data device restoring no snapshot at all".to_string(),
            mapping(1, DATA_DEVICE, None, 1),
            None,
        ),
    ];

    for (case, mappings, expected) in rows {
        let before = instance_count(&router, &case).await;
        match expected {
            Some(message) => {
                let (status, code, reported) =
                    refused(&router, "RunInstances", &launch_params(&image_id, &mappings)).await;
                assert_eq!(
                    (status, code.as_str()),
                    (400, "InvalidBlockDeviceMapping"),
                    "case {case:?}: expected the block-device refusal, got {status} {code} \
                     {reported:?}"
                );
                assert_eq!(
                    reported, message,
                    "case {case:?}: expected the message {message:?}, got {reported:?}"
                );
                assert_eq!(
                    instance_count(&router, &case).await,
                    before,
                    "case {case:?}: a refused launch must create no instance"
                );
            }
            None => {
                let body = ok(
                    &router,
                    &case,
                    "RunInstances",
                    &launch_params(&image_id, &mappings),
                )
                .await;
                assert!(
                    element(&body, "instanceId").is_some(),
                    "case {case:?}: the launch must mint an instance, got {body}"
                );
                assert_eq!(
                    instance_count(&router, &case).await,
                    before + 1,
                    "case {case:?}: the served launch must create exactly one instance"
                );
            }
        }
    }
}

/// The same rule over the other two operations that create a volume from a snapshot: the
/// mappings an AMI is registered with, and `CreateVolume` over its own request.
#[tokio::test]
async fn the_same_bound_holds_wherever_a_volume_is_created_from_a_snapshot() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "a snapshot of the account's own volume";
    let (snapshot_id, snapshot_size) = own_snapshot(&router, case, 8).await;

    // `RegisterImage`: the mapping is the AMI's own, so the refusal is the block-device one.
    let registered = |size: i64, name: &str| -> Vec<Param> {
        vec![
            p("Name", name),
            p("RootDeviceName", "/dev/xvda"),
            p("BlockDeviceMapping.1.DeviceName", "/dev/xvda"),
            p("BlockDeviceMapping.1.Ebs.SnapshotId", &snapshot_id),
            p("BlockDeviceMapping.1.Ebs.VolumeSize", &size.to_string()),
        ]
    };
    let case = format!("an AMI registered with a {} GiB device", snapshot_size - 6);
    let (status, code, reported) = refused(
        &router,
        "RegisterImage",
        &registered(snapshot_size - 6, "undersized-register"),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidBlockDeviceMapping"),
        "case {case:?}: expected the block-device refusal, got {status} {code} {reported:?}"
    );
    assert_eq!(
        reported,
        refusal(snapshot_size - 6, &snapshot_id, snapshot_size),
        "case {case:?}: expected the shared sentence, got {reported:?}"
    );
    let case = "an AMI registered with a device larger than the snapshot";
    let body = ok(
        &router,
        case,
        "RegisterImage",
        &registered(snapshot_size + 4, "larger-register"),
    )
    .await;
    assert!(
        element(&body, "imageId").is_some(),
        "case {case:?}: the register must mint an AMI, got {body}"
    );

    // `CreateVolume`: the size is the request's own member, so the refusal is the
    // parameter-value one — the same sentence under a different code.
    // (case, the Size the request names, the code it must be refused with)
    let rows: [(&str, i64, Option<&str>); 4] = [
        ("a volume one GiB below the snapshot", 7, Some("InvalidParameterValue")),
        ("a volume far below the snapshot", 1, Some("InvalidParameterValue")),
        ("a volume of exactly the snapshot's size", 8, None),
        ("a volume larger than the snapshot", 40, None),
    ];
    for (case, size, expected) in rows {
        let params = vec![
            p("AvailabilityZone", ZONE),
            p("SnapshotId", &snapshot_id),
            p("Size", &size.to_string()),
        ];
        match expected {
            Some(code) => {
                let (status, reported_code, reported) =
                    refused(&router, "CreateVolume", &params).await;
                assert_eq!(
                    (status, reported_code.as_str()),
                    (400, code),
                    "case {case:?}: expected {code}, got {status} {reported_code} {reported:?}"
                );
                assert_eq!(
                    reported,
                    refusal(size, &snapshot_id, snapshot_size),
                    "case {case:?}: expected the shared sentence, got {reported:?}"
                );
            }
            None => {
                let body = ok(&router, case, "CreateVolume", &params).await;
                assert_eq!(
                    element(&body, "size").as_deref(),
                    Some(size.to_string().as_str()),
                    "case {case:?}: the volume must be the size asked for, got {body}"
                );
            }
        }
    }

    // And the volumes the refused calls would have created are not there: the account holds
    // the one volume the snapshot was taken of and the two the served rows created.
    let case = "the volumes the account holds";
    let body = ok(
        &router,
        case,
        "DescribeVolumes",
        &filters(&[("availability-zone", &[ZONE])]),
    )
    .await;
    assert_eq!(
        elements(&body, "volumeId").len(),
        3,
        "case {case:?}: a refused create must create no volume, got {body}"
    );
}

/// The sentence this suite expects is the one the crate words that refusal with, so a fourth
/// path that creates a volume from a snapshot cannot word it a fifth way.
#[test]
fn the_crate_words_that_refusal_in_one_place() {
    assert_eq!(
        ec2::state::volume_smaller_than_snapshot_message(4, "snap-0123456789abcdef0", 60),
        refusal(4, "snap-0123456789abcdef0", 60),
        "the refusal every path shares is the one this suite asserts"
    );
}
