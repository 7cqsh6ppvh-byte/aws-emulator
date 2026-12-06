// SPDX-License-Identifier: CC0-1.0

//! The PERSISTENT VOLUMES of one cluster and the CLAIMS on them: the storage a
//! workload asks for, the volume the cluster's provisioner creates for it, and the
//! files that volume holds.
//!
//! # The rule this module implements
//!
//! A workload asks for storage by CLAIM: "a PersistentVolumeClaim (PVC) is a request
//! for storage by a user", and "a PersistentVolume (PV) is a piece of storage in the
//! cluster … a resource in the cluster just like a node is a cluster resource". The
//! two are joined by BINDING: a claim is satisfied by a volume that has at least the
//! capacity it asked for, serves the access modes it asked for and belongs to the
//! storage class it named — a claim that names no such volume is `Pending`, and a
//! bound claim and its volume name each other ("once bound, PersistentVolumeClaim
//! binds are exclusive").
//!
//! Where no volume satisfies the claim, the volume is DYNAMICALLY PROVISIONED: the
//! provisioner the claim's storage class names creates one
//! ([`super::kubernetes_storage_classes`]), and WHEN it does is the class's
//! `volumeBindingMode` — `Immediate` provisions as soon as the claim is created, while
//! `WaitForFirstConsumer` "will delay the binding and provisioning of a
//! PersistentVolume until a Pod using the PersistentVolumeClaim is created". A claim
//! whose class names a provisioner no driver of this cluster provides stays `Pending`,
//! exactly as it does on a cluster without that driver installed: nothing provisions
//! it, so nothing is claimed for it.
//!
//! The volume is a REAL resource of the component that owns that kind of storage: the
//! Amazon EBS CSI driver provisions an Amazon EBS volume in the account, and the
//! `csi.volumeHandle` of the PersistentVolume is that volume's own id
//! ([`super::kubernetes_volume_provisioning`]). Nothing here invents a handle for
//! storage nothing holds.
//!
//! # What a pod MOUNTS
//!
//! A pod reaches a claim's storage by mounting it: a `volumes[]` entry with a
//! `persistentVolumeClaim.claimName`, mounted into a container at the `mountPath` of
//! the `volumeMounts[]` entry naming that volume. What the container's program reads
//! and writes under that path is the VOLUME's own files
//! ([`PersistentVolumeObject::files`]), held beside the volume rather than beside the
//! pod — which is the whole point of a persistent volume: a pod that is rescheduled,
//! or replaced by another pod mounting the same claim, reads what the previous one
//! wrote. A pod whose claim is not bound yet has no volume to mount, so its containers
//! are not started ([`super::kubernetes_container_run`]) and the pod stays `Pending`,
//! the way a pod waiting for its storage does.
//!
//! # Bounds
//!
//! The claims of a namespace are bounded by [`MAX_CLAIMS_PER_NAMESPACE`] and the
//! volumes of a cluster by [`MAX_PERSISTENT_VOLUMES_PER_CLUSTER`]; what ONE volume
//! keeps of what a program wrote is bounded by [`MAX_FILES_PER_VOLUME`] and
//! [`MAX_VOLUME_FILE_BYTES`], because those bytes are this process's memory. Nothing
//! here opens a host file: every entry is one this process holds.

use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::{invalid_member, ObjectMetadata};
use super::kubernetes_objects::{
    deleted_status_json, manifest_name, new_object_uid, ApiRefusal, ClusterObjects, PodObject,
    CORE_API_VERSION,
};
use super::kubernetes_resource_quotas::Quantity;
use super::kubernetes_storage_classes::{
    RECLAIM_POLICY_DELETE, VOLUME_BINDING_WAIT_FOR_FIRST_CONSUMER,
};
use super::*;

/// The resources a claim and a volume are addressed and refused by, the kinds they
/// report, and the names discovery reports them under.
pub const PERSISTENT_VOLUME_CLAIMS_RESOURCE: &str = "persistentvolumeclaims";
pub const PERSISTENT_VOLUME_CLAIM_KIND: &str = "PersistentVolumeClaim";
const PERSISTENT_VOLUME_CLAIM_LIST_KIND: &str = "PersistentVolumeClaimList";
/// The short name `kubectl get pvc` addresses the claims by.
pub const PERSISTENT_VOLUME_CLAIM_SHORT_NAME: &str = "pvc";
pub const PERSISTENT_VOLUMES_RESOURCE: &str = "persistentvolumes";
pub const PERSISTENT_VOLUME_KIND: &str = "PersistentVolume";
const PERSISTENT_VOLUME_LIST_KIND: &str = "PersistentVolumeList";
/// See [`PERSISTENT_VOLUME_CLAIM_SHORT_NAME`].
pub const PERSISTENT_VOLUME_SHORT_NAME: &str = "pv";

/// The fields a PERSISTENT VOLUME may be SELECTED by: its own name — a volume belongs
/// to no namespace — and the phase it is in, the two fields the API server's own
/// registry for a cluster-scoped object with a phase indexes
/// ([`super::kubernetes_lists::ListRequest::fields_limited_to`] refuses any other).
pub const PERSISTENT_VOLUME_FIELD_SELECTORS: &[(&str, &str)] = &[
    ("metadata.name", "metadata.name"),
    ("status.phase", "status.phase"),
];

/// The `PersistentVolumeClaim$status.phase` values this plane reports: "Pending used
/// for PersistentVolumeClaims that are not yet bound" and "Bound used for
/// PersistentVolumeClaims that are bound".
pub const CLAIM_PHASE_PENDING: &str = "Pending";
/// See [`CLAIM_PHASE_PENDING`].
pub const CLAIM_PHASE_BOUND: &str = "Bound";

/// The `PersistentVolume$status.phase` values this plane reports: "Available … a free
/// resource that is not yet bound to a claim", "Bound … the volume is bound to a
/// claim" and "Released … the claim has been deleted, but the resource is not yet
/// reclaimed by the cluster".
pub const VOLUME_PHASE_AVAILABLE: &str = "Available";
/// See [`VOLUME_PHASE_AVAILABLE`].
pub const VOLUME_PHASE_BOUND: &str = "Bound";
/// See [`VOLUME_PHASE_AVAILABLE`].
pub const VOLUME_PHASE_RELEASED: &str = "Released";

/// The `accessModes` a claim and a volume may name: the four
/// `PersistentVolumeAccessMode` values — "ReadWriteOnce … can be mounted as
/// read-write by a single node", "ReadOnlyMany", "ReadWriteMany" and "ReadWriteOncePod
/// … can be mounted as read-write by a single Pod".
pub const ACCESS_MODE_READ_WRITE_ONCE: &str = "ReadWriteOnce";
/// See [`ACCESS_MODE_READ_WRITE_ONCE`].
pub const ACCESS_MODES: [&str; 4] = [
    ACCESS_MODE_READ_WRITE_ONCE,
    "ReadOnlyMany",
    "ReadWriteMany",
    "ReadWriteOncePod",
];

/// The `volumeMode` values: "Filesystem … is implied when not included" and "Block".
pub const VOLUME_MODE_FILESYSTEM: &str = "Filesystem";
/// See [`VOLUME_MODE_FILESYSTEM`].
pub const VOLUME_MODES: [&str; 2] = [VOLUME_MODE_FILESYSTEM, "Block"];

/// The annotation a dynamically provisioned volume carries, naming WHAT provisioned
/// it: "pv.kubernetes.io/provisioned-by".
pub const PROVISIONED_BY_ANNOTATION: &str = "pv.kubernetes.io/provisioned-by";

/// The annotation the provisioning controller puts on a claim it has taken on, naming
/// the provisioner that is to create its volume:
/// "volume.kubernetes.io/storage-provisioner" (and the beta spelling beside it, which
/// the controller still writes).
pub const STORAGE_PROVISIONER_ANNOTATION: &str = "volume.kubernetes.io/storage-provisioner";
/// See [`STORAGE_PROVISIONER_ANNOTATION`].
pub const BETA_STORAGE_PROVISIONER_ANNOTATION: &str =
    "volume.beta.kubernetes.io/storage-provisioner";

/// The annotations the binding controller puts on a claim it has bound:
/// "pv.kubernetes.io/bind-completed" and "pv.kubernetes.io/bound-by-controller",
/// whose value is the `"yes"` the controller writes.
pub const BIND_COMPLETED_ANNOTATION: &str = "pv.kubernetes.io/bind-completed";
/// See [`BIND_COMPLETED_ANNOTATION`].
pub const BOUND_BY_CONTROLLER_ANNOTATION: &str = "pv.kubernetes.io/bound-by-controller";
/// See [`BIND_COMPLETED_ANNOTATION`].
pub const CONTROLLER_ANNOTATION_VALUE: &str = "yes";

/// The prefix the provisioner names a volume it created for a claim with: a
/// dynamically provisioned volume is named `pvc-<the claim's uid>`.
pub const PROVISIONED_VOLUME_NAME_PREFIX: &str = "pvc-";

/// How long a claim reports `Pending` before the clock owes it the volume its
/// provisioner creates.
///
/// Provisioning a volume is asynchronous work the cluster does for a claim, so it is
/// owed a SPAN like every other asynchronous move of this service
/// ([`UPDATE_COMPLETION_DELAY`]): it is non-zero, so a client that reads the claim
/// straight after creating it sees the phase an unbound claim is in, and the due
/// instant is stored on the claim — nothing sleeps for it.
pub const CLAIM_PROVISIONING_DELAY: Duration = UPDATE_COMPLETION_DELAY;

/// How many claims one namespace holds, and how many volumes one cluster holds.
///
/// CHOSEN, not published: the Kubernetes API puts no limit on either, and a caller can
/// create them without end, so the store needs a bound of its own. They are the bounds
/// this plane already puts on the other objects a client creates in bulk, far above
/// the handful a cluster of this emulator is driven with.
pub const MAX_CLAIMS_PER_NAMESPACE: usize = 64;
/// See [`MAX_CLAIMS_PER_NAMESPACE`].
pub const MAX_PERSISTENT_VOLUMES_PER_CLUSTER: usize = 128;

/// How many files ONE volume keeps of what a program wrote, and how many bytes they
/// hold together.
///
/// EMULATOR ceilings: a volume's files are this process's memory, so what a
/// container's program can leave on one is bounded here rather than by what the
/// program writes. A write past either ceiling is not kept, which is what a filesystem
/// with no room answers; the bytes a program wrote inside the container are the
/// session's own and are bounded by that session.
pub const MAX_FILES_PER_VOLUME: usize = 64;
/// See [`MAX_FILES_PER_VOLUME`].
pub const MAX_VOLUME_FILE_BYTES: usize = 64 * 1024;

/// One PersistentVolumeClaim as this cluster's API server holds it.
#[derive(Debug)]
pub struct PersistentVolumeClaimObject {
    pub uid: String,
    pub created_at: SystemTime,
    /// The revision the write that last stored this claim was stamped with.
    pub resource_version: u64,
    /// The labels and annotations the manifest carried, and the ones the
    /// provisioning and binding controllers wrote onto it.
    pub metadata: ObjectMetadata,
    /// `spec.accessModes`: the modes the claim asks the volume to serve.
    pub access_modes: Vec<String>,
    /// `spec.resources.requests.storage`, as the manifest wrote it — the amount of
    /// storage the claim asks for.
    pub requested_storage: String,
    /// `spec.storageClassName`: the class the claim asks to be provisioned by, and
    /// `None` for a claim that names none, which is provisioned by the cluster's
    /// default class ([`ClusterObjects::storage_class_for`]).
    pub storage_class_name: Option<String>,
    /// `spec.volumeMode`, as the create defaulted it.
    pub volume_mode: String,
    /// `spec.volumeName`: the volume the claim asks for BY NAME, for a client that
    /// binds a claim to a volume it created itself.
    pub requested_volume_name: Option<String>,
    /// The phase the claim has reached.
    pub phase: String,
    /// The volume this claim is BOUND to, and `None` for one nothing satisfies yet.
    pub volume_name: Option<String>,
    /// When set, the instant at which the clock owes this claim the volume its
    /// provisioner creates. Cleared once the claim is bound.
    pub provisioning_due_at: Option<SystemTime>,
}

impl PersistentVolumeClaimObject {
    /// This claim as a client reads it: the spec the create stored and the status the
    /// binding reached.
    #[must_use]
    pub fn to_json(
        &self,
        namespace: &str,
        name: &str,
        bound_capacity: Option<&str>,
    ) -> ::serde_json::Value {
        let mut spec = ::serde_json::Map::new();
        spec.insert(
            "accessModes".to_string(),
            ::serde_json::json!(self.access_modes),
        );
        spec.insert(
            "resources".to_string(),
            ::serde_json::json!({ "requests": { "storage": self.requested_storage } }),
        );
        if let Some(class) = self.storage_class_name.as_deref() {
            spec.insert("storageClassName".to_string(), ::serde_json::json!(class));
        }
        spec.insert(
            "volumeMode".to_string(),
            ::serde_json::json!(self.volume_mode),
        );
        // The volume the claim is bound to is reported under `spec.volumeName`, which
        // is the member the binding writes — and the one a client that binds a claim
        // itself wrote.
        if let Some(volume) = self
            .volume_name
            .as_deref()
            .or(self.requested_volume_name.as_deref())
        {
            spec.insert("volumeName".to_string(), ::serde_json::json!(volume));
        }
        let mut status = ::serde_json::Map::new();
        status.insert("phase".to_string(), ::serde_json::json!(self.phase));
        // A bound claim reports the modes and the capacity of the volume it is bound
        // to, which is what the workload really got.
        if self.volume_name.is_some() {
            status.insert(
                "accessModes".to_string(),
                ::serde_json::json!(self.access_modes),
            );
            if let Some(capacity) = bound_capacity {
                status.insert(
                    "capacity".to_string(),
                    ::serde_json::json!({ "storage": capacity }),
                );
            }
        }
        ::serde_json::json!({
            "kind": PERSISTENT_VOLUME_CLAIM_KIND,
            "apiVersion": CORE_API_VERSION,
            "metadata": self.metadata.render(
                name,
                Some(namespace),
                &self.uid,
                self.created_at,
                self.resource_version,
            ),
            "spec": ::serde_json::Value::Object(spec),
            "status": ::serde_json::Value::Object(status),
        })
    }
}

/// The claim one volume is bound to: `PersistentVolume$spec.claimRef`, "the binding
/// reference to the PersistentVolumeClaim bound to this volume".
#[derive(Debug, Clone)]
pub struct ClaimReference {
    pub namespace: String,
    pub name: String,
    /// The claim's own uid, so a volume bound to a claim is not held by a later claim
    /// of the same name.
    pub uid: String,
}

/// One PersistentVolume as this cluster's API server holds it.
#[derive(Debug)]
pub struct PersistentVolumeObject {
    pub uid: String,
    pub created_at: SystemTime,
    /// The revision the write that last stored this volume was stamped with.
    pub resource_version: u64,
    pub metadata: ObjectMetadata,
    /// `spec.capacity.storage`: the storage the volume really provides.
    pub capacity: String,
    pub access_modes: Vec<String>,
    /// `spec.persistentVolumeReclaimPolicy`: what becomes of the volume when its
    /// claim is deleted, which a dynamically provisioned volume takes from its class.
    pub reclaim_policy: String,
    /// `spec.storageClassName`: the class this volume belongs to.
    pub storage_class_name: Option<String>,
    pub volume_mode: String,
    /// The SOURCE the volume is backed by, as the object reports it — the `csi`
    /// member of a volume a CSI driver provisioned, whose `volumeHandle` is the id of
    /// the volume that driver really created, or whatever source a client that
    /// created the volume itself declared. `None` for a volume whose manifest
    /// declared none.
    pub source: Option<::serde_json::Value>,
    /// The claim this volume is bound to, and `None` for a free one.
    pub claim: Option<ClaimReference>,
    pub phase: String,
    /// The provisioner that created this volume, for one that was dynamically
    /// provisioned — what its [`PROVISIONED_BY_ANNOTATION`] names. `None` for a
    /// volume a client created itself.
    pub provisioned_by: Option<String>,
    /// The FILES this volume holds, by their path under the directory it is mounted
    /// at: what the programs of the pods that mounted it wrote
    /// ([`super::kubernetes_container_run`]), kept beside the volume so the next pod
    /// that mounts the same claim reads them. Bounded by [`MAX_FILES_PER_VOLUME`] and
    /// [`MAX_VOLUME_FILE_BYTES`].
    pub files: BTreeMap<String, String>,
    /// The node the driver has ATTACHED the storage behind this volume to, as it last
    /// recorded it ([`super::kubernetes_volume_provisioning`]) — `None` for a volume
    /// whose storage is attached to nothing.
    ///
    /// It is what says whether the attachment still matches where the volume is MOUNTED:
    /// a volume a pod mounts on another node, and one no pod mounts any more, is owed a
    /// change in the component that owns the storage
    /// ([`ClusterObjects::volumes_awaiting_attachment`]).
    pub attached_to: Option<String>,
}

impl PersistentVolumeObject {
    /// This volume as a client reads it.
    #[must_use]
    pub fn to_json(&self, name: &str) -> ::serde_json::Value {
        let mut metadata = self.metadata.clone();
        if let Some(provisioner) = self.provisioned_by.as_deref() {
            metadata.annotations.insert(
                PROVISIONED_BY_ANNOTATION.to_string(),
                provisioner.to_string(),
            );
        }
        let mut spec = ::serde_json::Map::new();
        spec.insert(
            "capacity".to_string(),
            ::serde_json::json!({ "storage": self.capacity }),
        );
        spec.insert(
            "accessModes".to_string(),
            ::serde_json::json!(self.access_modes),
        );
        spec.insert(
            "persistentVolumeReclaimPolicy".to_string(),
            ::serde_json::json!(self.reclaim_policy),
        );
        if let Some(class) = self.storage_class_name.as_deref() {
            spec.insert("storageClassName".to_string(), ::serde_json::json!(class));
        }
        spec.insert(
            "volumeMode".to_string(),
            ::serde_json::json!(self.volume_mode),
        );
        if let Some(source) = self.source.as_ref().and_then(::serde_json::Value::as_object) {
            for (member, value) in source {
                spec.insert(member.clone(), value.clone());
            }
        }
        if let Some(claim) = self.claim.as_ref() {
            spec.insert(
                "claimRef".to_string(),
                ::serde_json::json!({
                    "kind": PERSISTENT_VOLUME_CLAIM_KIND,
                    "apiVersion": CORE_API_VERSION,
                    "namespace": claim.namespace,
                    "name": claim.name,
                    "uid": claim.uid,
                }),
            );
        }
        ::serde_json::json!({
            "kind": PERSISTENT_VOLUME_KIND,
            "apiVersion": CORE_API_VERSION,
            "metadata": metadata.render(
                name,
                // A PersistentVolume belongs to no namespace.
                None,
                &self.uid,
                self.created_at,
                self.resource_version,
            ),
            "spec": ::serde_json::Value::Object(spec),
            "status": { "phase": self.phase },
        })
    }

    /// Whether this volume SATISFIES the claim `claim`: it is free, it belongs to the
    /// same storage class, it serves every access mode the claim asks for and it has
    /// at least the capacity the claim asked for — the rule the binding controller
    /// matches a claim against a volume by.
    #[must_use]
    fn satisfies(&self, claim: &PersistentVolumeClaimObject) -> bool {
        if self.claim.is_some() || self.phase != VOLUME_PHASE_AVAILABLE {
            return false;
        }
        if self.storage_class_name.as_deref() != claim.storage_class_name.as_deref() {
            return false;
        }
        if self.volume_mode != claim.volume_mode {
            return false;
        }
        if !claim
            .access_modes
            .iter()
            .all(|mode| self.access_modes.contains(mode))
        {
            return false;
        }
        match (
            Quantity::parse(&self.capacity),
            Quantity::parse(&claim.requested_storage),
        ) {
            (Some(provided), Some(requested)) => !requested.exceeds(&provided),
            _ => false,
        }
    }
}

impl ClusterObjects {
    /// `POST /api/v1/namespaces/{namespace}/persistentvolumeclaims`: store the claim
    /// the manifest names and answer it as the object that was stored — `Pending`,
    /// because a claim is satisfied by the binding controller rather than by the call
    /// that created it.
    pub fn create_persistent_volume_claim(
        &mut self,
        namespace: &str,
        manifest: &::serde_json::Value,
        now: SystemTime,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let name = manifest_name(manifest, PERSISTENT_VOLUME_CLAIM_KIND)?;
        let spec = manifest.get("spec");
        let access_modes = access_modes(PERSISTENT_VOLUME_CLAIM_KIND, &name, spec, true)?;
        let requested_storage = requested_storage(&name, spec)?;
        let storage_class_name = text_member(spec, "storageClassName");
        let requested_volume_name = text_member(spec, "volumeName");
        let volume_mode = volume_mode(PERSISTENT_VOLUME_CLAIM_KIND, &name, spec)?;
        let metadata =
            ObjectMetadata::from_manifest(PERSISTENT_VOLUME_CLAIM_KIND, &name, manifest)?;
        self.admit_into_quotas(
            namespace,
            PERSISTENT_VOLUME_CLAIMS_RESOURCE,
            None,
            &name,
            &super::kubernetes_resource_quotas::object_usage(
                PERSISTENT_VOLUME_CLAIMS_RESOURCE,
                "",
            ),
        )?;
        let resource_version = self.versions.next();
        let held =
            self.namespace_for_create(namespace, PERSISTENT_VOLUME_CLAIMS_RESOURCE, &name)?;
        if held.persistent_volume_claims.contains_key(&name) {
            return Err(ApiRefusal::already_exists(
                PERSISTENT_VOLUME_CLAIMS_RESOURCE,
                &name,
            ));
        }
        if held.persistent_volume_claims.len() >= MAX_CLAIMS_PER_NAMESPACE {
            return Err(ApiRefusal::too_many(
                PERSISTENT_VOLUME_CLAIMS_RESOURCE,
                MAX_CLAIMS_PER_NAMESPACE,
            ));
        }
        held.persistent_volume_claims.insert(
            name.clone(),
            PersistentVolumeClaimObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                metadata,
                access_modes,
                requested_storage,
                storage_class_name,
                volume_mode,
                requested_volume_name,
                phase: CLAIM_PHASE_PENDING.to_string(),
                volume_name: None,
                // Decided by the pass that settles what the cluster owes its claims:
                // a claim of a class that provisions immediately is owed its volume
                // from its own creation, and one of a class that waits for the first
                // consumer from the instant a pod asked for it
                // ([`Self::materialize_persistent_volumes`]).
                provisioning_due_at: None,
            },
        );
        self.persistent_volume_claim_json(namespace, &name)
    }

    /// `GET /api/v1/namespaces/{namespace}/persistentvolumeclaims/{name}`.
    pub fn persistent_volume_claim_json(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let claim = self
            .namespace(namespace)?
            .persistent_volume_claims
            .get(name)
            .ok_or_else(|| {
                ApiRefusal::not_found(PERSISTENT_VOLUME_CLAIMS_RESOURCE, name)
            })?;
        // The capacity a bound claim reports is the VOLUME's, read off the volume it
        // is bound to rather than copied onto the claim.
        let capacity = claim
            .volume_name
            .as_deref()
            .and_then(|volume| self.persistent_volumes.get(volume))
            .map(|volume| volume.capacity.as_str());
        Ok(claim.to_json(namespace, name, capacity))
    }

    /// `GET /api/v1/namespaces/{namespace}/persistentvolumeclaims`: one chunk of the
    /// namespace's claims ([`super::kubernetes_lists`]).
    pub fn persistent_volume_claim_list_json(
        &self,
        namespace: &str,
        request: &ListRequest,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let names: Vec<String> = self
            .namespace(namespace)?
            .persistent_volume_claims
            .keys()
            .cloned()
            .collect();
        Ok(listed(
            PERSISTENT_VOLUME_CLAIM_LIST_KIND,
            &names,
            request,
            |name| self.persistent_volume_claim_json(namespace, name).ok(),
        ))
    }

    /// `DELETE /api/v1/namespaces/{namespace}/persistentvolumeclaims/{name}`: give
    /// the claim up, answered with the `Status` a delete is answered with.
    ///
    /// The VOLUME it was bound to is not given up here: what becomes of it is its own
    /// `persistentVolumeReclaimPolicy`, applied by the pass that settles what the
    /// cluster owes ([`Self::materialize_persistent_volumes`]) — a `Delete` volume is
    /// reclaimed with the storage behind it, and a `Retain` one is `Released` and
    /// stays for the administrator.
    pub fn delete_persistent_volume_claim(
        &mut self,
        namespace: &str,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let held = self
            .namespaces
            .get_mut(namespace)
            .ok_or_else(|| ApiRefusal::not_found("namespaces", namespace))?;
        held.persistent_volume_claims
            .remove(name)
            .ok_or_else(|| ApiRefusal::not_found(PERSISTENT_VOLUME_CLAIMS_RESOURCE, name))?;
        Ok(deleted_status_json(
            PERSISTENT_VOLUME_CLAIMS_RESOURCE,
            name,
            None,
        ))
    }

    /// `POST /api/v1/persistentvolumes`: store the volume the manifest names — the
    /// one an administrator provisioned itself, which the binding controller then
    /// binds a claim to like any other free volume.
    pub fn create_persistent_volume(
        &mut self,
        manifest: &::serde_json::Value,
        now: SystemTime,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let name = manifest_name(manifest, PERSISTENT_VOLUME_KIND)?;
        let spec = manifest.get("spec");
        let capacity = spec
            .and_then(|spec| spec.get("capacity"))
            .and_then(|capacity| capacity.get("storage"))
            .and_then(::serde_json::Value::as_str)
            .filter(|storage| Quantity::parse(storage).is_some())
            .ok_or_else(|| {
                ApiRefusal::invalid(format!(
                    "PersistentVolume \"{name}\" is invalid: spec.capacity[storage]: Required \
                     value"
                ))
            })?
            .to_string();
        let access_modes = access_modes(PERSISTENT_VOLUME_KIND, &name, spec, true)?;
        let reclaim_policy = reclaim_policy(&name, spec)?;
        let volume_mode = volume_mode(PERSISTENT_VOLUME_KIND, &name, spec)?;
        let storage_class_name = text_member(spec, "storageClassName");
        let source = spec.and_then(volume_source);
        let metadata = ObjectMetadata::from_manifest(PERSISTENT_VOLUME_KIND, &name, manifest)?;
        if self.persistent_volumes.contains_key(&name) {
            return Err(ApiRefusal::already_exists(
                PERSISTENT_VOLUMES_RESOURCE,
                &name,
            ));
        }
        if self.persistent_volumes.len() >= MAX_PERSISTENT_VOLUMES_PER_CLUSTER {
            return Err(ApiRefusal::too_many(
                PERSISTENT_VOLUMES_RESOURCE,
                MAX_PERSISTENT_VOLUMES_PER_CLUSTER,
            ));
        }
        let resource_version = self.versions.next();
        self.persistent_volumes.insert(
            name.clone(),
            PersistentVolumeObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                metadata,
                capacity,
                access_modes,
                reclaim_policy,
                storage_class_name,
                volume_mode,
                source,
                claim: None,
                phase: VOLUME_PHASE_AVAILABLE.to_string(),
                // Nothing provisioned this volume: a client created it.
                provisioned_by: None,
                files: BTreeMap::new(),
                attached_to: None,
            },
        );
        self.persistent_volume_json(&name)
    }

    /// `GET /api/v1/persistentvolumes/{name}`.
    pub fn persistent_volume_json(
        &self,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        self.persistent_volumes
            .get(name)
            .map(|volume| volume.to_json(name))
            .ok_or_else(|| ApiRefusal::not_found(PERSISTENT_VOLUMES_RESOURCE, name))
    }

    /// `GET /api/v1/persistentvolumes`: one chunk of the cluster's volumes.
    #[must_use]
    pub fn persistent_volume_list_json(&self, request: &ListRequest) -> ::serde_json::Value {
        let names: Vec<String> = self.persistent_volumes.keys().cloned().collect();
        listed(PERSISTENT_VOLUME_LIST_KIND, &names, request, |name| {
            self.persistent_volume_json(name).ok()
        })
    }

    /// `DELETE /api/v1/persistentvolumes/{name}`: give the volume up.
    ///
    /// The storage BEHIND it goes with it: the handle it carries names a volume of the
    /// component that owns that storage, which is released by the pass that reclaims
    /// them ([`super::kubernetes_volume_provisioning`]).
    pub fn delete_persistent_volume(
        &mut self,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let volume = self
            .persistent_volumes
            .remove(name)
            .ok_or_else(|| ApiRefusal::not_found(PERSISTENT_VOLUMES_RESOURCE, name))?;
        self.released_volume_handles.extend(volume_handle(&volume));
        Ok(deleted_status_json(PERSISTENT_VOLUMES_RESOURCE, name, None))
    }

    /// Where each persistent volume of this cluster is MOUNTED, for every volume whose
    /// storage is not attached there yet: the handle of that storage and the node of the
    /// pod that mounts its claim — `None` for a volume no pod of the cluster mounts.
    ///
    /// What the driver ATTACHES the storage to, and what it detaches it from
    /// ([`super::kubernetes_volume_provisioning`]): a volume a workload mounts is attached
    /// to the node that workload runs on, which is what makes it the node's block device,
    /// and one nothing mounts holds no attachment. A pod the cluster has placed on no node
    /// has nowhere to attach it, which is the same answer as no pod at all.
    ///
    /// A volume already attached where it is mounted is NOT among them: the attachment it
    /// holds is the one it should hold, so nothing is owed for it and the steady state
    /// asks the component that owns the storage for nothing.
    #[must_use]
    pub fn volumes_awaiting_attachment(&self) -> Vec<(String, Option<String>)> {
        self.persistent_volumes
            .values()
            .filter_map(|volume| {
                let handle = volume_handle(volume)?;
                let node = volume.claim.as_ref().and_then(|claim| {
                    self.namespaces
                        .get(&claim.namespace)?
                        .pods
                        .values()
                        .filter(|pod| mounts_claim(&pod.spec, &claim.name))
                        .find_map(|pod| pod.node_name.clone())
                });
                (node != volume.attached_to).then_some((handle, node))
            })
            .collect()
    }

    /// Record where the driver has attached the storage behind each volume, once the
    /// component that owns that storage holds the attachment
    /// ([`super::kubernetes_volume_provisioning`]).
    pub fn record_volume_attachments(&mut self, attached: Vec<(String, Option<String>)>) {
        for (handle, node) in attached {
            for volume in self.persistent_volumes.values_mut() {
                if volume_handle(volume).as_deref() == Some(handle.as_str()) {
                    volume.attached_to = node.clone();
                }
            }
        }
    }

    /// Materialise what the cluster's BINDING and PROVISIONING controllers owe its
    /// claims and volumes at `now`.
    ///
    /// Four things, each of them owed whether or not anybody called, so running this
    /// on a read changes nothing a later caller would not have seen:
    ///
    /// * a claim that names no provisioning instant yet is given the one its class's
    ///   `volumeBindingMode` decides — its own creation for a class that provisions
    ///   immediately, and the creation of the first pod that asks for it for a class
    ///   that waits for one;
    /// * a `Pending` claim that a FREE volume satisfies is bound to it
    ///   ([`PersistentVolumeObject::satisfies`]), which is also how a claim naming a
    ///   volume by name is bound;
    /// * a volume whose claim is gone is `Released`, and one whose policy is `Delete`
    ///   is reclaimed — given up together with the storage behind it;
    /// * the capacity and the phase a bound claim reports follow the volume it is
    ///   bound to.
    ///
    /// What it does NOT do is provision: creating the volume behind a claim is work in
    /// the component that owns that storage, which no call of this service may hold a
    /// store across ([`super::kubernetes_volume_provisioning`]).
    pub fn materialize_persistent_volumes(&mut self) {
        // What each claim's class decides, read before the claims are borrowed to
        // write it: a class is one object of the cluster and a claim names it.
        let mut owed: Vec<(String, String, SystemTime)> = Vec::new();
        let mut provisioners: Vec<(String, String, String)> = Vec::new();
        for (namespace, held) in &self.namespaces {
            for (name, claim) in &held.persistent_volume_claims {
                if claim.volume_name.is_some() || claim.provisioning_due_at.is_some() {
                    continue;
                }
                let Some((_, class)) =
                    self.storage_class_for(claim.storage_class_name.as_deref())
                else {
                    continue;
                };
                provisioners.push((
                    namespace.clone(),
                    name.clone(),
                    class.provisioner.clone(),
                ));
                // The instant the work that provisions this claim's volume STARTED:
                // the claim's own creation where the class provisions immediately,
                // and the creation of the first pod that asks for the claim where it
                // waits for one. Both are stored instants, so the due instant does
                // not depend on which call noticed it.
                let started_at = if class.volume_binding_mode
                    == VOLUME_BINDING_WAIT_FOR_FIRST_CONSUMER
                {
                    match first_consumer_of(held.pods.values(), name) {
                        Some(created_at) => created_at,
                        None => continue,
                    }
                } else {
                    claim.created_at
                };
                let Some(due) = started_at.checked_add(CLAIM_PROVISIONING_DELAY) else {
                    continue;
                };
                owed.push((namespace.clone(), name.clone(), due));
            }
        }
        for (namespace, name, provisioner) in provisioners {
            if let Some(claim) = self
                .namespaces
                .get_mut(&namespace)
                .and_then(|held| held.persistent_volume_claims.get_mut(&name))
            {
                // The provisioning controller records WHICH provisioner has taken the
                // claim on, which is what a client reads to see that something is
                // working on it.
                for annotation in [
                    STORAGE_PROVISIONER_ANNOTATION,
                    BETA_STORAGE_PROVISIONER_ANNOTATION,
                ] {
                    claim
                        .metadata
                        .annotations
                        .insert(annotation.to_string(), provisioner.clone());
                }
            }
        }
        for (namespace, name, due) in owed {
            if let Some(claim) = self
                .namespaces
                .get_mut(&namespace)
                .and_then(|held| held.persistent_volume_claims.get_mut(&name))
            {
                claim.provisioning_due_at = Some(due);
            }
        }
        self.bind_satisfied_claims();
        self.reclaim_released_volumes();
    }

    /// Bind every `Pending` claim a free volume satisfies, and make the two name each
    /// other — the write the binding controller makes.
    fn bind_satisfied_claims(&mut self) {
        let mut bound: Vec<(String, String, String)> = Vec::new();
        for (namespace, held) in &self.namespaces {
            for (name, claim) in &held.persistent_volume_claims {
                if claim.volume_name.is_some() {
                    continue;
                }
                // A claim that names a volume BY NAME is bound to that volume and to
                // no other, which is what a client that provisioned the volume itself
                // asked for.
                let matched = match claim.requested_volume_name.as_deref() {
                    Some(named) => self
                        .persistent_volumes
                        .get_key_value(named)
                        .filter(|(_, volume)| volume.satisfies(claim))
                        .map(|(volume_name, _)| volume_name.clone()),
                    None => self
                        .persistent_volumes
                        .iter()
                        .find(|(_, volume)| volume.satisfies(claim))
                        .map(|(volume_name, _)| volume_name.clone()),
                };
                if let Some(volume_name) = matched {
                    bound.push((namespace.clone(), name.clone(), volume_name));
                }
            }
        }
        for (namespace, name, volume_name) in bound {
            // The volume may already have been taken by another claim of this same
            // pass: a bind is exclusive, so only the first claim gets it.
            if !self
                .persistent_volumes
                .get(&volume_name)
                .is_some_and(|volume| volume.claim.is_none())
            {
                continue;
            }
            let reference = {
                let Some(claim) = self
                    .namespaces
                    .get_mut(&namespace)
                    .and_then(|held| held.persistent_volume_claims.get_mut(&name))
                else {
                    continue;
                };
                claim.volume_name = Some(volume_name.clone());
                claim.phase = CLAIM_PHASE_BOUND.to_string();
                claim.provisioning_due_at = None;
                for annotation in [BIND_COMPLETED_ANNOTATION, BOUND_BY_CONTROLLER_ANNOTATION] {
                    claim.metadata.annotations.insert(
                        annotation.to_string(),
                        CONTROLLER_ANNOTATION_VALUE.to_string(),
                    );
                }
                ClaimReference {
                    namespace: namespace.clone(),
                    name: name.clone(),
                    uid: claim.uid.clone(),
                }
            };
            let version = self.versions.next();
            if let Some(volume) = self.persistent_volumes.get_mut(&volume_name) {
                volume.claim = Some(reference);
                volume.phase = VOLUME_PHASE_BOUND.to_string();
                volume.resource_version = version;
            }
            let version = self.versions.next();
            if let Some(claim) = self
                .namespaces
                .get_mut(&namespace)
                .and_then(|held| held.persistent_volume_claims.get_mut(&name))
            {
                claim.resource_version = version;
            }
        }
    }

    /// Apply the reclaim policy of every volume whose claim is GONE: a `Delete`
    /// volume is given up with the storage behind it, and every other policy leaves
    /// the volume `Released` for the administrator.
    fn reclaim_released_volumes(&mut self) {
        let claims: Vec<(String, String, String)> = self
            .namespaces
            .iter()
            .flat_map(|(namespace, held)| {
                held.persistent_volume_claims
                    .iter()
                    .map(move |(name, claim)| {
                        (namespace.clone(), name.clone(), claim.uid.clone())
                    })
            })
            .collect();
        let mut reclaimed: Vec<String> = Vec::new();
        let mut released: Vec<String> = Vec::new();
        for (name, volume) in &self.persistent_volumes {
            let Some(claim) = volume.claim.as_ref() else {
                continue;
            };
            if claims.iter().any(|(namespace, held, uid)| {
                *namespace == claim.namespace && *held == claim.name && *uid == claim.uid
            }) {
                continue;
            }
            if volume.reclaim_policy == RECLAIM_POLICY_DELETE {
                reclaimed.push(name.clone());
            } else if volume.phase != VOLUME_PHASE_RELEASED {
                released.push(name.clone());
            }
        }
        for name in reclaimed {
            if let Some(volume) = self.persistent_volumes.remove(&name) {
                // The storage behind it goes back to the component that owns it.
                self.released_volume_handles.extend(volume_handle(&volume));
            }
        }
        for name in released {
            let version = self.versions.next();
            if let Some(volume) = self.persistent_volumes.get_mut(&name) {
                volume.phase = VOLUME_PHASE_RELEASED.to_string();
                volume.resource_version = version;
            }
        }
    }

    /// The claims of `namespace` the clock owes a volume at `now` and the class each
    /// of them is to be provisioned by: what the pass that creates the storage reads
    /// ([`super::kubernetes_volume_provisioning`]).
    #[must_use]
    pub fn claims_awaiting_provisioning(
        &self,
        now: SystemTime,
    ) -> Vec<AwaitingProvisioning> {
        let mut awaiting = Vec::new();
        for (namespace, held) in &self.namespaces {
            for (name, claim) in &held.persistent_volume_claims {
                if claim.volume_name.is_some() {
                    continue;
                }
                // A claim that names a volume by name waits for THAT volume rather
                // than for a provisioner to create one.
                if claim.requested_volume_name.is_some() {
                    continue;
                }
                if !claim.provisioning_due_at.is_some_and(|due| now >= due) {
                    continue;
                }
                let Some((class_name, class)) =
                    self.storage_class_for(claim.storage_class_name.as_deref())
                else {
                    continue;
                };
                awaiting.push(AwaitingProvisioning {
                    namespace: namespace.clone(),
                    claim_name: name.clone(),
                    claim_uid: claim.uid.clone(),
                    storage_class_name: class_name.to_string(),
                    provisioner: class.provisioner.clone(),
                    parameters: class.parameters.clone(),
                    reclaim_policy: class.reclaim_policy.clone(),
                    requested_storage: claim.requested_storage.clone(),
                    access_modes: claim.access_modes.clone(),
                    volume_mode: claim.volume_mode.clone(),
                    // The node the pod that asked for this claim runs on, which is
                    // where the storage has to be created.
                    consumer_node: first_consumer_node(held.pods.values(), name),
                });
            }
        }
        awaiting
    }

    /// Record the volume a provisioner CREATED for a claim, and bind the two.
    ///
    /// `handle` is the id of the volume the component that owns that storage really
    /// created, which the object's `csi.volumeHandle` reports: the PersistentVolume is
    /// written only for storage that exists. Answers whether it was recorded — a claim
    /// that is gone, that is already bound, or that is no longer the claim this volume
    /// was created for takes none, and the storage is given back instead.
    pub fn record_provisioned_volume(
        &mut self,
        provisioned: &AwaitingProvisioning,
        volume: ProvisionedVolume,
    ) -> bool {
        let held = self.namespaces.get(&provisioned.namespace);
        let claim = held.and_then(|held| held.persistent_volume_claims.get(&provisioned.claim_name));
        let fits = claim.is_some_and(|claim| {
            claim.uid == provisioned.claim_uid && claim.volume_name.is_none()
        });
        if !fits || self.persistent_volumes.len() >= MAX_PERSISTENT_VOLUMES_PER_CLUSTER {
            self.released_volume_handles.push(volume.handle);
            return false;
        }
        // The name the provisioner gives a volume it created for a claim.
        let name = format!(
            "{PROVISIONED_VOLUME_NAME_PREFIX}{}",
            provisioned.claim_uid
        );
        let resource_version = self.versions.next();
        self.persistent_volumes.insert(
            name,
            PersistentVolumeObject {
                uid: new_object_uid(),
                created_at: volume.created_at,
                resource_version,
                metadata: ObjectMetadata::default(),
                capacity: volume.capacity,
                access_modes: provisioned.access_modes.clone(),
                reclaim_policy: provisioned.reclaim_policy.clone(),
                storage_class_name: Some(provisioned.storage_class_name.clone()),
                volume_mode: provisioned.volume_mode.clone(),
                source: Some(::serde_json::json!({
                    "csi": {
                        "driver": provisioned.provisioner,
                        "volumeHandle": volume.handle,
                        "fsType": volume.file_system,
                        "volumeAttributes": volume.attributes,
                    }
                })),
                claim: None,
                phase: VOLUME_PHASE_AVAILABLE.to_string(),
                provisioned_by: Some(provisioned.provisioner.clone()),
                files: BTreeMap::new(),
                // Freshly created storage is attached to nothing: the driver attaches it
                // to the node of the pod that mounts it, once there is one.
                attached_to: None,
            },
        );
        // The volume is free for exactly as long as this call takes: the binding
        // controller binds it to the claim it was created for straight away, which is
        // what a dynamically provisioned volume is.
        self.bind_satisfied_claims();
        true
    }

    /// The volumes one pod MOUNTS, in the order its containers declare them, and
    /// `None` for a pod whose claims are not all bound yet — such a pod has no storage
    /// to mount, so its containers are not started.
    ///
    /// A pod that mounts no claim at all mounts nothing, which is the empty list: it
    /// is started like any other pod.
    #[must_use]
    pub fn pod_claim_mounts(
        &self,
        namespace: &str,
        spec: &::serde_json::Value,
    ) -> Option<Vec<ClaimMount>> {
        let held = self.namespaces.get(namespace)?;
        // Which of the pod's volumes is a claim, and which volume each claim is bound
        // to: a volume of the pod that is not a claim is none of this module's
        // business.
        let mut volumes: BTreeMap<String, String> = BTreeMap::new();
        for declared in spec
            .get("volumes")
            .and_then(::serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let (Some(name), Some(claim_name)) = (
                declared.get("name").and_then(::serde_json::Value::as_str),
                declared
                    .get("persistentVolumeClaim")
                    .and_then(|source| source.get("claimName"))
                    .and_then(::serde_json::Value::as_str),
            ) else {
                continue;
            };
            let bound = held
                .persistent_volume_claims
                .get(claim_name)
                .and_then(|claim| claim.volume_name.clone());
            // A claim the cluster has not bound yet: the pod waits for its storage.
            let bound = bound.filter(|volume| self.persistent_volumes.contains_key(volume))?;
            volumes.insert(name.to_string(), bound);
        }
        let mut mounts = Vec::new();
        for container in spec
            .get("containers")
            .and_then(::serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let container_name = container
                .get("name")
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default();
            for mount in container
                .get("volumeMounts")
                .and_then(::serde_json::Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                let (Some(name), Some(path)) = (
                    mount.get("name").and_then(::serde_json::Value::as_str),
                    mount
                        .get("mountPath")
                        .and_then(::serde_json::Value::as_str)
                        .filter(|path| path.starts_with('/')),
                ) else {
                    continue;
                };
                let Some(volume_name) = volumes.get(name) else {
                    continue;
                };
                let Some(volume) = self.persistent_volumes.get(volume_name) else {
                    continue;
                };
                mounts.push(ClaimMount {
                    container: container_name.to_string(),
                    volume_name: volume_name.clone(),
                    mount_path: path.trim_end_matches('/').to_string(),
                    read_only: mount
                        .get("readOnly")
                        .and_then(::serde_json::Value::as_bool)
                        .unwrap_or(false),
                    files: volume.files.clone(),
                });
            }
        }
        Some(mounts)
    }

    /// Store what a container's program WROTE on the volumes it mounted.
    ///
    /// The files are the volume's own, so they are written onto the volume rather than
    /// onto the pod: the next pod that mounts the same claim reads them. Bounded by
    /// [`MAX_FILES_PER_VOLUME`] and [`MAX_VOLUME_FILE_BYTES`] per volume — what is
    /// past either ceiling is not kept, the way a filesystem with no room keeps
    /// nothing more.
    pub fn store_volume_writes(&mut self, written: Vec<WrittenVolume>) {
        for WrittenVolume { volume_name, files } in written {
            let version = self.versions.next();
            let Some(volume) = self.persistent_volumes.get_mut(&volume_name) else {
                continue;
            };
            let mut kept: BTreeMap<String, String> = BTreeMap::new();
            let mut bytes = 0usize;
            for (path, contents) in files {
                if kept.len() >= MAX_FILES_PER_VOLUME {
                    break;
                }
                let size = path.len().saturating_add(contents.len());
                if bytes.saturating_add(size) > MAX_VOLUME_FILE_BYTES {
                    continue;
                }
                bytes = bytes.saturating_add(size);
                kept.insert(path, contents);
            }
            if kept == volume.files {
                continue;
            }
            volume.files = kept;
            volume.resource_version = version;
        }
    }
}

/// One claim the clock owes a volume: which claim, and what the class it names says
/// the volume is to be.
#[derive(Debug, Clone)]
pub struct AwaitingProvisioning {
    pub namespace: String,
    pub claim_name: String,
    /// The claim's own uid, so the volume is recorded against the very claim it was
    /// created for and not against a later claim of the same name — and so the name
    /// the provisioner gives the volume is this claim's.
    pub claim_uid: String,
    pub storage_class_name: String,
    /// The provisioner the class names: WHAT is to create the volume.
    pub provisioner: String,
    /// The parameters the class hands that provisioner.
    pub parameters: BTreeMap<String, String>,
    pub reclaim_policy: String,
    /// The storage the claim asked for, as the manifest wrote it.
    pub requested_storage: String,
    pub access_modes: Vec<String>,
    pub volume_mode: String,
    /// The node the pod that asked for this claim is running on, and `None` for a
    /// claim no pod has asked for yet — the volume has to be created where the
    /// workload that mounts it runs.
    pub consumer_node: Option<String>,
}

/// The volume a provisioner CREATED for one claim, as the component that owns that
/// storage answered: the id it minted for it, and what the volume provides.
#[derive(Debug, Clone)]
pub struct ProvisionedVolume {
    /// The id of the volume that component created, which the object's
    /// `csi.volumeHandle` reports.
    pub handle: String,
    /// The capacity it really provides, which may be more than the claim asked for
    /// where the storage is sized in whole units.
    pub capacity: String,
    /// The filesystem the driver formats the volume with, which the object's
    /// `csi.fsType` reports.
    pub file_system: String,
    /// The attributes the driver records on the volume, which the object's
    /// `csi.volumeAttributes` reports.
    pub attributes: BTreeMap<String, String>,
    /// The instant the volume was created, which the object reports as its own
    /// creation instant.
    pub created_at: SystemTime,
}

/// One volume one container MOUNTS: where it is mounted, and what it holds.
#[derive(Debug, Clone)]
pub struct ClaimMount {
    /// The container that mounts it, so one pod's containers mount what each of them
    /// declared.
    pub container: String,
    /// The PersistentVolume behind the claim, which is where the files live.
    pub volume_name: String,
    /// The directory it is mounted at inside the container.
    pub mount_path: String,
    /// Whether the container mounts it READ-ONLY, in which case what the program
    /// writes under the mount is not kept on the volume.
    pub read_only: bool,
    /// The files the volume holds, by their path under the mount point.
    pub files: BTreeMap<String, String>,
}

/// What one container's program left on ONE volume it mounted.
#[derive(Debug, Clone)]
pub struct WrittenVolume {
    pub volume_name: String,
    /// The files under the mount point, by their path under it.
    pub files: BTreeMap<String, String>,
}

/// The `csi.volumeHandle` of `volume`, and `None` for a volume whose source carries
/// none — the id of the storage behind it, which is what a reclaim gives back.
#[must_use]
fn volume_handle(volume: &PersistentVolumeObject) -> Option<String> {
    volume
        .source
        .as_ref()
        .and_then(|source| source.get("csi"))
        .and_then(|csi| csi.get("volumeHandle"))
        .and_then(::serde_json::Value::as_str)
        .map(str::to_string)
}

/// The creation instant of the FIRST pod that asks for the claim `claim_name`, and
/// `None` for a claim no pod of the namespace mounts — which is what a class that
/// waits for the first consumer waits for.
#[must_use]
fn first_consumer_of<'pods>(
    pods: impl Iterator<Item = &'pods PodObject>,
    claim_name: &str,
) -> Option<SystemTime> {
    pods.filter(|pod| mounts_claim(&pod.spec, claim_name))
        .map(|pod| pod.created_at)
        .min()
}

/// The node the first pod that asks for the claim runs on, and `None` while no pod
/// that asks for it has been placed.
#[must_use]
fn first_consumer_node<'pods>(
    pods: impl Iterator<Item = &'pods PodObject>,
    claim_name: &str,
) -> Option<String> {
    pods.filter(|pod| mounts_claim(&pod.spec, claim_name))
        .find_map(|pod| pod.node_name.clone())
}

/// Whether the pod spec `spec` declares a volume filled from the claim `claim_name`.
#[must_use]
fn mounts_claim(spec: &::serde_json::Value, claim_name: &str) -> bool {
    spec.get("volumes")
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .any(|declared| {
            declared
                .get("persistentVolumeClaim")
                .and_then(|source| source.get("claimName"))
                .and_then(::serde_json::Value::as_str)
                == Some(claim_name)
        })
}

/// The `spec.accessModes` a manifest names, held to [`ACCESS_MODES`].
///
/// "At least 1 access mode is required": a claim or a volume that names none says
/// nothing about how it may be mounted, so the manifest is refused rather than stored.
fn access_modes(
    kind: &str,
    name: &str,
    spec: Option<&::serde_json::Value>,
    required: bool,
) -> Result<Vec<String>, ApiRefusal> {
    let declared = spec
        .and_then(|spec| spec.get("accessModes"))
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if declared.is_empty() {
        if required {
            return Err(ApiRefusal::invalid(format!(
                "{kind} \"{name}\" is invalid: spec.accessModes: Required value: at least 1 \
                 access mode is required"
            )));
        }
        return Ok(Vec::new());
    }
    let mut modes = Vec::new();
    for (index, entry) in declared.iter().enumerate() {
        let named = entry.as_str().unwrap_or_default();
        let Some(mode) = ACCESS_MODES.into_iter().find(|mode| *mode == named) else {
            let supported = ACCESS_MODES
                .map(|mode| format!("\"{mode}\""))
                .join(", ");
            return Err(ApiRefusal::invalid(format!(
                "{kind} \"{name}\" is invalid: spec.accessModes[{index}]: Unsupported value: \
                 \"{named}\": supported values: {supported}"
            )));
        };
        if !modes.iter().any(|held| held == mode) {
            modes.push(mode.to_string());
        }
    }
    Ok(modes)
}

/// The `spec.resources.requests.storage` a claim asks for, which the API requires of
/// one: a claim that asks for no amount of storage is refused rather than stored.
fn requested_storage(
    name: &str,
    spec: Option<&::serde_json::Value>,
) -> Result<String, ApiRefusal> {
    let requested = spec
        .and_then(|spec| spec.get("resources"))
        .and_then(|resources| resources.get("requests"))
        .and_then(|requests| requests.get("storage"));
    let text = match requested {
        Some(::serde_json::Value::String(text)) => text.clone(),
        Some(::serde_json::Value::Number(number)) => number.to_string(),
        _ => {
            return Err(ApiRefusal::invalid(format!(
                "PersistentVolumeClaim \"{name}\" is invalid: spec.resources[storage]: Required \
                 value"
            )))
        }
    };
    // The amount is a Kubernetes quantity ([`Quantity`], the one reading of that
    // grammar in this service): text that is no quantity asks for no amount of
    // storage.
    if Quantity::parse(&text).is_none_or(|requested| requested.is_zero()) {
        return Err(invalid_member(
            PERSISTENT_VOLUME_CLAIM_KIND,
            name,
            "spec.resources[storage]",
            "must be a positive quantity",
        ));
    }
    Ok(text)
}

/// The `spec.volumeMode` a manifest names, or the default "Filesystem … is implied
/// when not included".
fn volume_mode(
    kind: &str,
    name: &str,
    spec: Option<&::serde_json::Value>,
) -> Result<String, ApiRefusal> {
    let Some(named) = spec
        .and_then(|spec| spec.get("volumeMode"))
        .and_then(::serde_json::Value::as_str)
        .filter(|mode| !mode.is_empty())
    else {
        return Ok(VOLUME_MODE_FILESYSTEM.to_string());
    };
    VOLUME_MODES
        .into_iter()
        .find(|mode| *mode == named)
        .map(str::to_string)
        .ok_or_else(|| {
            let supported = VOLUME_MODES.map(|mode| format!("\"{mode}\"")).join(", ");
            ApiRefusal::invalid(format!(
                "{kind} \"{name}\" is invalid: spec.volumeMode: Unsupported value: \"{named}\": \
                 supported values: {supported}"
            ))
        })
}

/// The `spec.persistentVolumeReclaimPolicy` a volume's manifest names, or the default
/// the API applies to a volume that names none ("Retain" for a volume a client
/// created, which is what keeps an administrator's volume from being deleted with the
/// claim that used it).
fn reclaim_policy(
    name: &str,
    spec: Option<&::serde_json::Value>,
) -> Result<String, ApiRefusal> {
    let Some(named) = spec
        .and_then(|spec| spec.get("persistentVolumeReclaimPolicy"))
        .and_then(::serde_json::Value::as_str)
        .filter(|policy| !policy.is_empty())
    else {
        return Ok(super::kubernetes_storage_classes::RECLAIM_POLICY_RETAIN.to_string());
    };
    super::kubernetes_storage_classes::RECLAIM_POLICIES
        .into_iter()
        .find(|policy| *policy == named)
        .map(str::to_string)
        .ok_or_else(|| {
            let supported = super::kubernetes_storage_classes::RECLAIM_POLICIES
                .map(|policy| format!("\"{policy}\""))
                .join(", ");
            ApiRefusal::invalid(format!(
                "PersistentVolume \"{name}\" is invalid: spec.persistentVolumeReclaimPolicy: \
                 Unsupported value: \"{named}\": supported values: {supported}"
            ))
        })
}

/// The SOURCE member a volume's spec declares, as the one-member document the object
/// reports it back as, and `None` for a spec that declares none.
///
/// A volume is backed by exactly one kind of storage, and which members name one is
/// the API's own list of volume sources; the member is echoed back as the client wrote
/// it, because what it means is the driver's.
#[must_use]
fn volume_source(spec: &::serde_json::Value) -> Option<::serde_json::Value> {
    /// The volume-source members this server reports back on a PersistentVolume a
    /// client created: the CSI source every current driver uses, and the two
    /// node-local sources a cluster administrator writes by hand.
    const SOURCES: [&str; 3] = ["csi", "hostPath", "local"];
    for member in SOURCES {
        if let Some(source) = spec.get(member).filter(|source| source.is_object()) {
            return Some(::serde_json::json!({ member: source }));
        }
    }
    None
}

/// The non-empty text `member` of a spec holds, and `None` for a member that is
/// absent, empty or not a string.
#[must_use]
fn text_member(spec: Option<&::serde_json::Value>, member: &str) -> Option<String> {
    spec.and_then(|spec| spec.get(member))
        .and_then(::serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

