// SPDX-License-Identifier: CC0-1.0

//! The size of a volume RESTORED FROM A SNAPSHOT: the one rule every path that creates one
//! holds to, and the sentence EC2 refuses a volume that breaks it with.
//!
//! "If you specify a snapshot, the default is the snapshot size, and you can specify a volume
//! size that is equal to or larger than the snapshot size" (`CreateVolumeRequest$Size`, and
//! the same clause for the `EbsBlockDevice$VolumeSize` of a block device mapping): a volume
//! restores every block the snapshot holds, so one smaller than its snapshot could not hold
//! them. The rule is a fact of the VOLUME rather than of one operation, so it holds wherever
//! a volume is created from a snapshot — `CreateVolume` over its own request, `RegisterImage`
//! over the mappings an AMI is registered with, and `RunInstances` over the devices a launch
//! creates — and all three word the refusal with [`volume_smaller_than_snapshot_message`].
//!
//! Only the CODE differs, because it is a fact of the member at fault: a request that names
//! the size directly is refused `InvalidParameterValue`, while a block device mapping that
//! carries it is refused `InvalidBlockDeviceMapping` ("a block device mapping parameter is not
//! valid. The returned message indicates the incorrect parameter", EC2 API "Error codes").
//!
//! Nothing here writes: the snapshot a device names is resolved through the ONE reading of the
//! account-visible snapshot inventory ([`visible_snapshot`]), so a device's snapshot size is
//! the size a `DescribeSnapshots` of that same id reports.

use std::time::{Instant, SystemTime};

use super::*;

/// EC2's code for a block device mapping the request cannot be served with: "a block device
/// mapping parameter is not valid. The returned message indicates the incorrect parameter"
/// (EC2 API "Error codes", `InvalidBlockDeviceMapping`).
pub const INVALID_BLOCK_DEVICE_MAPPING: &str = "InvalidBlockDeviceMapping";

/// Refuse a block device mapping the way EC2 does: HTTP 400
/// [`INVALID_BLOCK_DEVICE_MAPPING`], with a message naming the device or the value at fault.
pub fn invalid_block_device_mapping<E>(
    message: impl Into<String>,
) -> crate::scaffolded::Scaffolded<E> {
    crate::scaffolded::Scaffolded::service_error(INVALID_BLOCK_DEVICE_MAPPING, 400, message)
}

/// The sentence EC2 refuses a volume of `size` GiB restored from the snapshot `snapshot_id`
/// names, which holds `snapshot_size` GiB, with.
///
/// FIXED text with the request's own value, the snapshot it named and that snapshot's size in
/// it, so the three operations that apply the rule cannot word it three ways.
pub fn volume_smaller_than_snapshot_message(
    size: i32,
    snapshot_id: &str,
    snapshot_size: i32,
) -> String {
    format!(
        "Volume of size {size}GB is smaller than snapshot '{snapshot_id}', \
         expect size >= {snapshot_size}GB"
    )
}

/// Refuse `devices` — the Amazon EBS devices one request would create, as
/// `(device name, device)` — when any of them restores a snapshot of the account-visible
/// inventory into a volume smaller than that snapshot.
///
/// A device that names no snapshot, or no size of its own, breaks no bound: the volume is
/// then created at the snapshot's own size. A snapshot id no side of the inventory resolves
/// carries no size to compare against, and is a fact of that member rather than of this rule,
/// so it is left to the caller's own resolution of it.
///
/// `now` is the monotonic clock the account's own records derive their state from and
/// `observed` the wall-clock instant the direct-API side compares its timeouts against, as
/// [`visible_snapshot`] takes them.
///
/// LOCK ORDER: called with this service's store already locked, exactly as
/// [`visible_snapshot`] is.
pub fn refuse_volume_smaller_than_its_snapshot<'devices, E, Eng: Send + Sync + 'static>(
    store: &ComAmazonawsEc2Amazonec2State,
    engine: &Eng,
    devices: impl IntoIterator<Item = &'devices EbsBlockDevice>,
    now: Instant,
    observed: SystemTime,
) -> Result<(), crate::scaffolded::Scaffolded<E>> {
    for ebs in devices {
        let (Some(snapshot_id), Some(size)) = (ebs.snapshot_id.as_deref(), ebs.volume_size) else {
            continue;
        };
        let Some(snapshot_size) = visible_snapshot(store, engine, snapshot_id, now, observed)
            .and_then(|snapshot| snapshot.volume_size)
        else {
            continue;
        };
        if size < snapshot_size {
            return Err(invalid_block_device_mapping(
                volume_smaller_than_snapshot_message(size, snapshot_id, snapshot_size),
            ));
        }
    }
    Ok(())
}
