// SPDX-License-Identifier: CC0-1.0

//! WHO holds a Grafana role in a workspace: the records `UpdatePermissions` writes and
//! `ListPermissions` reports.
//!
//! # The rule this module implements
//!
//! A `PermissionEntry` carries "the identity of one user or group and the `Admin`,
//! `Editor`, or `Viewer` role that they have" (`smithy_query(query="shape",
//! shape="PermissionEntry")`), and that identity is a `User`: an `SsoId` plus the
//! `UserType` saying "whether this is a single user or a group". One identity therefore
//! holds exactly ONE role in a workspace, so a workspace's permissions are a MAP from the
//! identity ([`PermissionHolder`]) to the role it holds — `ADD` is the role that identity
//! holds from then on, and `REVOKE` takes the named role away ([`apply_instruction`]).
//!
//! The map is ORDERED, which is what gives `ListPermissions` a total order to page
//! through: a page can be cut at any entry and resumed from the identity its `nextToken`
//! names ([`PermissionHolder::token`]), and two calls that page over an unchanged
//! workspace see every entry exactly once.
//!
//! Nothing here reads the clock or the request: every function takes the stored map and
//! returns what the operation reports or stores.

use std::collections::BTreeMap;

use crate::ops::types::{
    PermissionEntry, UpdateInstruction, User, ValidationException, ValidationExceptionField,
    USER_TYPE_VALUES,
};

/// `UserType$SSO_USER` ("SSO user"): the value a `User` naming one person carries.
pub const SSO_USER: &str = "SSO_USER";

/// `UserType$SSO_GROUP` ("SSO group"): the value a `User` naming a group carries.
pub const SSO_GROUP: &str = "SSO_GROUP";

/// `UpdateAction$ADD` ("Add permissions").
pub const ADD_ACTION: &str = "ADD";

/// `UpdateAction$REVOKE` ("Revoke permissions").
pub const REVOKE_ACTION: &str = "REVOKE";

/// What separates the two parts of a `ListPermissions` `nextToken`
/// ([`PermissionHolder::token`]).
///
/// A token names the identity the next page starts at, and an identity is a `UserType`
/// and an `SsoId`. The `UserType` values hold no `-`, so the FIRST separator in a token
/// always ends the type and everything after it is the id, whatever the id itself holds.
const TOKEN_SEPARATOR: char = '-';

/// The largest page `ListPermissions` serves, and the page size it uses when the request
/// names no `maxResults`: `ListPermissionsRequest$maxResults` is modelled
/// `@range(min: 1, max: 100)`.
pub const PERMISSION_PAGE_LIMIT: i32 = 100;

/// How many identities one workspace holds a role for before `UpdatePermissions` refuses
/// to store another.
///
/// `UpdateInstructionBatch` is `@length(max: 20)` but `UserList` is unbounded, so a single
/// call could otherwise grow this map without end. Amazon Managed Grafana publishes an
/// adjustable quota on the users and groups of a workspace, and this emulator models
/// neither Service Quotas nor an account's adjustments — so this is the emulator's OWN
/// bound on the store rather than a claim about any account's value, set far above any
/// workflow an emulator serves. Every record it bounds is released with its workspace,
/// which owns it.
pub const PERMISSION_QUOTA: usize = 1_000;

/// One identity that holds a role in a workspace: the `User` of a `PermissionEntry`, as
/// the store keys it.
///
/// The key is the WHOLE identity, type included, because `SsoId` is scoped by the
/// `UserType` it is read with: the same id as a user and as a group are two identities,
/// and each holds its own role.
///
/// `Ord` is what makes a workspace's permissions a totally ordered sequence —
/// by type, then by id — so a page of them can be cut and resumed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PermissionHolder {
    /// One of `UserType`'s values: [`SSO_USER`] or [`SSO_GROUP`].
    pub user_type: String,
    /// The `SsoId` of the user or group.
    pub id: String,
}

impl PermissionHolder {
    /// The identity a request's `User` names.
    pub fn of(user: &User) -> Self {
        Self {
            user_type: user.r#type.clone(),
            id: user.id.clone(),
        }
    }

    /// This identity as the `User` a `PermissionEntry` reports.
    pub fn to_user(&self) -> User {
        User {
            id: self.id.clone(),
            r#type: self.user_type.clone(),
        }
    }

    /// This identity holding `role`, as `ListPermissions` reports it.
    pub fn to_entry(&self, role: &str) -> PermissionEntry {
        PermissionEntry {
            user: self.to_user(),
            role: role.to_string(),
        }
    }

    /// The `nextToken` that resumes a listing AT this identity.
    ///
    /// The token names a position in the order this type defines, so it stays usable when
    /// the identity it names has lost its role meanwhile: the page resumes at the first
    /// identity at or after it.
    pub fn token(&self) -> String {
        format!("{}{TOKEN_SEPARATOR}{}", self.user_type, self.id)
    }

    /// The identity a `nextToken` names, or `None` when the token is not one
    /// [`PermissionHolder::token`] issues.
    ///
    /// "You received this token from a previous `ListPermissions` operation", so the only
    /// tokens the operation accepts are the ones it hands out: a `UserType` value, the
    /// separator, and a non-empty id.
    pub fn from_token(token: &str) -> Option<Self> {
        let (user_type, id) = token.split_once(TOKEN_SEPARATOR)?;
        if !USER_TYPE_VALUES.contains(&user_type) || id.is_empty() {
            return None;
        }
        Some(Self {
            user_type: user_type.to_string(),
            id: id.to_string(),
        })
    }
}

/// WHICH permission records a `ListPermissions` request asks for.
///
/// The three optional members are each a restriction on the identity of an entry, and a
/// request carrying more than one is restricted by all of them: `userType` keeps the
/// entries of that kind of identity ("if you specify `SSO_USER`, then only the
/// permissions of IAM Identity Center users are returned"), `userId` keeps the one USER
/// that matches it, and `groupId` the one GROUP. A request that names none of them is
/// asking for "the roles of all users and groups".
#[derive(Debug, Default, Clone, Copy)]
pub struct PermissionFilter<'a> {
    pub user_type: Option<&'a str>,
    pub user_id: Option<&'a str>,
    pub group_id: Option<&'a str>,
}

impl PermissionFilter<'_> {
    /// Whether the entry of `holder` is one this request asked for.
    pub fn admits(&self, holder: &PermissionHolder) -> bool {
        if self
            .user_type
            .is_some_and(|wanted| wanted != holder.user_type)
        {
            return false;
        }
        if self
            .user_id
            .is_some_and(|wanted| holder.user_type != SSO_USER || holder.id != wanted)
        {
            return false;
        }
        if self
            .group_id
            .is_some_and(|wanted| holder.user_type != SSO_GROUP || holder.id != wanted)
        {
            return false;
        }
        true
    }
}

/// One page of the entries `filter` admits, and the token that resumes after it.
///
/// `resume_at` is the identity the page starts at — the first stored identity at or after
/// it — so an identity whose role was revoked between two pages does not cut the listing
/// short. The token is `Some` only when an admitted entry is left after the page, so the
/// last page of a listing carries none.
pub fn page(
    permissions: &BTreeMap<PermissionHolder, String>,
    filter: &PermissionFilter<'_>,
    resume_at: Option<&PermissionHolder>,
    page_size: usize,
) -> (Vec<PermissionEntry>, Option<String>) {
    let mut entries = Vec::new();
    let mut next_token = None;
    for (holder, role) in permissions {
        if resume_at.is_some_and(|start| holder < start) {
            continue;
        }
        if !filter.admits(holder) {
            continue;
        }
        if entries.len() == page_size {
            next_token = Some(holder.token());
            break;
        }
        entries.push(holder.to_entry(role));
    }
    (entries, next_token)
}

/// Apply one `UpdateInstruction` to a workspace's permissions.
///
/// `ADD` is the role each identity in the instruction holds from then on, replacing the
/// one it held before — an identity has one role, so adding a second is moving it.
/// `REVOKE` takes away the role the instruction NAMES: an identity holding another role
/// keeps it, which is what makes revoking a role an identity does not hold change
/// nothing.
///
/// Instructions are applied in the order the batch carries them, so a batch that names
/// one identity twice leaves the last instruction's outcome.
pub fn apply_instruction(
    permissions: &mut BTreeMap<PermissionHolder, String>,
    instruction: &UpdateInstruction,
) {
    for user in &instruction.users {
        let holder = PermissionHolder::of(user);
        let revoking = instruction.action == REVOKE_ACTION
            && permissions
                .get(&holder)
                .is_some_and(|held| *held == instruction.role);
        if revoking {
            permissions.remove(&holder);
        } else if instruction.action == ADD_ACTION {
            permissions.insert(holder, instruction.role.clone());
        }
    }
}

/// The members a `ListPermissions` request may not carry both of, in the order the
/// operation's input declares them.
///
/// "If you specify a `userId` or a `groupId`, only the roles for that user or group are
/// returned. If you do this, you can specify only one `userId` or one `groupId`" — so a
/// request naming both restricts the listing two ways at once, which is a parameter value
/// the operation cannot honour.
pub const ONE_IDENTITY_MEMBERS: [&str; 2] = ["userId", "groupId"];

/// The sentence a `ValidationException` states for a request that named both a `userId`
/// and a `groupId`, and the field entry for each of the two members.
///
/// `reason` is `FIELD_VALIDATION_FAILED`, the `ValidationExceptionReason` value this
/// service states for a member whose value it could not honour, as every other refusal
/// this crate raises does.
pub fn one_identity_only() -> ValidationException {
    ValidationException {
        message: "You can specify only one userId or one groupId.".to_string(),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(
            ONE_IDENTITY_MEMBERS
                .iter()
                .map(|member| ValidationExceptionField {
                    name: (*member).to_string(),
                    message: "only one of userId and groupId can be specified".to_string(),
                })
                .collect(),
        ),
    }
}

/// The `ValidationException` payload for a batch that would take a workspace past
/// [`PERMISSION_QUOTA`].
///
/// The whole batch is refused and nothing is stored: `updateInstructionBatch` is the
/// member whose value could not be honoured, and the message states the bound it would
/// cross so a caller can tell this refusal from a malformed instruction.
pub fn permission_quota_reached(workspace_id: &str, requested: usize) -> ValidationException {
    ValidationException {
        message: format!(
            "workspace {workspace_id} holds roles for at most {PERMISSION_QUOTA} users and \
             groups; this batch would take it to {requested}"
        ),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "updateInstructionBatch".to_string(),
            message: format!(
                "would take the workspace past {PERMISSION_QUOTA} users and groups with a role"
            ),
        }]),
    }
}

/// The `ValidationException` payload for a `nextToken` that is not one `ListPermissions`
/// issues ([`PermissionHolder::token`]).
pub fn not_a_permission_token(token: &str) -> ValidationException {
    ValidationException {
        message: format!("nextToken {token:?} is not a token returned by ListPermissions"),
        reason: "FIELD_VALIDATION_FAILED".to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: "nextToken".to_string(),
            message: "must be a token returned by a previous ListPermissions call".to_string(),
        }]),
    }
}
