// SPDX-License-Identifier: CC0-1.0

//! The `storage.k8s.io/v1` STORAGE CLASSES of one cluster: the classes of storage a
//! claim asks for, and the provisioner each of them names.
//!
//! # The rule this module implements
//!
//! A StorageClass "describes the parameters for a class of storage for which
//! PersistentVolumes can be dynamically provisioned", and it is the entry point of
//! every dynamic-provisioning flow: a PersistentVolumeClaim names a class, and the
//! provisioner that class names is what creates the volume behind the claim
//! ([`super::kubernetes_persistent_volumes`]). So a cluster's API server has to serve
//! the group the resource lives in — every Kubernetes version Amazon EKS supports
//! serves `storage.k8s.io/v1` — and serve it in the DISCOVERY documents as well as on
//! the collection, because a client resolves the kind it was asked for against the
//! group's `APIResourceList` before it addresses anything.
//!
//! `provisioner` is the one member the API requires: it "indicates the type of the
//! provisioner", so a manifest that names none describes no class of storage at all
//! and is refused rather than stored. The members the API server DECIDES are the two
//! it defaults: `reclaimPolicy` — "dynamically provisioned PersistentVolumes of this
//! storage class are created with this reclaimPolicy ... Defaults to Delete" — and
//! `volumeBindingMode`, which "indicates how PersistentVolumeClaims should be
//! provisioned and bound ... When unset, VolumeBindingImmediate is used". Both are
//! written onto the record, so a client reads back the class its claim will be bound
//! under rather than the manifest's own silence.
//!
//! A class is IMMUTABLE once created: "parameters are immutable", and so are the
//! provisioner and the two policies, which is why this server serves the create, the
//! reads and the delete of a class and no update of one.
//!
//! # What is stored, and what is computed
//!
//! Everything a read reports is what the create stored: the provisioner, the
//! parameters, the two policies, the mount options and the metadata the manifest
//! carried, beside the identity the server minted (the uid, the creation instant and
//! the revision of the write). Nothing is recomputed per request, and the objects live
//! inside the cluster's own plane ([`super::kubernetes_objects::ClusterObjects`]), so
//! deleting the cluster takes them with it and two clusters never share a class.

use super::kubernetes_lists::{listed, ListRequest};
use super::kubernetes_metadata::{invalid_member, string_value_map, ObjectMetadata};
use super::kubernetes_objects::{
    deleted_status_json, manifest_name, new_object_uid, ApiRefusal, ClusterObjects,
};
use super::*;

/// The API group the storage resources live in.
pub const STORAGE_API_GROUP: &str = "storage.k8s.io";

/// The version of that group this API server serves, which is the one every
/// Kubernetes version Amazon EKS supports serves.
pub const STORAGE_GROUP_VERSION: &str = "v1";

/// `<group>/<version>`, the `apiVersion` every object of the group carries.
pub const STORAGE_API_VERSION: &str = "storage.k8s.io/v1";

/// The `apiVersion` a discovery document itself carries, which is the core one
/// whatever group it describes.
const STORAGE_DOCUMENT_API_VERSION: &str = "v1";

/// The resource a StorageClass is addressed and refused by, the kind it reports, and
/// the names discovery reports it under.
pub const STORAGE_CLASSES_RESOURCE: &str = "storageclasses";
pub const STORAGE_CLASS_KIND: &str = "StorageClass";
const STORAGE_CLASS_LIST_KIND: &str = "StorageClassList";
const STORAGE_CLASS_SINGULAR: &str = "storageclass";
/// The short name `kubectl get sc` addresses the resource by.
const STORAGE_CLASS_SHORT_NAME: &str = "sc";

/// The `reclaimPolicy` values a StorageClass may name: the two
/// `PersistentVolumeReclaimPolicy` values a dynamically provisioned volume is created
/// with — "Delete" gives the underlying volume up with the claim and "Retain" keeps
/// it — beside the deprecated "Recycle" the API's own validation still accepts.
pub const RECLAIM_POLICY_DELETE: &str = "Delete";
/// See [`RECLAIM_POLICY_DELETE`].
pub const RECLAIM_POLICY_RETAIN: &str = "Retain";
/// See [`RECLAIM_POLICY_DELETE`].
pub const RECLAIM_POLICY_RECYCLE: &str = "Recycle";
/// The three of them, in the order the API server's own validation lists them.
pub const RECLAIM_POLICIES: [&str; 3] = [
    RECLAIM_POLICY_DELETE,
    RECLAIM_POLICY_RETAIN,
    RECLAIM_POLICY_RECYCLE,
];

/// The `volumeBindingMode` values a StorageClass may name: "Immediate indicates that
/// PersistentVolumeClaims should be immediately provisioned and bound" and
/// "WaitForFirstConsumer ... will delay the binding and provisioning of a
/// PersistentVolume until a Pod using the PersistentVolumeClaim is created".
pub const VOLUME_BINDING_IMMEDIATE: &str = "Immediate";
/// See [`VOLUME_BINDING_IMMEDIATE`].
pub const VOLUME_BINDING_WAIT_FOR_FIRST_CONSUMER: &str = "WaitForFirstConsumer";
/// The two of them, in the order the API's own enumeration lists them.
pub const VOLUME_BINDING_MODES: [&str; 2] = [
    VOLUME_BINDING_IMMEDIATE,
    VOLUME_BINDING_WAIT_FOR_FIRST_CONSUMER,
];

/// The annotation a client marks the cluster's DEFAULT class with:
/// "storageclass.kubernetes.io/is-default-class" — the class a claim that names none
/// is provisioned by.
pub const DEFAULT_CLASS_ANNOTATION: &str = "storageclass.kubernetes.io/is-default-class";

/// How many storage classes one cluster holds.
///
/// CHOSEN, not published: the Kubernetes API puts no limit on how many classes a
/// cluster holds, and a caller can create them without end, so the store needs a
/// bound of its own. It is the bound this plane already puts on the other objects a
/// client creates in bulk, far above the handful a cluster of this emulator is driven
/// with.
pub const MAX_STORAGE_CLASSES_PER_CLUSTER: usize = 64;

/// How many entries one class's `parameters` map holds: "parameters holds the
/// parameters for the provisioner that should create volumes of this storage class",
/// and apimachinery refuses a class with more than 512 of them.
pub const MAX_STORAGE_CLASS_PARAMETERS: usize = 512;

/// One StorageClass as this cluster's API server holds it.
#[derive(Debug)]
pub struct StorageClassObject {
    pub uid: String,
    pub created_at: SystemTime,
    /// The revision the write that stored this class was stamped with.
    pub resource_version: u64,
    /// The labels and annotations the manifest carried — among them the one that
    /// marks the cluster's default class ([`DEFAULT_CLASS_ANNOTATION`]).
    pub metadata: ObjectMetadata,
    /// `provisioner`: "indicates the type of the provisioner", which is what creates
    /// the volume behind a claim of this class.
    pub provisioner: String,
    /// `parameters`: what that provisioner is to create volumes of this class with.
    pub parameters: BTreeMap<String, String>,
    /// `reclaimPolicy`, as the create defaulted it.
    pub reclaim_policy: String,
    /// `volumeBindingMode`, as the create defaulted it.
    pub volume_binding_mode: String,
    /// `allowVolumeExpansion`: "shows whether the storage class allow volume
    /// expand"; left out of the answer for a class whose manifest named it not at
    /// all, which is how the API server reports one.
    pub allow_volume_expansion: Option<bool>,
    /// `mountOptions`: "controls the mountOptions for dynamically provisioned
    /// PersistentVolumes of this storage class".
    pub mount_options: Vec<String>,
}

impl StorageClassObject {
    /// Whether this is the class a claim that names none is provisioned by: the one
    /// the default-class annotation marks, whose value is read the way Kubernetes
    /// reads that annotation — the string `"true"`.
    #[must_use]
    pub fn is_default_class(&self) -> bool {
        self.metadata
            .annotations
            .get(DEFAULT_CLASS_ANNOTATION)
            .is_some_and(|value| value == "true")
    }

    /// This class as a client reads it: the members the create stored, under the
    /// metadata the server minted for it.
    ///
    /// A member the manifest named nothing for is LEFT OUT rather than reported
    /// empty, which is how the API server reports a class carrying none — the two
    /// members the server defaults are always there, because the create decided them.
    #[must_use]
    pub fn to_json(&self, name: &str) -> ::serde_json::Value {
        let mut document = ::serde_json::Map::new();
        document.insert("kind".to_string(), ::serde_json::json!(STORAGE_CLASS_KIND));
        document.insert(
            "apiVersion".to_string(),
            ::serde_json::json!(STORAGE_API_VERSION),
        );
        document.insert(
            "metadata".to_string(),
            self.metadata.render(
                name,
                // A StorageClass belongs to no namespace.
                None,
                &self.uid,
                self.created_at,
                self.resource_version,
            ),
        );
        document.insert(
            "provisioner".to_string(),
            ::serde_json::json!(self.provisioner),
        );
        if !self.parameters.is_empty() {
            document.insert("parameters".to_string(), ::serde_json::json!(self.parameters));
        }
        document.insert(
            "reclaimPolicy".to_string(),
            ::serde_json::json!(self.reclaim_policy),
        );
        document.insert(
            "volumeBindingMode".to_string(),
            ::serde_json::json!(self.volume_binding_mode),
        );
        if let Some(allowed) = self.allow_volume_expansion {
            document.insert(
                "allowVolumeExpansion".to_string(),
                ::serde_json::json!(allowed),
            );
        }
        if !self.mount_options.is_empty() {
            document.insert(
                "mountOptions".to_string(),
                ::serde_json::json!(self.mount_options),
            );
        }
        ::serde_json::Value::Object(document)
    }
}

impl ClusterObjects {
    /// `POST /apis/storage.k8s.io/v1/storageclasses`: store the class the manifest
    /// names and answer it as the object that was stored.
    pub fn create_storage_class(
        &mut self,
        manifest: &::serde_json::Value,
        now: SystemTime,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        let name = manifest_name(manifest, STORAGE_CLASS_KIND)?;
        // "provisioner indicates the type of the provisioner" and is required: a
        // class that names none describes no class of storage.
        let provisioner = manifest
            .get("provisioner")
            .and_then(::serde_json::Value::as_str)
            .filter(|provisioner| !provisioner.is_empty())
            .ok_or_else(|| {
                ApiRefusal::invalid(format!(
                    "StorageClass \"{name}\" is invalid: provisioner: Required value"
                ))
            })?
            .to_string();
        let parameters = string_value_map(
            STORAGE_CLASS_KIND,
            &name,
            "parameters",
            manifest.get("parameters"),
        )?;
        if parameters.len() > MAX_STORAGE_CLASS_PARAMETERS {
            return Err(ApiRefusal::invalid(format!(
                "StorageClass \"{name}\" is invalid: parameters: Too long: must have at most \
                 {MAX_STORAGE_CLASS_PARAMETERS} items"
            )));
        }
        let reclaim_policy = named_or_default(
            &name,
            manifest,
            "reclaimPolicy",
            &RECLAIM_POLICIES,
            RECLAIM_POLICY_DELETE,
        )?;
        let volume_binding_mode = named_or_default(
            &name,
            manifest,
            "volumeBindingMode",
            &VOLUME_BINDING_MODES,
            VOLUME_BINDING_IMMEDIATE,
        )?;
        let allow_volume_expansion = match manifest.get("allowVolumeExpansion") {
            None | Some(::serde_json::Value::Null) => None,
            Some(value) => Some(value.as_bool().ok_or_else(|| {
                invalid_member(
                    STORAGE_CLASS_KIND,
                    &name,
                    "allowVolumeExpansion",
                    "must be a boolean",
                )
            })?),
        };
        let mount_options = string_list(&name, manifest.get("mountOptions"), "mountOptions")?;
        let metadata = ObjectMetadata::from_manifest(STORAGE_CLASS_KIND, &name, manifest)?;
        if self.storage_classes.contains_key(&name) {
            return Err(ApiRefusal::already_exists(STORAGE_CLASSES_RESOURCE, &name));
        }
        if self.storage_classes.len() >= MAX_STORAGE_CLASSES_PER_CLUSTER {
            return Err(ApiRefusal::too_many(
                STORAGE_CLASSES_RESOURCE,
                MAX_STORAGE_CLASSES_PER_CLUSTER,
            ));
        }
        let resource_version = self.versions.next();
        self.storage_classes.insert(
            name.clone(),
            StorageClassObject {
                uid: new_object_uid(),
                created_at: now,
                resource_version,
                metadata,
                provisioner,
                parameters,
                reclaim_policy,
                volume_binding_mode,
                allow_volume_expansion,
                mount_options,
            },
        );
        self.storage_class_json(&name)
    }

    /// `GET /apis/storage.k8s.io/v1/storageclasses/{name}`.
    pub fn storage_class_json(&self, name: &str) -> Result<::serde_json::Value, ApiRefusal> {
        self.storage_classes
            .get(name)
            .map(|class| class.to_json(name))
            .ok_or_else(|| {
                ApiRefusal::not_found_in(STORAGE_CLASSES_RESOURCE, Some(STORAGE_API_GROUP), name)
            })
    }

    /// `GET /apis/storage.k8s.io/v1/storageclasses`: the cluster's classes, as the
    /// `StorageClassList` a client reads — one chunk of it
    /// ([`super::kubernetes_lists`]).
    #[must_use]
    pub fn storage_class_list_json(&self, request: &ListRequest) -> ::serde_json::Value {
        let names: Vec<String> = self.storage_classes.keys().cloned().collect();
        let mut listing = listed(STORAGE_CLASS_LIST_KIND, &names, request, |name| {
            self.storage_class_json(name).ok()
        });
        // The list of a group's resource carries that group's own `apiVersion`, which
        // is the one every object in it carries.
        listing["apiVersion"] = ::serde_json::json!(STORAGE_API_VERSION);
        listing
    }

    /// `DELETE /apis/storage.k8s.io/v1/storageclasses/{name}`: give the class up,
    /// answered with the `Status` a delete is answered with.
    ///
    /// The volumes already provisioned under it stay: a dynamically provisioned
    /// volume carries the policy it was created with
    /// ([`super::kubernetes_persistent_volumes`]), so removing the class does not
    /// reach back into them. What it does mean is that no FURTHER claim of that class
    /// can be provisioned, which is exactly what a claim naming a class the cluster
    /// does not hold reports.
    pub fn delete_storage_class(
        &mut self,
        name: &str,
    ) -> Result<::serde_json::Value, ApiRefusal> {
        self.storage_classes.remove(name).ok_or_else(|| {
            ApiRefusal::not_found_in(STORAGE_CLASSES_RESOURCE, Some(STORAGE_API_GROUP), name)
        })?;
        Ok(deleted_status_json(
            STORAGE_CLASSES_RESOURCE,
            name,
            Some(STORAGE_API_GROUP),
        ))
    }

    /// The class a claim naming `storage_class_name` is provisioned by: the class of
    /// that name, or — for a claim that names NO class — the one the cluster's
    /// default-class annotation marks ([`StorageClassObject::is_default_class`]).
    ///
    /// `None` when the cluster holds no such class and when a claim that names none
    /// finds no default: such a claim has no provisioner behind it, which is what
    /// leaves it unbound.
    #[must_use]
    pub fn storage_class_for(
        &self,
        storage_class_name: Option<&str>,
    ) -> Option<(&str, &StorageClassObject)> {
        match storage_class_name {
            Some(named) => self
                .storage_classes
                .get_key_value(named)
                .map(|(name, class)| (name.as_str(), class)),
            None => self
                .storage_classes
                .iter()
                .find(|(_, class)| class.is_default_class())
                .map(|(name, class)| (name.as_str(), class)),
        }
    }
}

/// The value `member` names, held to the `allowed` set, or `default` for a manifest
/// that names none — the way the API server decides a defaulted enumerated member.
///
/// A value outside the set is refused with the validation `Status` apimachinery
/// refuses an unsupported enumerated value with, listing the values it does support.
fn named_or_default(
    name: &str,
    manifest: &::serde_json::Value,
    member: &str,
    allowed: &[&'static str],
    default: &'static str,
) -> Result<String, ApiRefusal> {
    let Some(named) = manifest
        .get(member)
        .and_then(::serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
    else {
        return Ok(default.to_string());
    };
    if let Some(value) = allowed.iter().find(|value| **value == named) {
        return Ok((*value).to_string());
    }
    let supported = allowed
        .iter()
        .map(|value| format!("\"{value}\""))
        .collect::<Vec<String>>()
        .join(", ");
    Err(ApiRefusal::invalid(format!(
        "StorageClass \"{name}\" is invalid: {member}: Unsupported value: \"{named}\": \
         supported values: {supported}"
    )))
}

/// The list of strings `member` holds, and the empty list for a manifest that names
/// none. An entry that is not a string is a value the object cannot hold, so the
/// manifest is refused rather than stored with that entry dropped.
fn string_list(
    name: &str,
    submitted: Option<&::serde_json::Value>,
    member: &str,
) -> Result<Vec<String>, ApiRefusal> {
    let Some(submitted) = submitted.filter(|submitted| !submitted.is_null()) else {
        return Ok(Vec::new());
    };
    let entries = submitted.as_array().ok_or_else(|| {
        invalid_member(
            STORAGE_CLASS_KIND,
            name,
            member,
            "must be a list of strings",
        )
    })?;
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            entry
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| {
                    invalid_member(
                        STORAGE_CLASS_KIND,
                        name,
                        &format!("{member}[{index}]"),
                        "must be a string",
                    )
                })
        })
        .collect()
}

/// The `APIGroup` entry of the group in the `APIGroupList` served at `/apis`.
#[must_use]
pub fn api_group_entry() -> ::serde_json::Value {
    ::serde_json::json!({
        "name": STORAGE_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `groupVersion`/`version` pair a discovery document names the group's one
/// served version by.
fn group_version() -> ::serde_json::Value {
    ::serde_json::json!({
        "groupVersion": STORAGE_API_VERSION,
        "version": STORAGE_GROUP_VERSION,
    })
}

/// The `APIGroup` discovery document of the group, which a client reads before it
/// addresses it.
#[must_use]
pub fn api_group_document() -> ::serde_json::Value {
    ::serde_json::json!({
        "kind": "APIGroup",
        "apiVersion": STORAGE_DOCUMENT_API_VERSION,
        "name": STORAGE_API_GROUP,
        "versions": [group_version()],
        "preferredVersion": group_version(),
    })
}

/// The `APIResourceList` of `storage.k8s.io/v1`: the resource this server serves in
/// the group and the verbs it serves on it.
///
/// A Kubernetes client resolves the kind it was asked for against THIS document
/// before it addresses anything — a resource the list does not name is one the client
/// reports the server as not having at all, which is what makes `kubectl get
/// storageclass` resolve the type — so the list names exactly the resource the
/// routing serves, with the verbs it serves on it: a class is created, read, listed
/// and deleted, and never updated, because its members are immutable.
#[must_use]
pub fn api_resource_list_document() -> ::serde_json::Value {
    ::serde_json::json!({
        "kind": "APIResourceList",
        "apiVersion": STORAGE_DOCUMENT_API_VERSION,
        "groupVersion": STORAGE_API_VERSION,
        "resources": [{
            "name": STORAGE_CLASSES_RESOURCE,
            "singularName": STORAGE_CLASS_SINGULAR,
            "namespaced": false,
            "kind": STORAGE_CLASS_KIND,
            "verbs": ["create", "delete", "get", "list"],
            "shortNames": [STORAGE_CLASS_SHORT_NAME],
        }],
    })
}
