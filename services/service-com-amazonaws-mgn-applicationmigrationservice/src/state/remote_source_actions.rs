// SPDX-License-Identifier: CC0-1.0

//! The REMOTE SOURCE ACTION concern of this service's state: the source actions
//! `CreateRemoteSourceAction` mints, `UpdateRemoteSourceAction` edits,
//! `ListRemoteSourceActions` reports and `DeleteRemoteSourceAction` removes, and the
//! refusals those operations word.
//!
//! A source action is the service's handle on one script in AWS Systems Manager
//! Parameter Store that the service runs on source environments. The record holds
//! exactly what a write supplied plus the minted id, the ARN and the account it lives
//! in, so a read reports what was stored and computes nothing per read.

use super::*;

/// The most source actions this store holds at a time — per account AND in total.
///
/// The emulator's own bound on a caller-driven growth site, not a claim about any AWS
/// quota: the same reasoning as [`APPLICATION_QUOTA`]. `CreateRemoteSourceAction` checks
/// [`ComAmazonawsMgnApplicationmigrationserviceState::remote_source_action_store_is_full`]
/// before it mints anything and refuses past it with the modelled
/// `ServiceQuotaExceededException`, so the record count cannot be grown past the bound
/// by varying the request's `accountID`.
pub const REMOTE_SOURCE_ACTION_QUOTA: usize = 1_000;

/// The `remoteSourceActionID` prefix the model's `^rsa-[0-9a-zA-Z]{17}$` pattern
/// requires.
const REMOTE_SOURCE_ACTION_ID_PREFIX: &str = "rsa-";

/// How many `[0-9a-zA-Z]` characters follow the prefix of a `RemoteSourceActionID`
/// (model pattern `^rsa-[0-9a-zA-Z]{17}$`, length 21..21).
const REMOTE_SOURCE_ACTION_ID_BODY_LEN: usize = 17;

/// The `RemoteSourceActionOperatingSystem` value that runs a script on source servers of
/// EITHER operating system, as the model documents the member ("Set to `linux` or
/// `windows` to run the script only on source servers with that operating system, or
/// `all` to run it on both").
///
/// It is not a value the reported `operatingSystem` can carry — the output member targets
/// `OperatingSystemString`, whose pattern is `^(linux|windows)$` — so a record stored
/// under it reports the member as the absence the model documents ("Absent when the
/// script runs on both Linux and Windows").
pub const OPERATING_SYSTEM_ALL: &str = "all";

/// One stored source action: everything the model's `RemoteSourceAction` structure
/// reports.
#[derive(Debug, Clone, Default)]
pub struct RemoteSourceActionRecord {
    pub remote_source_action_id: String,
    pub arn: String,
    /// The account the source action lives in, so one account's actions are never
    /// another's to read.
    pub account_id: String,
    pub name: String,
    pub description: Option<String>,
    pub ssm_parameter_name: String,
    /// The model's `RemoteSourceActionTimeoutSeconds` (range 60..5400), or absent when
    /// no write named one. The range is a modelled constraint, refused at the request
    /// boundary ahead of this store.
    pub timeout_seconds: Option<i32>,
    /// What a write supplied for `operatingSystem`: one of the model's
    /// `RemoteSourceActionOperatingSystem` values (`linux`, `windows`,
    /// [`OPERATING_SYSTEM_ALL`]), or absent when no write named one.
    pub operating_system: Option<String>,
    /// Stored sorted, so the tags a read reports are in one stable order.
    pub tags: BTreeMap<String, String>,
}

impl RemoteSourceActionRecord {
    /// The `tags` member: the stored tags, or absent when the action carries none.
    pub fn tags_shape(&self) -> Option<std::collections::HashMap<String, String>> {
        map_shape(&self.tags)
    }

    /// The `operatingSystem` member: the stored value, or absent when the action runs on
    /// both operating systems ([`OPERATING_SYSTEM_ALL`]), which the narrower output
    /// member cannot spell.
    pub fn operating_system_shape(&self) -> Option<String> {
        self.operating_system
            .as_deref()
            .filter(|value| *value != OPERATING_SYSTEM_ALL)
            .map(ToString::to_string)
    }

    /// This source action as the model's `RemoteSourceAction` structure — the shape
    /// `ListRemoteSourceActions` lists, and the members every write answers with.
    pub fn to_shape(&self) -> RemoteSourceActionShape {
        RemoteSourceActionShape {
            remote_source_action_id: Some(self.remote_source_action_id.clone()),
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            description: self.description.clone(),
            ssm_parameter_name: Some(self.ssm_parameter_name.clone()),
            timeout_seconds: self.timeout_seconds,
            operating_system: self.operating_system_shape(),
            tags: self.tags_shape(),
        }
    }
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// Every source action of `account_id`, in creation order.
    pub fn remote_source_actions_of(&self, account_id: &str) -> Vec<&RemoteSourceActionRecord> {
        self.remote_source_action_order
            .iter()
            .filter_map(|id| self.remote_source_actions.get(id))
            .filter(|action| action.account_id == account_id)
            .collect()
    }

    /// The source action `action_id` names within `account_id`, or `None` — an action of
    /// another account is not visible to this one.
    pub fn remote_source_action_of(
        &self,
        account_id: &str,
        action_id: &str,
    ) -> Option<&RemoteSourceActionRecord> {
        self.remote_source_actions
            .get(action_id)
            .filter(|action| action.account_id == account_id)
    }

    /// [`Self::remote_source_action_of`], for a write: the record of this account, so
    /// what an update stores is what every later reader of the same store reports. An
    /// action of another account stays invisible here too.
    pub fn remote_source_action_of_mut(
        &mut self,
        account_id: &str,
        action_id: &str,
    ) -> Option<&mut RemoteSourceActionRecord> {
        self.remote_source_actions
            .get_mut(action_id)
            .filter(|action| action.account_id == account_id)
    }

    /// The source action of `account_id` the ARN `arn` addresses, or `None`.
    ///
    /// An operation that names a source action by ARN addresses the resource the ARN's
    /// own resource segment names (`remote-source-action/<remoteSourceActionID>`), and
    /// the account it is read in is the one the request acts on — so an ARN of another
    /// account's action resolves to nothing here, exactly as its id would.
    pub fn remote_source_action_by_arn(
        &self,
        account_id: &str,
        arn: &str,
    ) -> Option<&RemoteSourceActionRecord> {
        self.remote_source_action_of(account_id, arn_resource_id(arn)?)
    }

    /// The source action of `account_id` carrying `name`, or `None`: within one account
    /// a source action's name identifies the action a caller asked for.
    pub fn remote_source_action_named(
        &self,
        account_id: &str,
        name: &str,
    ) -> Option<&RemoteSourceActionRecord> {
        self.remote_source_actions_of(account_id)
            .into_iter()
            .find(|action| action.name == name)
    }

    /// A fresh `remoteSourceActionID` no stored source action holds.
    pub fn mint_remote_source_action_id(&self) -> String {
        loop {
            let candidate = mint_id(
                REMOTE_SOURCE_ACTION_ID_PREFIX,
                REMOTE_SOURCE_ACTION_ID_BODY_LEN,
            );
            if !self.remote_source_actions.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    /// Whether the source-action store is full: either the account already holds
    /// [`REMOTE_SOURCE_ACTION_QUOTA`] actions, or the whole store does. Read before a
    /// create mints anything, so neither the per-account count nor the total can be
    /// grown past the bound by varying the request's `accountID`.
    pub fn remote_source_action_store_is_full(&self, account_id: &str) -> bool {
        self.remote_source_actions.len() >= REMOTE_SOURCE_ACTION_QUOTA
            || self.remote_source_actions_of(account_id).len() >= REMOTE_SOURCE_ACTION_QUOTA
    }

    /// Store a newly created source action, remembering its place in creation order.
    ///
    /// Answers whether it was stored, exactly as [`Self::insert_application`] does: a
    /// store already at [`REMOTE_SOURCE_ACTION_QUOTA`] refuses rather than growing past
    /// the bound, and an insert under an id another account already holds is refused
    /// rather than replacing that account's record.
    pub fn insert_remote_source_action(&mut self, action: RemoteSourceActionRecord) -> bool {
        let id = action.remote_source_action_id.clone();
        let held = self.remote_source_actions.get(&id);
        if held.is_some_and(|held| held.account_id != action.account_id) {
            return false;
        }
        let known = held.is_some();
        if !known && self.remote_source_actions.len() >= REMOTE_SOURCE_ACTION_QUOTA {
            return false;
        }
        if !known {
            self.remote_source_action_order.push(id.clone());
        }
        self.remote_source_actions.insert(id, action);
        true
    }

    /// Drop one of `account_id`'s source actions from the store and from the creation
    /// order, answering the removed record, or `None` when the id names no action of
    /// this account.
    ///
    /// The account key is REQUIRED, exactly as it is on every read accessor above: the
    /// map is keyed by id alone, so a removal that took only the request-controlled
    /// `remoteSourceActionID` could destroy another account's record. Lookup and removal
    /// happen in this ONE method, so the store decides a single winner among callers
    /// racing to remove the same id.
    pub fn remove_remote_source_action(
        &mut self,
        account_id: &str,
        action_id: &str,
    ) -> Option<RemoteSourceActionRecord> {
        self.remote_source_action_of(account_id, action_id)?;
        self.remote_source_action_order.retain(|id| id != action_id);
        self.remote_source_actions.remove(action_id)
    }
}

/// The ARN of a source action:
/// `arn:aws:mgn:<region>:<account>:remote-source-action/<remoteSourceActionID>`.
pub fn remote_source_action_arn(region: &str, action_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("remote-source-action/{action_id}"),
    )
}

/// The id an ARN's resource segment names: whatever follows its last `/`, or `None` for
/// a value carrying none.
///
/// The one place this service reads a resource id back out of an ARN a request supplied,
/// for the operations the model has name a source action, a connector or a source server
/// by ARN rather than by its typed id.
pub(crate) fn arn_resource_id(arn: &str) -> Option<&str> {
    arn.rsplit_once('/')
        .map(|(_, id)| id)
        .filter(|id| !id.is_empty())
}

/// The `resourceType` a source-action refusal names: the modelled resource shape
/// `com.amazonaws.mgn#RemoteSourceActionResource` without the `Resource` suffix, as the
/// API spells the kind.
pub(crate) const REMOTE_SOURCE_ACTION_RESOURCE_TYPE: &str = "RemoteSourceAction";

/// The modelled refusal for a `remoteSourceActionID` the account holds no record of.
pub fn remote_source_action_not_found(action_id: &str) -> ResourceNotFoundException {
    resource_not_found(REMOTE_SOURCE_ACTION_RESOURCE_TYPE, action_id)
}

/// The modelled refusal for a source action ARN that addresses no action of the account.
pub fn remote_source_action_arn_not_found(arn: &str) -> ResourceNotFoundException {
    resource_not_found(REMOTE_SOURCE_ACTION_RESOURCE_TYPE, arn)
}

/// The modelled refusal for a `name` another of the account's source actions already
/// carries: within one account a source action's name identifies the action a caller
/// asked for, so a second one under the same name conflicts with it.
pub fn remote_source_action_name_in_use(name: &str, action_id: &str) -> ConflictException {
    ConflictException {
        message: Some(format!(
            "Remote source action {action_id} already uses the name {name}."
        )),
        code: None,
        resource_id: Some(action_id.to_string()),
        resource_type: Some(REMOTE_SOURCE_ACTION_RESOURCE_TYPE.to_string()),
        errors: None,
    }
}

/// The modelled refusal for an account already holding [`REMOTE_SOURCE_ACTION_QUOTA`]
/// source actions, so no further one can be minted.
pub fn remote_source_action_quota_exceeded(account_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: Some(format!(
            "Account {account_id} already holds the maximum of \
             {REMOTE_SOURCE_ACTION_QUOTA} remote source actions."
        )),
        code: None,
        resource_id: None,
        resource_type: Some(REMOTE_SOURCE_ACTION_RESOURCE_TYPE.to_string()),
        service_code: Some(ARN_NAMESPACE.to_string()),
        quota_code: None,
        quota_value: i32::try_from(REMOTE_SOURCE_ACTION_QUOTA).ok(),
    }
}

/// The modelled server fault for a source action the store would not take, though the
/// bound was read and the id minted unheld under the same lock: the write is reported as
/// the fault it is rather than as a success for a record the store does not hold.
pub fn remote_source_action_not_stored() -> InternalServerException {
    InternalServerException {
        message: "the remote source action could not be stored".to_string(),
        retry_after_seconds: 0,
    }
}
