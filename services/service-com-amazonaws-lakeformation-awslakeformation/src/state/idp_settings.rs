// SPDX-License-Identifier: CC0-1.0

//! The IdP settings of a Data Catalog: what a write LEAVES stored, and the defaults a
//! catalog that has none is under.
//!
//! `DataLakeSettings$IdpSettings` holds "settings for a session with a propagated identity
//! from an external IdP", and it is the one member of that structure a write does not
//! REPLACE: "if you omit `IdpSettings` from a `PutDataLakeSettings` request, Lake Formation
//! preserves your stored IdP settings" and, within it, "you can update the fields
//! independently with `PutDataLakeSettings`. If you omit a field, Lake Formation preserves
//! its stored value" (`smithy_query(query="doc",shape="IdpSettings")`). So a write MERGES
//! this member onto what is stored ([`merged_idp_settings`]) while replacing everything
//! around it.
//!
//! A catalog nothing has written them for has none at all — "if you have not stored IdP
//! settings, `GetDataLakeSettings` omits `IdpSettings`" — and is under the defaults that
//! documentation names, which is what [`use_iam_role_grants`] answers for it.

use super::*;

use crate::ops::types::IdpSettings;

/// Whether Lake Formation weighs the permissions of a session's IAM role when it authorizes
/// a session with a propagated identity, where nothing has set the flag.
///
/// From the model, not chosen: "`true` (default) - Lake Formation combines applicable
/// permissions for the session's IAM role with permissions applicable to the propagated
/// identity" (`smithy_query(query="doc",shape="IdpSettings",member="UseIAMRoleGrants")`),
/// and a catalog with no stored IdP settings "uses an empty `Scope` and `true` for
/// `UseIAMRoleGrants` as defaults" (`smithy_query(query="doc",shape="IdpSettings")`).
pub const DEFAULT_USE_IAM_ROLE_GRANTS: bool = true;

/// Whether `settings` weigh the permissions of a session's IAM role: the flag they carry,
/// else [`DEFAULT_USE_IAM_ROLE_GRANTS`].
pub fn use_iam_role_grants(settings: &DataLakeSettings) -> bool {
    settings
        .idp_settings
        .as_ref()
        .and_then(|idp| idp.use_iam_role_grants)
        .unwrap_or(DEFAULT_USE_IAM_ROLE_GRANTS)
}

/// The IdP settings a write leaves stored: `requested` merged onto `stored`, field by field.
///
/// A write that names no `IdpSettings` at all preserves the stored ones, and one that names
/// the structure preserves each field it omits — "to replace the stored scope, supply a list
/// in `PutDataLakeSettings`. To preserve the stored scope, omit `Scope`. To clear the scope,
/// supply an empty list."
/// (`smithy_query(query="doc",shape="IdpSettings",member="Scope")`), so an EMPTY list is a
/// value that replaces rather than an omission.
pub fn merged_idp_settings(
    stored: Option<&IdpSettings>,
    requested: Option<&IdpSettings>,
) -> Option<IdpSettings> {
    let Some(requested) = requested else {
        return stored.cloned();
    };
    Some(IdpSettings {
        scope: requested
            .scope
            .clone()
            .or_else(|| stored.and_then(|stored| stored.scope.clone())),
        use_iam_role_grants: requested
            .use_iam_role_grants
            .or_else(|| stored.and_then(|stored| stored.use_iam_role_grants)),
    })
}

/// `Ok(())` when `settings` are IdP settings the service can store, else why they are not —
/// the message of the modelled `InvalidInputException` `PutDataLakeSettings` answers with.
///
/// One rule the model states in prose: every scope entry identifies an account, an
/// organization or an organizational unit — "each `DataLakePrincipalIdentifier` must contain
/// one of the following: An Amazon Web Services account ID …; An organization ARN …; An
/// organizational unit (OU) ARN"
/// (`smithy_query(query="doc",shape="IdpSettings",member="Scope")`) — so an identifier that
/// is neither an account id nor an ARN names none of them, and draws this service's ARN
/// reader's own refusal ([`invalid_arn`]) carrying the value the request wrote, the same
/// voice a designated administrator that is not an ARN is refused in. How many entries the
/// list may carry is modelled (`len 0..100`) and refused at the request boundary.
pub fn validate_idp_settings(settings: &IdpSettings) -> Result<(), String> {
    for entry in settings.scope.iter().flatten() {
        let identifier = entry
            .data_lake_principal_identifier
            .as_deref()
            .unwrap_or_default();
        if !identifier.starts_with(ARN_PREFIX) && !::service_common::arn::is_account_id(identifier)
        {
            return Err(invalid_arn(identifier));
        }
    }
    Ok(())
}
