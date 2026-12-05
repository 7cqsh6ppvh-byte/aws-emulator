// SPDX-License-Identifier: CC0-1.0

//! Notebooks: the stored record of one notebook of a project, the create request that
//! record was made by, and the pieces every operation reports one with.
//!
//! A notebook belongs to a PROJECT of a domain ("The identifier of the project that owns
//! the notebook", smithy_query operation="CreateNotebook"
//! member="owningProjectIdentifier"), while its own `NotebookId` is addressed with the
//! domain alone (`/v2/domains/{domainIdentifier}/notebooks/{identifier}`, smithy_query
//! operation="GetNotebook"). So the records are kept in one per-domain map keyed by that
//! id, each carrying the project that owns it, and a per-project view is that map
//! filtered by it.
//!
//! `NotebookStatus` is ACTIVE | ARCHIVED | SYNC_IN_PROGRESS | SYNC_FAILED (smithy_query
//! shape="NotebookStatus") and none of those members is a creation step, so a created
//! notebook is settled at once and owes the clock no transition. An update naming another
//! member moves the stored notebook to it ([`Notebook::apply_patch`]), which is the only
//! way one leaves `ACTIVE`.

use super::date_time;
use std::collections::{BTreeMap, HashMap};

/// The `NotebookStatus` a notebook this emulator creates carries: the usable member of
/// that enum, which is what a notebook is in as soon as it exists.
///
/// The other members — `ARCHIVED`, and the two `SYNC_` ones that describe a Git sync — are
/// reached by an update naming one, so none of them is a status a create settles a
/// notebook in.
pub const NOTEBOOK_STATUS_ACTIVE: &str = "ACTIVE";

/// How many notebooks this emulator stores in ONE domain.
///
/// A CHOSEN ceiling, not a published quota: `CreateNotebook` is a caller-driven growth
/// site, so the per-domain map has to be bounded or a create loop grows the emulator's
/// heap without limit. The refusal past it is the `ServiceQuotaExceededException` the
/// operation already models.
pub const MAX_NOTEBOOKS_PER_DOMAIN: usize = 500;

/// What ONE `CreateNotebook` asked for: every member of the request that describes the
/// notebook, and nothing else about the call.
///
/// This is the identity a `clientToken` stands for, which is why it is a value of its
/// own: the same token carrying this same request is a RETRY of it, and the same token
/// carrying any other request is a second request claiming an identity that is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookRequest {
    pub owning_project_id: String,
    pub name: String,
    pub description: Option<String>,
    /// The `NotebookType` the request named (DATA | SQL), or `None` when it named none:
    /// the model declares no default for it and reports it as optional, so a notebook
    /// created without one has none.
    pub notebook_type: Option<String>,
    /// `metadata` and `parameters` as sent, or `None` when the request carried neither
    /// map at all — a map the caller did not send is not an empty map, and the two are
    /// different requests.
    pub metadata: Option<BTreeMap<String, String>>,
    pub parameters: Option<BTreeMap<String, String>>,
}

/// What ONE `UpdateNotebook` asks to change about a stored notebook: the members that
/// call may patch, each `Some` only when the request carried it.
///
/// A value of its own so the patch is read off the request in one place and applied in one
/// place ([`Notebook::apply_patch`]): a member the request omits is `None` here and leaves
/// the stored value untouched, which is what makes the call a PATCH rather than a replace.
#[derive(Debug, Clone, Default)]
pub struct NotebookPatch {
    pub name: Option<String>,
    pub description: Option<String>,
    /// The `NotebookStatus` the request named, checked against that enum's members before
    /// the patch is built.
    pub status: Option<String>,
    /// The `NotebookType` the request named, checked the same way.
    pub notebook_type: Option<String>,
    pub cell_order: Option<Vec<crate::ops::types::CellInformation>>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub parameters: Option<BTreeMap<String, String>>,
    pub environment_configuration: Option<crate::ops::types::EnvironmentConfig>,
}

/// A modelled `Metadata`/`Parameters` map in stored form: ordered by key, so a stored
/// record renders in one order and two maps carrying the same entries compare equal
/// whatever order they arrived in.
#[must_use]
pub fn stored_notebook_map(
    sent: Option<HashMap<String, String>>,
) -> Option<BTreeMap<String, String>> {
    sent.map(|map| map.into_iter().collect())
}

/// One stored notebook: what the call that created it asked for, plus who created it and
/// when.
#[derive(Debug, Clone)]
pub struct Notebook {
    /// The notebook's own `NotebookId`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`].
    pub id: String,
    pub domain_id: String,
    /// The project that owns this notebook, named by `owningProjectIdentifier`.
    pub owning_project_id: String,
    pub name: String,
    pub description: Option<String>,
    pub notebook_type: Option<String>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub parameters: Option<BTreeMap<String, String>>,
    /// The environment the notebook runs in (`environmentConfiguration`) — absent until a
    /// call carrying one sets it, since a create takes none.
    pub environment_configuration: Option<crate::ops::types::EnvironmentConfig>,
    /// The notebook's cells, in the order they are reported in (`cellOrder`). A notebook
    /// is created EMPTY — a create carries no cells (smithy_query
    /// operation="CreateNotebook") — and `cellOrder` is a REQUIRED output of length 0..200,
    /// so an empty list is what a freshly created notebook reports.
    pub cell_order: Vec<crate::ops::types::CellInformation>,
    /// One of the `NotebookStatus` members, [`NOTEBOOK_STATUS_ACTIVE`] for a notebook
    /// nothing has changed since it was created.
    pub status: String,
    pub created_by: String,
    pub created_at_ms: i64,
    /// Who last changed the notebook, and when — absent until something does.
    pub updated_by: Option<String>,
    pub updated_at_ms: Option<i64>,
    /// The create this notebook was made by, kept as it was asked for even if the
    /// notebook has been changed since, so a replay of that create is still recognised as
    /// the SAME request ([`Self::records`]) rather than as a conflicting one.
    pub created_request: NotebookRequest,
    /// The `@idempotencyToken` the request that created this notebook carried, so a
    /// replay of that request answers with this record instead of creating a second one.
    pub client_token: Option<String>,
}

impl Notebook {
    /// When this notebook was created, as the modelled `createdAt` timestamp.
    #[must_use]
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.created_at_ms)
    }

    /// When it last changed, as the modelled `updatedAt` timestamp — absent until
    /// something changes it, so no response invents an update that never happened.
    #[must_use]
    pub fn updated_at(&self) -> Option<::aws_smithy_types::DateTime> {
        self.updated_at_ms.map(date_time)
    }

    /// The notebook's `metadata`, as the modelled map a response carries.
    #[must_use]
    pub fn metadata_output(&self) -> Option<HashMap<String, String>> {
        reported_map(self.metadata.as_ref())
    }

    /// The notebook's `parameters`, as the modelled map a response carries.
    #[must_use]
    pub fn parameters_output(&self) -> Option<HashMap<String, String>> {
        reported_map(self.parameters.as_ref())
    }

    /// The notebook's cells, as the modelled `cellOrder` list a response carries.
    #[must_use]
    pub fn cell_order(&self) -> Vec<crate::ops::types::CellInformation> {
        self.cell_order.clone()
    }

    /// The notebook's environment, as the modelled `environmentConfiguration` a response
    /// carries — absent while nothing has set one.
    #[must_use]
    pub fn environment_configuration(&self) -> Option<crate::ops::types::EnvironmentConfig> {
        self.environment_configuration.clone()
    }

    /// Apply one `UpdateNotebook` patch to this record, recording who changed it and when.
    ///
    /// PATCH semantics: a member the patch carries replaces the stored value, a member it
    /// omits leaves the stored value as it is. The one place a stored notebook is changed,
    /// so no later path can shape the change differently; `owningProjectId`, `createdBy`
    /// and `createdAt` belong to the create and no patch member reaches them. A `status`
    /// or `type` the patch carries is stored as it stands — both are checked against the
    /// member set their enum declares before this is reached.
    pub fn apply_patch(&mut self, patch: NotebookPatch, updated_by: String, now: i64) {
        if let Some(name) = patch.name {
            self.name = name;
        }
        if let Some(description) = patch.description {
            self.description = Some(description);
        }
        if let Some(status) = patch.status {
            self.status = status;
        }
        if let Some(notebook_type) = patch.notebook_type {
            self.notebook_type = Some(notebook_type);
        }
        if let Some(cell_order) = patch.cell_order {
            self.cell_order = cell_order;
        }
        if let Some(metadata) = patch.metadata {
            self.metadata = Some(metadata);
        }
        if let Some(parameters) = patch.parameters {
            self.parameters = Some(parameters);
        }
        if let Some(environment_configuration) = patch.environment_configuration {
            self.environment_configuration = Some(environment_configuration);
        }
        self.updated_by = Some(updated_by);
        self.updated_at_ms = Some(now);
    }

    /// Whether this notebook IS the one `request` asks for: an `@idempotencyToken`
    /// identifies ONE request, so a repeat asking for exactly what the create that minted
    /// this notebook asked for is that same request, and a repeat asking for anything
    /// else — another name, another project, other metadata — is a second one.
    #[must_use]
    pub fn records(&self, request: &NotebookRequest) -> bool {
        self.created_request == *request
    }
}

/// A stored map as the modelled map a response carries.
fn reported_map(stored: Option<&BTreeMap<String, String>>) -> Option<HashMap<String, String>> {
    stored.map(|map| {
        map.iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    })
}

/// The notebook `CreateNotebook` stores for `request`: active, empty and attributed to
/// the caller.
///
/// The one place a notebook is created, so no later path can shape the record
/// differently.
#[must_use]
pub fn created_notebook(
    id: String,
    domain_id: String,
    request: NotebookRequest,
    created_by: String,
    client_token: Option<String>,
    now: i64,
) -> Notebook {
    Notebook {
        id,
        domain_id,
        owning_project_id: request.owning_project_id.clone(),
        name: request.name.clone(),
        description: request.description.clone(),
        notebook_type: request.notebook_type.clone(),
        metadata: request.metadata.clone(),
        parameters: request.parameters.clone(),
        // A create takes no environment configuration (smithy_query
        // operation="CreateNotebook"), so the notebook starts without one.
        environment_configuration: None,
        // A create carries no cells, so the notebook starts with none.
        cell_order: Vec::new(),
        status: NOTEBOOK_STATUS_ACTIVE.to_string(),
        created_by,
        created_at_ms: now,
        // Nothing has updated the notebook yet.
        updated_by: None,
        updated_at_ms: None,
        created_request: request,
        client_token,
    }
}
