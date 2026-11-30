// SPDX-License-Identifier: CC0-1.0

//! The identity federation settings Amazon Redshift applies when a trusted
//! identity propagation (TIP) token for an IAM federated user logs on: the
//! ACCOUNT's, which `ModifyAccountAttributes` sets and `DescribeAccountAttributes`
//! reports, and each CLUSTER's, which is the account's unless that cluster
//! overrides it.
//!
//! One rule for both halves of the configuration, so the account read, the
//! account write, the cluster writes and the cluster reads cannot report one
//! cluster's federation differently.

use super::*;

/// The identity federation mode an account has until a `ModifyAccountAttributes`
/// sets another.
///
/// Source: `smithy_query(query="doc", shape="AccountIdentityFederation",
/// member="Mode")` — "Default: `DEFAULT`".
pub const DEFAULT_IDENTITY_FEDERATION_MODE: &str = "DEFAULT";

/// The account-level identity configuration of an account nobody has written:
/// the default mode, and NO system-defined role an identity provider group may
/// grant.
///
/// Source for the empty list: `smithy_query(query="doc",
/// shape="AccountSystemRolesFederation", member="Roles")` — "An empty list means
/// no system-defined roles" — so an account that has set none reports the list
/// with nothing in it rather than no list at all, which is what makes the
/// setting readable before anything has written it.
pub fn default_account_identity_configuration() -> AccountIdentityConfiguration {
    AccountIdentityConfiguration {
        identity_federation: Some(AccountIdentityFederation {
            mode: DEFAULT_IDENTITY_FEDERATION_MODE.to_string(),
        }),
        system_roles_federation: Some(AccountSystemRolesFederation {
            roles: Some(Vec::new()),
        }),
    }
}

/// The identity federation MODE the account is configured with.
pub fn account_identity_federation_mode(account: &AccountIdentityConfiguration) -> String {
    account
        .identity_federation
        .as_ref()
        .map(|federation| federation.mode.clone())
        .unwrap_or_else(|| DEFAULT_IDENTITY_FEDERATION_MODE.to_string())
}

/// The system-defined roles an identity provider group may grant, as the account
/// is configured.
///
/// BOUNDED by the model, which is what makes this safe to copy onto every record
/// that inherits it: `smithy_query(query="shape", shape="SystemRoleNameList")`
/// declares `@length(min: 0, max: 20)` on the list and its member targets
/// `SystemRoleName`, which declares `@length(min: 1, max: 64)` — so the
/// framework's validating walk refuses a longer list, and a longer name, before
/// any handler of this service runs, and what is held here is at most twenty
/// names of at most sixty-four characters.
pub fn account_system_roles(account: &AccountIdentityConfiguration) -> Vec<String> {
    account
        .system_roles_federation
        .as_ref()
        .and_then(|federation| federation.roles.clone())
        .unwrap_or_default()
}

/// Apply to the account's identity configuration what one
/// `ModifyAccountAttributes` asked of it.
///
/// A modify speaks about the settings it carries and leaves every other one
/// exactly as it stands — "Modifies the account-level settings … Account-level
/// settings are the default for provisioned clusters and Redshift Serverless
/// namespaces in the Region that don't override them"
/// (`smithy_query(query="doc", operation="ModifyAccountAttributes")`), so a
/// request that names only the federation mode cannot silently drop the roles
/// the account already allows. A setting the request DOES carry replaces the one
/// held, whole: the roles are one list, so a request carrying an empty one takes
/// every system-defined role away.
pub fn apply_account_identity_configuration(
    current: &mut AccountIdentityConfiguration,
    requested: Option<&AccountIdentityConfiguration>,
) {
    let Some(requested) = requested else { return };
    if let Some(federation) = requested.identity_federation.as_ref() {
        current.identity_federation = Some(AccountIdentityFederation {
            mode: federation.mode.clone(),
        });
    }
    if let Some(federation) = requested.system_roles_federation.as_ref() {
        current.system_roles_federation = Some(AccountSystemRolesFederation {
            roles: Some(federation.roles.clone().unwrap_or_default()),
        });
    }
}

/// What a cluster reports for `Cluster$IdentityConfiguration`: each half of the
/// configuration with the value in force for this cluster and whether that value
/// is the ACCOUNT's.
///
/// The rule: an account-level setting "is the default for provisioned clusters …
/// in the Region that don't override them" (`smithy_query(query="doc",
/// shape="AccountIdentityConfiguration")`), and `Inherited` is "whether the …
/// setting is inherited from the account. If `false`, the account-level setting
/// is overridden for this cluster" (`smithy_query(query="doc",
/// shape="IdentityFederationSetting", member="Inherited")`). So each half is
/// INHERITED until a request overrides it, an inherited half reports whatever the
/// account now says, and an overridden half keeps the cluster's own value until a
/// later request changes it or hands it back to the account.
///
/// `current` is the configuration the cluster reports as it stands — `None` for
/// the cluster a create or a restore is minting, which has nothing of its own yet
/// — and `requested` is the `IdentityConfiguration` the call carries, if any. The
/// two halves are decided separately, because a request may override one and
/// leave the other inherited.
pub fn cluster_identity_configuration(
    account: &AccountIdentityConfiguration,
    current: Option<&IdentityConfiguration>,
    requested: Option<&IdentityConfiguration>,
) -> IdentityConfiguration {
    // The federation MODE: the override this cluster already carries, moved by a
    // request that speaks about it.
    let held = current
        .and_then(|held| held.identity_federation.as_ref())
        .filter(|setting| setting.inherited == Some(false))
        .and_then(|setting| setting.mode.clone());
    let mode_override = match requested.and_then(|asked| asked.identity_federation.as_ref()) {
        // Asking for the setting to be inherited hands it back to the account,
        // whatever this cluster held.
        Some(setting) if setting.inherited == Some(true) => None,
        // A mode names this cluster's own value, which overrides the account's.
        Some(setting) if setting.mode.is_some() => setting.mode.clone(),
        // A half that names neither says nothing about this cluster.
        _ => held,
    };

    // The system-defined ROLES, decided the same way.
    let held = current
        .and_then(|held| held.system_roles_federation.as_ref())
        .filter(|setting| setting.inherited == Some(false))
        .and_then(|setting| setting.roles.clone());
    let roles_override = match requested.and_then(|asked| asked.system_roles_federation.as_ref()) {
        Some(setting) if setting.inherited == Some(true) => None,
        Some(setting) if setting.roles.is_some() => setting.roles.clone(),
        _ => held,
    };

    IdentityConfiguration {
        identity_federation: Some(IdentityFederationSetting {
            inherited: Some(mode_override.is_none()),
            mode: Some(
                mode_override.unwrap_or_else(|| account_identity_federation_mode(account)),
            ),
        }),
        system_roles_federation: Some(SystemRolesFederationSetting {
            inherited: Some(roles_override.is_none()),
            roles: Some(roles_override.unwrap_or_else(|| account_system_roles(account))),
        }),
    }
}

impl ComAmazonawsRedshiftRedshiftserviceversion20121201State {
    /// Set the account's identity configuration to what one
    /// `ModifyAccountAttributes` asked for, and report what the account is
    /// configured with afterwards.
    ///
    /// The change reaches every cluster that INHERITS the setting it moved,
    /// because an inherited setting IS the account's: a cluster that overrode a
    /// half keeps its own value for that half, and the clusters that did not
    /// report the new one from this call onwards. That is the whole of what a
    /// cluster's federation is decided from, so no read has to recompute it.
    ///
    /// What the copy costs is bounded on both sides: the role list is held to the
    /// model's twenty entries of sixty-four characters (see
    /// [`account_system_roles`]) and the store holds at most [`CLUSTER_QUOTA`]
    /// clusters, so this adds a bounded amount to a bounded number of records.
    pub fn set_account_identity_configuration(
        &mut self,
        requested: Option<&AccountIdentityConfiguration>,
    ) -> AccountIdentityConfiguration {
        apply_account_identity_configuration(&mut self.account_identity_configuration, requested);
        let account = self.account_identity_configuration.clone();
        for stored in &mut self.clusters {
            stored.cluster.identity_configuration = Some(cluster_identity_configuration(
                &account,
                stored.cluster.identity_configuration.as_ref(),
                None,
            ));
        }
        account
    }
}
