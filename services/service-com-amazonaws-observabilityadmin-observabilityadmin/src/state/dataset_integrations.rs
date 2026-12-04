// SPDX-License-Identifier: CC0-1.0

//! The DATASET INTEGRATION half of this service's state: the integration that gives
//! CloudWatch, through an IAM role the caller names, the access a dataset needs.
//!
//! The integration is a SINGLETON: it is created "for the caller's account in the
//! current region", and a create while one "already exists for the account" is refused
//! with the modelled `ConflictException` ([`ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE`])
//! rather than a second one being stored — exactly as this service's other account-level
//! integration is held ([`ONE_INTEGRATION_PER_ACCOUNT_MESSAGE`]). That refusal is also
//! what bounds the store: a record is keyed by the region of the caller's own credential
//! scope, every scope naming a region AWS does not have folds onto one
//! ([`request_region`]), and a region holds at most one record — so the map cannot grow
//! past the regions there are and needs no cap of its own.
//!
//! Because the account holds exactly ONE of them per regional endpoint and
//! `CreateDatasetIntegration` carries no caller-supplied identifier — only a `RoleArn`
//! and `Tags` — the integration's handle is not generated per create: it is the
//! WELL-KNOWN ARN of that one resource, [`singleton_dataset_integration_arn`], whose
//! resource part is the fixed text [`DATASET_INTEGRATION_ARN_RESOURCE_PREFIX`] followed
//! by [`DATASET_INTEGRATION_RESOURCE_ID`] and whose partition, region and account come
//! from the caller's own identity. That is what lets a caller address the integration
//! (`GetDatasetIntegration`, `UpdateDatasetIntegration`, `DeleteDatasetIntegration`, and
//! an IAM condition on it) without ever having read a create's response back.
//!
//! That one ARN is also the whole of the resource's identity, so every operation that
//! takes it resolves it the same way — a read, an update and a delete reach the record it
//! names or none of them does ([`ComAmazonawsObservabilityadminObservabilityadminState::dataset_integration`],
//! [`ComAmazonawsObservabilityadminObservabilityadminState::dataset_integration_mut`],
//! [`ComAmazonawsObservabilityadminObservabilityadminState::remove_dataset_integration`])
//! — and they report the one refusal shape [`dataset_integration_not_found`] builds.
//!
//! No instant is stored beyond the two the model reports: the integration carries no
//! status at all — neither `CreateDatasetIntegration` nor `GetDatasetIntegration`
//! reports one — so it is in service from the instant the create returns and the clock
//! owes it no transition. `CreatedAt` and `UpdatedAt` are the same instant on a fresh
//! record, and an update is what moves the second one.

use std::collections::BTreeMap;

use super::*;
use crate::ops::types::{DatasetIntegrationSummary, ResourceNotFoundException};

/// The resource portion a dataset integration's ARN carries before its resource id, so
/// the ARN reads
/// `arn:<partition>:observabilityadmin:<region>:<account>:dataset-integration/<id>`.
///
/// The resource type is the hyphen-separated token the published ARN of this resource
/// carries, so an ARN a caller stores, names in a policy or hands back to a read is the
/// same string on both sides. It is NOT the unseparated token this service's other
/// integration ARN carries ([`S3_TABLE_INTEGRATION_ARN_RESOURCE_PREFIX`]): each
/// resource's own published layout is what its ARN follows.
pub const DATASET_INTEGRATION_ARN_RESOURCE_PREFIX: &str = "dataset-integration/";

/// The resource id the account's ONE dataset integration is published under.
///
/// The resource is an account-and-region singleton the caller supplies no identifier
/// for, so its handle carries no generated id at all: this fixed text is the id of "the
/// dataset integration for the caller's account in the current region", which is what
/// makes the ARN derivable from the caller's identity alone.
pub const DATASET_INTEGRATION_RESOURCE_ID: &str = "default";

/// The `ResourceType` a modelled error names the dataset integration RESOURCE by — its
/// own API name (the noun its summary and refusal shapes use), for the reason
/// [`RULE_RESOURCE_TYPE`] states.
pub const DATASET_INTEGRATION_RESOURCE_TYPE: &str = "DatasetIntegration";

/// The `ResourceNotFoundException` message for a request naming a dataset integration
/// no record answers: the whole sentence is fixed text, with the requested ARN NOT
/// interpolated — it travels as `ResourceId`, the member modelled for it.
pub const DATASET_INTEGRATION_NOT_FOUND_MESSAGE: &str = "Dataset integration not found.";

/// The `ConflictException` message for a create while the account already holds a
/// dataset integration at the regional endpoint the request was signed for: the
/// integration is a SINGLETON ("if a dataset integration already exists for the account,
/// this operation fails with a ConflictException"), and the whole sentence is this
/// refusal's own fixed text, naming the resource and the scope it is one of. It carries
/// no value of the request: the integration already stored travels as `ResourceId`, the
/// member modelled for it.
pub const ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE: &str =
    "Dataset integration already exists for this account.";

/// A dataset integration record's store key: `(region, resource id)`.
///
/// Through the wire the resource id is always [`DATASET_INTEGRATION_RESOURCE_ID`] — the
/// account holds ONE integration per regional endpoint — so the key is effectively the
/// regional scope of the caller's own credentials and nothing a create generates.
pub type DatasetIntegrationKey = (String, String);

/// One stored dataset integration, exactly as a `CreateDatasetIntegration` established
/// it and an `UpdateDatasetIntegration` left it.
#[derive(Debug, Clone, Default)]
pub struct StoredDatasetIntegration {
    /// The resource id the integration's ARN carries, which for the account's own
    /// integration is [`DATASET_INTEGRATION_RESOURCE_ID`].
    pub id: String,
    pub region: String,
    /// `arn:<partition>:observabilityadmin:<region>:<account>:dataset-integration/<id>`.
    pub arn: String,
    /// `RoleArn` exactly as the caller supplied it: the IAM role that "grants Amazon
    /// CloudWatch permission to access the resources needed for the dataset
    /// integration". Stored verbatim and reported back; nothing here resolves it.
    pub role_arn: String,
    /// `CreatedAt`, in epoch milliseconds — the unit this crate holds every instant in.
    pub created_at_ms: i64,
    /// `UpdatedAt`, in epoch milliseconds: the create's own instant until an update
    /// moves it.
    pub updated_at_ms: i64,
    pub tags: BTreeMap<String, String>,
}

impl StoredDatasetIntegration {
    /// This record's store key.
    pub fn key(&self) -> DatasetIntegrationKey {
        (self.region.clone(), self.id.clone())
    }

    /// `CreatedAt`, as the modelled timestamp a response carries.
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        ::aws_smithy_types::DateTime::from_millis(self.created_at_ms)
    }

    /// `UpdatedAt`, as the modelled timestamp a response carries.
    pub fn updated_at(&self) -> ::aws_smithy_types::DateTime {
        ::aws_smithy_types::DateTime::from_millis(self.updated_at_ms)
    }

    /// This record as a `DatasetIntegrationSummary` — the shape a listing reports one
    /// integration as, read from the same record a `GetDatasetIntegration` of it
    /// reports, so a listing and a read cannot disagree.
    pub fn summary(&self) -> DatasetIntegrationSummary {
        DatasetIntegrationSummary {
            arn: self.arn.clone(),
            role_arn: Some(self.role_arn.clone()),
            created_at: Some(self.created_at()),
            updated_at: Some(self.updated_at()),
        }
    }
}

/// The ARN of the dataset integration `id` in `region`.
///
/// The partition and account come from the caller's identity through
/// `engine::emulator_arn`; the service's own integration always carries
/// [`DATASET_INTEGRATION_RESOURCE_ID`], for which
/// [`singleton_dataset_integration_arn`] is the one call site.
pub fn dataset_integration_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{DATASET_INTEGRATION_ARN_RESOURCE_PREFIX}{id}"),
    )
}

/// The ARN of the account's ONE dataset integration at the `region` endpoint.
///
/// It is a constant of the caller's identity — partition, region and account, with the
/// resource part fixed — so the create, the reads and a caller that never read a
/// create's response all name the integration by the same string, and nothing about it
/// is generated per call.
pub fn singleton_dataset_integration_arn(region: &str) -> String {
    dataset_integration_arn(region, DATASET_INTEGRATION_RESOURCE_ID)
}

/// The `ResourceNotFoundException` a dataset integration operation answers for an `Arn`
/// no record answers: the fixed sentence ([`DATASET_INTEGRATION_NOT_FOUND_MESSAGE`]),
/// the requested ARN as `ResourceId` — the member modelled for it — and the resource's
/// own API name as `ResourceType`.
///
/// It is built here so the read, the update and the delete cannot word one refusal of
/// the same resource differently from another; each lifts it into its own operation's
/// error enum.
pub fn dataset_integration_not_found(arn: String) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(DATASET_INTEGRATION_NOT_FOUND_MESSAGE.to_string()),
        resource_id: Some(arn),
        resource_type: Some(DATASET_INTEGRATION_RESOURCE_TYPE.to_string()),
    }
}

impl ComAmazonawsObservabilityadminObservabilityadminState {
    /// The key of the dataset integration `arn` names for a caller signed for `region`.
    ///
    /// The ARN must match a stored ARN in EVERY field and name an integration in the
    /// caller's own region, so an ARN for another partition, region or account resolves
    /// to nothing rather than to the integration that shares its id.
    pub fn resolve_dataset_integration_key(
        &self,
        region: &str,
        arn: &str,
    ) -> Option<DatasetIntegrationKey> {
        self.dataset_integration_arn_index
            .get(arn)
            .filter(|(integration_region, _)| integration_region == region)
            .cloned()
    }

    /// The dataset integration `arn` names in `region`.
    pub fn dataset_integration(
        &self,
        region: &str,
        arn: &str,
    ) -> Option<&StoredDatasetIntegration> {
        let key = self.resolve_dataset_integration_key(region, arn)?;
        self.dataset_integrations.get(&key)
    }

    /// The dataset integration `arn` names in `region`, for a caller that is about to
    /// change it.
    ///
    /// It resolves exactly as [`Self::dataset_integration`] does, so an update and a
    /// read of one ARN reach the same record or neither reaches one.
    pub fn dataset_integration_mut(
        &mut self,
        region: &str,
        arn: &str,
    ) -> Option<&mut StoredDatasetIntegration> {
        let key = self.resolve_dataset_integration_key(region, arn)?;
        self.dataset_integrations.get_mut(&key)
    }

    /// How many dataset integrations `region` holds.
    ///
    /// The create path reads this to enforce the singleton the integration is (see
    /// [`ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE`]), so through the wire it is 0 or
    /// 1; a store pre-filled directly may hold more.
    pub fn dataset_integration_count(&self, region: &str) -> usize {
        self.dataset_integrations
            .keys()
            .filter(|(integration_region, _)| integration_region == region)
            .count()
    }

    /// Store a dataset integration record and index it by ARN.
    ///
    /// The key is `(region, resource id)`; a create reaches this only once per regional
    /// endpoint, because the second one is refused
    /// ([`ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE`]) before anything is stored.
    pub fn insert_dataset_integration(&mut self, record: StoredDatasetIntegration) {
        self.dataset_integration_arn_index
            .insert(record.arn.clone(), record.key());
        self.dataset_integrations.insert(record.key(), record);
    }

    /// Retire the dataset integration `arn` names in `region` — the record and the ARN
    /// index entry that resolves to it — and answer the record it removed, or `None`
    /// when `arn` names no dataset integration there: an ARN of another partition,
    /// region, account or resource type, or the account's own once no create has
    /// established the integration or a delete already retired it.
    pub fn remove_dataset_integration(
        &mut self,
        region: &str,
        arn: &str,
    ) -> Option<StoredDatasetIntegration> {
        let key = self.resolve_dataset_integration_key(region, arn)?;
        self.dataset_integration_arn_index.remove(arn);
        self.dataset_integrations.remove(&key)
    }
}
