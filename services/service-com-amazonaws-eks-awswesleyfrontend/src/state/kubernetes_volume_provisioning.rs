// SPDX-License-Identifier: CC0-1.0

//! The CSI PROVISIONING of a cluster's persistent volumes: the storage the driver a
//! claim's storage class names really creates for it.
//!
//! # The rule this module implements
//!
//! A dynamically provisioned PersistentVolume is backed by a volume of the service
//! that owns that kind of storage: the Amazon EBS CSI driver "will create and delete
//! EBS volumes" in the account, and the `csi.volumeHandle` of the PersistentVolume it
//! publishes is that EBS volume's own `VolumeId`. So the volume is created HERE, in
//! Amazon EC2's own records and through its one writer of a stored volume
//! ([`ec2::ComAmazonawsEc2Amazonec2State::insert_volume`], the same writer
//! `ec2:CreateVolume` reaches), and only then is the PersistentVolume written
//! ([`super::kubernetes_objects::ClusterObjects::record_provisioned_volume`]): a claim
//! is never reported as bound to a handle no volume of the account answers for.
//!
//! What the driver creates it from is the claim and its class: the SIZE is the storage
//! the claim asked for, rounded up to the whole gibibytes an EBS volume is sized in
//! (at least one, which is the smallest EBS volume there is); the TYPE, the IOPS, the
//! throughput and the encryption are the class's own parameters, whose names are the
//! driver's ([`VOLUME_TYPE_PARAMETER`] and the three beside it); and the ZONE is where
//! the workload runs — the Availability Zone of the node the pod that asked for the
//! claim was placed on, which is what makes the volume attachable to that node, and
//! for a class that provisions before any pod asks, a zone of the cluster's own
//! subnets. The volume carries the tags the driver puts on a volume it created for a
//! claim, so a client reading Amazon EC2 can tell which claim a volume belongs to.
//!
//! A driver the cluster does not RUN provisions nothing: the storage class of a claim
//! is only acted on where the cluster holds the add-on that provides that driver
//! ([`EBS_CSI_DRIVER_ADDON`]), exactly as on a cluster where the driver is not
//! installed — the claim stays `Pending` and nothing is claimed for it.
//!
//! Reclaiming is the same path in reverse: a volume this cluster has given up
//! ([`super::kubernetes_objects::ClusterObjects::released_volume_handles`]) is deleted
//! from Amazon EC2's records, so storage the cluster no longer has a volume object for
//! does not outlive it.
//!
//! # What is ATTACHED
//!
//! A workload that mounts a volume runs on a node, and the driver attaches the storage to
//! THAT node: the volume is an Amazon EBS volume attached to the node's instance, so
//! Amazon EC2 reports it `in-use` for as long as a pod of the cluster mounts it, and the
//! node's own block device mappings name it. The attachment is taken down again when no
//! pod mounts the volume any more, after which the volume reports `available` like any
//! other free volume, and it MOVES with the workload: a volume whose pod now runs on
//! another node is attached there instead. The device it is exposed at is the first free
//! one of the names the driver attaches a volume at ([`DRIVER_DEVICE_LETTERS`]), so two
//! volumes of one node are never exposed at one device.
//!
//! LOCK ORDER: the pass takes this service's store, releases it, takes the Amazon EC2
//! store's, releases that, and then takes this one's again to record what was created
//! — so no two store locks are ever held at once, the same contract
//! [`super::kubernetes_pod_addressing::settle_due_pod_addresses`] has.

use ::service_com_amazonaws_ec2_amazonec2::ops::types::{AttachVolumeOutput, Tag};
use ::service_com_amazonaws_ec2_amazonec2::state as ec2;

use super::kubernetes_persistent_volumes::{AwaitingProvisioning, ProvisionedVolume};
use super::kubernetes_resource_quotas::Quantity;
use super::ComAmazonawsEksAwswesleyfrontendState as ServiceStore;
use super::*;

/// The CSI driver the Amazon EBS CSI driver add-on provides, which is the
/// `provisioner` a storage class names to have its volumes created in Amazon EBS.
pub const EBS_CSI_DRIVER: &str = "ebs.csi.aws.com";

/// The Amazon EKS add-on that RUNS that driver on a cluster. A cluster without it
/// runs no such driver, so a claim of a class naming it is provisioned by nothing.
pub const EBS_CSI_DRIVER_ADDON: &str = "aws-ebs-csi-driver";

/// The storage-class parameters the Amazon EBS CSI driver reads, under the names the
/// driver itself documents for them: the volume type, the IOPS and throughput it
/// provisions, whether the volume is encrypted and the key it is encrypted under, and
/// the filesystem the driver formats it with.
pub const VOLUME_TYPE_PARAMETER: &str = "type";
/// See [`VOLUME_TYPE_PARAMETER`].
pub const IOPS_PARAMETER: &str = "iops";
/// See [`VOLUME_TYPE_PARAMETER`].
pub const THROUGHPUT_PARAMETER: &str = "throughput";
/// See [`VOLUME_TYPE_PARAMETER`].
pub const ENCRYPTED_PARAMETER: &str = "encrypted";
/// See [`VOLUME_TYPE_PARAMETER`].
pub const KMS_KEY_PARAMETER: &str = "kmsKeyId";
/// See [`VOLUME_TYPE_PARAMETER`].
pub const FILE_SYSTEM_TYPE_PARAMETER: &str = "csi.storage.k8s.io/fstype";

/// The filesystem the driver formats a volume with when its class names none, which
/// is the driver's own default.
pub const DEFAULT_FILE_SYSTEM_TYPE: &str = "ext4";

/// The tags the driver puts on a volume it created for a claim: the name of the
/// PersistentVolume it published, and the claim the volume was created for.
pub const CSI_VOLUME_NAME_TAG: &str = "CSIVolumeName";
/// See [`CSI_VOLUME_NAME_TAG`].
pub const CREATED_FOR_CLAIM_NAME_TAG: &str = "kubernetes.io/created-for/pvc/name";
/// See [`CSI_VOLUME_NAME_TAG`].
pub const CREATED_FOR_CLAIM_NAMESPACE_TAG: &str = "kubernetes.io/created-for/pvc/namespace";
/// See [`CSI_VOLUME_NAME_TAG`].
pub const CREATED_FOR_VOLUME_NAME_TAG: &str = "kubernetes.io/created-for/pv/name";

/// How many bytes one gibibyte is, which is the unit an Amazon EBS volume is sized
/// in ("the size of the volume, in GiBs", `CreateVolumeRequest$Size`).
const BYTES_PER_GIB: i128 = 1024 * 1024 * 1024;

/// The smallest Amazon EBS volume there is, in GiB — the floor a claim asking for
/// less is provisioned at, since storage is provisioned in whole units.
const MIN_VOLUME_GIB: i32 = 1;

/// The device names the Amazon EBS CSI driver attaches a volume at on a Linux node: the
/// driver's own list starts at `/dev/xvdba` and runs through the alphabet, so the first
/// free one of them is the device a volume is exposed at.
const DRIVER_DEVICE_LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";
/// The prefix those names carry ([`DRIVER_DEVICE_LETTERS`]).
const DRIVER_DEVICE_PREFIX: &str = "/dev/xvdb";

/// How many volumes one pass provisions.
///
/// CHOSEN, under the rule every bound of this data plane follows: the claims a cluster
/// owes a volume accumulate while nobody calls, and each one asks Amazon EC2 for a
/// volume, so one request never drains an arbitrary backlog of them. The rest stay due
/// and are provisioned by the next request; nothing is lost, and no volume changes,
/// because a volume once created is recorded on the object that reports it.
const MAX_VOLUMES_PER_REQUEST: usize = 8;

/// The Amazon EC2 records this cluster's CSI driver creates its volumes in.
///
/// Taken once, when the cluster's API address is opened, and held for as long as that
/// address is — the way the records the networking plugin takes its pod addresses out
/// of are ([`super::kubernetes_pod_addressing::PodAddressPlane`]).
#[derive(Clone)]
pub struct VolumeProvisioningPlane {
    /// The store the account's EBS volumes and subnets live in; `None` for an emulator
    /// with no Amazon EC2 mounted, which has nowhere to create a volume — so a claim
    /// of such an emulator is provisioned by nothing rather than bound to a handle
    /// nothing holds.
    ec2: Option<::engine::ServiceState<ec2::ComAmazonawsEc2Amazonec2State>>,
}

/// Written by hand rather than derived: a store handle does not render, and what is
/// diagnosable is whether the records are reachable at all.
impl ::std::fmt::Debug for VolumeProvisioningPlane {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("VolumeProvisioningPlane")
            .field("ec2", &self.ec2.is_some())
            .finish()
    }
}

impl VolumeProvisioningPlane {
    /// The Amazon EC2 records in `engine`.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        Self {
            ec2: ec2::service_state(engine),
        }
    }
}

/// Create the storage every claim of the cluster keyed `key` that the clock already
/// owes a volume needs, publish the PersistentVolume for it, and give back the storage
/// of the volumes the cluster has reclaimed.
///
/// Called with NO store of this service held (see the module docs), and idempotent: a
/// claim that is already bound is owed nothing, so running this again — which every
/// later request does — changes nothing a caller sees.
pub fn settle_due_volume_provisioning(
    state: &::engine::ServiceState<ServiceStore>,
    plane: &VolumeProvisioningPlane,
    key: &(String, String),
    now: SystemTime,
) {
    // An emulator with no Amazon EC2 has nowhere to create a volume, and no volume of
    // it to give back.
    let Some(ec2_state) = plane.ec2.as_ref() else {
        return;
    };
    let (awaiting, released, mounted, zones, instances, subnets) = {
        let mut store = state.lock();
        // Which zone the volume for a claim has to be created in, and which INSTANCE each
        // node is, read while this store is held: the zone of the node the claim's
        // consumer runs on, and the instance the storage is attached to.
        let nodes = store.scheduler_nodes(&key.0, &key.1);
        // The subnets the cluster was created with, which are the zones a volume
        // provisioned before any pod asked for the claim may be created in.
        let subnets = store
            .clusters
            .get(key)
            .and_then(|cluster| cluster.resources_vpc_config.as_ref())
            .and_then(|vpc_config| vpc_config.subnet_ids.clone())
            .unwrap_or_default();
        // Only a cluster RUNNING the driver provisions through it: the driver is an
        // add-on's own workload, so the question is whether that add-on's resources
        // are applied in the cluster at `now`, which is the one reading this plane
        // takes of an installed add-on
        // ([`super::kubernetes_workloads::managed_workloads`]).
        let runs_the_driver =
            super::kubernetes_workloads::managed_workloads(&store, &key.0, &key.1, now)
                .iter()
                .any(|workload| workload.addon == EBS_CSI_DRIVER_ADDON);
        let Some(plane) = store.kubernetes_api.get_mut(key) else {
            return;
        };
        let released = ::std::mem::take(&mut plane.objects.released_volume_handles);
        let mut awaiting = if runs_the_driver {
            plane.objects.claims_awaiting_provisioning(now)
        } else {
            Vec::new()
        };
        awaiting.retain(|claim| claim.provisioner == EBS_CSI_DRIVER);
        awaiting.truncate(MAX_VOLUMES_PER_REQUEST);
        // Where each volume of this cluster is mounted, for the ones whose storage is not
        // attached there yet: what the driver attaches, and what it detaches.
        let mounted = plane.objects.volumes_awaiting_attachment();
        let zones: BTreeMap<String, String> = nodes
            .iter()
            .filter(|node| !node.availability_zone.is_empty())
            .map(|node| (node.name.clone(), node.availability_zone.clone()))
            .collect();
        let instances: BTreeMap<String, String> = nodes
            .into_iter()
            .filter(|node| !node.instance_id.is_empty())
            .map(|node| (node.name, node.instance_id))
            .collect();
        (awaiting, released, mounted, zones, instances, subnets)
    };
    if awaiting.is_empty() && released.is_empty() && mounted.is_empty() {
        return;
    }
    let (created, attached) = {
        let mut ec2_store = ec2_state.lock();
        // The storage of the volumes this cluster has reclaimed goes FIRST, so the
        // account is holding none of it before this pass creates another.
        for handle in &released {
            ec2_store.remove_volume(handle);
        }
        // A zone of the cluster's own subnets, for a volume provisioned before any pod
        // asked for the claim: the subnets are Amazon EC2's records, so the zone is
        // read off them rather than chosen here.
        let subnet_zone = subnets
            .iter()
            .filter_map(|subnet_id| ec2_store.subnets.get(subnet_id))
            .filter_map(|subnet| subnet.availability_zone.clone())
            .min();
        let created: Vec<(AwaitingProvisioning, ProvisionedVolume)> = awaiting
            .into_iter()
            .filter_map(|claim| {
                let zone = claim
                    .consumer_node
                    .as_deref()
                    .and_then(|node| zones.get(node).cloned())
                    .or_else(|| subnet_zone.clone())?;
                provision_volume(&mut ec2_store, &claim, &zone, now)
                    .map(|volume| (claim, volume))
            })
            .collect();
        // The storage each volume a workload mounts is attached to the node that workload
        // runs on, and the attachment of one nothing mounts is taken down. What really
        // happened is answered back, so a volume the storage could not be attached for
        // stays owed rather than being recorded as attached.
        let attached: Vec<(String, Option<String>)> = mounted
            .into_iter()
            .filter(|(handle, node)| {
                let instance = node
                    .as_deref()
                    .and_then(|node| instances.get(node))
                    .map(String::as_str);
                // A node this emulator holds no instance for is capacity no Amazon EBS
                // volume can be attached to: nothing is attached for it and nothing is
                // recorded, so the volume is not reported as attached to a node the
                // storage is not on.
                if node.is_some() && instance.is_none() {
                    return false;
                }
                attach_where_mounted(&mut ec2_store, handle, instance)
            })
            .collect();
        (created, attached)
    };
    if created.is_empty() && attached.is_empty() {
        return;
    }
    let mut store = state.lock();
    let Some(plane) = store.kubernetes_api.get_mut(key) else {
        return;
    };
    // Where the storage of each volume is attached now, as the component that owns it
    // answered.
    plane.objects.record_volume_attachments(attached);
    for (claim, volume) in created {
        // A claim that is gone, or that another request has already had a volume
        // created for, takes none: the storage goes back instead of being held by
        // nothing
        // ([`super::kubernetes_objects::ClusterObjects::record_provisioned_volume`]
        // records that).
        plane.objects.record_provisioned_volume(&claim, volume);
    }
}

/// ATTACH the storage `handle` to `instance`, the way the driver attaches a volume to the
/// node that mounts it — and take down every attachment it holds elsewhere, which is what
/// a volume whose workload now runs on another node needs. `None` for a volume no pod
/// mounts, whose attachments are all taken down.
///
/// Answers whether the storage is now attached exactly where it is wanted — `false` for a
/// volume the account no longer holds, and for one whose node has no device left to expose
/// it at, neither of which is recorded as attached.
///
/// Idempotent: a volume already attached where it is wanted is left exactly as it is, so
/// running this again — which every later request does — changes nothing a caller sees.
fn attach_where_mounted(
    ec2_store: &mut ec2::ComAmazonawsEc2Amazonec2State,
    handle: &str,
    instance: Option<&str>,
) -> bool {
    let at = ::std::time::Instant::now();
    let Some(record) = ec2_store.volumes.get(handle) else {
        return false;
    };
    // Every attachment the volume holds, with the state it is in: one that is coming DOWN
    // is not an attachment the storage can be reached through, so it is not one the volume
    // is already attached by — it is only still on the record until the clock takes it off.
    let held: Vec<(String, String, bool)> = record
        .attachments_at(at)
        .iter()
        .filter_map(|attachment| {
            Some((
                attachment.instance_id.clone()?,
                attachment.device.clone()?,
                attachment.state.as_deref() == Some(ec2::VOLUME_ATTACHMENT_STATE_DETACHING),
            ))
        })
        .collect();
    // An attachment anywhere but where the volume is mounted goes down first, so the
    // device it was exposed at is free again before the one below is chosen.
    for (attached_to, device, coming_down) in &held {
        if !coming_down && instance.is_none_or(|wanted| wanted != attached_to) {
            ec2_store.detach_volume_from_instance(handle, attached_to, device);
        }
    }
    let Some(instance) = instance else {
        return true;
    };
    if held
        .iter()
        .any(|(attached_to, _, coming_down)| attached_to == instance && !coming_down)
    {
        return true;
    }
    let Some(device) = free_device(ec2_store, instance, at) else {
        return false;
    };
    ec2_store.attach_volume_to_instance(
        handle,
        AttachVolumeOutput {
            volume_id: Some(handle.to_string()),
            instance_id: Some(instance.to_string()),
            device: Some(device),
            // The attachment is made the way `ec2:AttachVolume` makes one: it starts
            // `attaching` and the clock owes it `attached`, while the volume reports
            // `in-use` from the moment it holds it.
            state: Some(ec2::VOLUME_ATTACHMENT_STATE_ATTACHING.to_string()),
            ..AttachVolumeOutput::default()
        },
    )
}

/// The first device name of the driver's own list that `instance` has nothing attached
/// at, and `None` when every one of them is taken — in which case the volume is not
/// attached rather than exposed at a device something else holds.
fn free_device(
    ec2_store: &ec2::ComAmazonawsEc2Amazonec2State,
    instance: &str,
    at: ::std::time::Instant,
) -> Option<String> {
    let taken: ::std::collections::BTreeSet<String> = ec2_store
        .volumes
        .values()
        .flat_map(|record| record.attachments_at(at))
        .filter(|attachment| attachment.instance_id.as_deref() == Some(instance))
        .filter_map(|attachment| attachment.device)
        .collect();
    DRIVER_DEVICE_LETTERS
        .chars()
        .map(|letter| format!("{DRIVER_DEVICE_PREFIX}{letter}"))
        .find(|device| !taken.contains(device))
}

/// Create the Amazon EBS volume the claim `claim` asks for, in `zone`, and answer what
/// it provides — `None` when Amazon EC2 stored none, in which case the claim stays
/// unbound rather than being bound to storage nothing holds.
fn provision_volume(
    ec2_store: &mut ec2::ComAmazonawsEc2Amazonec2State,
    claim: &AwaitingProvisioning,
    zone: &str,
    now: SystemTime,
) -> Option<ProvisionedVolume> {
    let size = volume_size_gib(&claim.requested_storage)?;
    // The name the provisioner will publish the volume under, which is one of the tags
    // the driver puts on the storage it creates — the same name
    // [`ClusterObjects::record_provisioned_volume`] records it under, so the tag and
    // the object cannot disagree.
    let volume_name = format!(
        "{}{}",
        super::kubernetes_persistent_volumes::PROVISIONED_VOLUME_NAME_PREFIX,
        claim.claim_uid
    );
    let parameter = |name: &str| claim.parameters.get(name).filter(|value| !value.is_empty());
    let spec = ec2::VolumeSpec {
        availability_zone: zone.to_string(),
        size: Some(size),
        volume_type: parameter(VOLUME_TYPE_PARAMETER).cloned(),
        iops: parameter(IOPS_PARAMETER).and_then(|iops| iops.parse().ok()),
        throughput: parameter(THROUGHPUT_PARAMETER)
            .and_then(|throughput| throughput.parse().ok()),
        encrypted: parameter(ENCRYPTED_PARAMETER).map(|encrypted| encrypted == "true"),
        kms_key_id: parameter(KMS_KEY_PARAMETER).cloned(),
        tags: driver_tags(claim, &volume_name),
        ..ec2::VolumeSpec::default()
    };
    let handle = ec2_store.insert_volume(spec)?;
    let file_system = parameter(FILE_SYSTEM_TYPE_PARAMETER)
        .cloned()
        .unwrap_or_else(|| DEFAULT_FILE_SYSTEM_TYPE.to_string());
    Some(ProvisionedVolume {
        handle,
        // The capacity the volume really provides, which is the whole gibibytes it
        // was created with rather than the amount the claim asked for.
        capacity: format!("{size}Gi"),
        file_system,
        attributes: BTreeMap::new(),
        created_at: now,
    })
}

/// The tags the driver puts on a volume it created for `claim`: the PersistentVolume
/// it publishes for it, and the claim itself.
#[must_use]
fn driver_tags(claim: &AwaitingProvisioning, volume_name: &str) -> Vec<Tag> {
    [
        (CSI_VOLUME_NAME_TAG, volume_name),
        (CREATED_FOR_CLAIM_NAME_TAG, claim.claim_name.as_str()),
        (CREATED_FOR_CLAIM_NAMESPACE_TAG, claim.namespace.as_str()),
        (CREATED_FOR_VOLUME_NAME_TAG, volume_name),
    ]
    .into_iter()
    .map(|(key, value)| Tag {
        key: Some(key.to_string()),
        value: Some(value.to_string()),
    })
    .collect()
}

/// The size in GiB of the volume a claim asking for `requested` is provisioned at: the
/// amount it asked for, rounded UP to the whole gibibytes Amazon EBS sizes a volume in
/// — so a claim never gets less than it asked for — and at least
/// [`MIN_VOLUME_GIB`].
///
/// `None` for text that is no Kubernetes quantity, and for an amount larger than a
/// volume can be sized in: nothing is created for either.
#[must_use]
fn volume_size_gib(requested: &str) -> Option<i32> {
    let bytes = Quantity::parse(requested)?.milli_units() / 1000;
    let gibibytes = bytes
        .checked_add(BYTES_PER_GIB - 1)?
        .checked_div(BYTES_PER_GIB)?;
    i32::try_from(gibibytes).ok().map(|size| size.max(MIN_VOLUME_GIB))
}
