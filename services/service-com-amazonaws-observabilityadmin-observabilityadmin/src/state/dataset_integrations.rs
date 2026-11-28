// SPDX-License-Identifier: CC0-1.0

//! The DATASET INTEGRATION half of this service's state: the integration that gives
//! CloudWatch, through an IAM role the caller names, the access a dataset needs.
//!
//! `CreateDatasetIntegration` carries no caller-supplied identifier — only a `RoleArn`
//! and `Tags` — so the service mints the integration's id, keys the record by
//! `(region, id)` and hands back the ARN that id goes into: that ARN is the only handle
//! `GetDatasetIntegration`, `UpdateDatasetIntegration` and `DeleteDatasetIntegration`
//! take, so it is indexed onto the store key the way every other minted-handle resource
//! in this crate is.
//!
//! The integration is a SINGLETON: it is created "for the caller's account in the
//! current region", and a create while one "already exists for the account" is refused
//! with the modelled `ConflictException` ([`ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE`])
//! rather than minting a second handle onto an account state the service cannot hold —
//! exactly as this service's other account-level integration is held
//! ([`ONE_INTEGRATION_PER_ACCOUNT_MESSAGE`]). That refusal is also what bounds the
//! store: a record is keyed by the region of the caller's own credential scope, every
//! scope naming a region AWS does not have folds onto one ([`request_region`]), and a
//! region holds at most one record — so the map cannot grow past the regions there are
//! and needs no cap of its own.
//!
//! No instant is stored beyond the two the model reports: the integration carries no
//! status at all — neither `CreateDatasetIntegration` nor `GetDatasetIntegration`
//! reports one — so it is in service from the instant the create returns and the clock
//! owes it no transition. `CreatedAt` and `UpdatedAt` are the same instant on a fresh
//! record, and an update is what moves the second one.

use std::collections::BTreeMap;

use super::*;
use crate::ops::types::DatasetIntegrationSummary;

/// The resource portion a dataset integration's ARN carries before its id, so the ARN
/// reads `arn:aws:observabilityadmin:<region>:<account>:datasetintegration/<id>`.
///
/// The resource type is this service's own name for the resource, written as one
/// unseparated token — the form this service's other minted integration ARN takes
/// ([`S3_TABLE_INTEGRATION_ARN_RESOURCE_PREFIX`]) — so an ARN a caller stores, names in
/// a policy or hands back to a read is the same string on both sides.
pub const DATASET_INTEGRATION_ARN_RESOURCE_PREFIX: &str = "datasetintegration/";

/// The `ResourceType` a modelled error names the dataset integration RESOURCE by — its
/// own API name (the noun its summary and refusal shapes use), for the reason
/// [`RULE_RESOURCE_TYPE`] states.
pub const DATASET_INTEGRATION_RESOURCE_TYPE: &str = "DatasetIntegration";

/// The `ResourceNotFoundException` message for a request naming a dataset integration
/// no record answers: fixed text, with the requested ARN NOT interpolated — it travels
/// as `ResourceId`, the member modelled for it, in the form this service's other read
/// refusals take ([`INTEGRATION_NOT_FOUND_MESSAGE`], [`PIPELINE_NOT_FOUND_MESSAGE`]).
pub const DATASET_INTEGRATION_NOT_FOUND_MESSAGE: &str = "Dataset integration not found";

/// The `ConflictException` message for a create while the account already holds a
/// dataset integration at the regional endpoint the request was signed for: the
/// integration is a SINGLETON ("if a dataset integration already exists for the account,
/// this operation fails with a ConflictException"), and the whole sentence is fixed text,
/// worded as this service words the same refusal for its other account-level integration
/// ([`ONE_INTEGRATION_PER_ACCOUNT_MESSAGE`]) with this resource's own noun in it.
pub const ONE_DATASET_INTEGRATION_PER_ACCOUNT_MESSAGE: &str =
    "Only one dataset integration is allowed per account";

/// A dataset integration record's store key: `(region, id)`.
pub type DatasetIntegrationKey = (String, String);

/// One stored dataset integration, exactly as a `CreateDatasetIntegration` established
/// it and an `UpdateDatasetIntegration` left it.
#[derive(Debug, Clone, Default)]
pub struct StoredDatasetIntegration {
    /// The service-minted id the integration's ARN carries.
    pub id: String,
    pub region: String,
    /// `arn:aws:observabilityadmin:<region>:<account>:datasetintegration/<id>`.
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
pub fn dataset_integration_arn(region: &str, id: &str) -> String {
    ::engine::emulator_arn(
        ARN_SERVICE,
        region,
        &format!("{DATASET_INTEGRATION_ARN_RESOURCE_PREFIX}{id}"),
    )
}

/// A newly minted dataset integration id.
///
/// `CreateDatasetIntegration` carries no caller-supplied identifier, so the service
/// mints one per create and the integration's ARN is what the caller holds it by: the id
/// is [`new_resource_id`]'s, the one form this service's own handles take.
pub fn new_dataset_integration_id() -> String {
    new_resource_id()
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
    /// The key is `(region, id)` and the id is freshly minted per create
    /// ([`new_dataset_integration_id`]), so an insert never lands on an occupied key.
    pub fn insert_dataset_integration(&mut self, record: StoredDatasetIntegration) {
        self.dataset_integration_arn_index
            .insert(record.arn.clone(), record.key());
        self.dataset_integrations.insert(record.key(), record);
    }
}
