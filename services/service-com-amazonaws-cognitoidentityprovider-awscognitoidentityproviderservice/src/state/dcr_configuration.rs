// SPDX-License-Identifier: CC0-1.0

//! The dynamic client registration configuration a user pool holds: what a write
//! that carries one stores, and the value each member it leaves out takes.

use super::*;

/// The `EnableStatus` a configuration that names none is stored with: "If you
/// provide a dynamic client registration configuration without this value,
/// Amazon Cognito turns dynamic client registration on"
/// (`DcrConfigurationType.EnableStatus`, this service's model), and `StatusType`
/// is `Enabled | Disabled` (`smithy_query(query="shape",shape="StatusType")`).
pub const DCR_ENABLED_STATUS: &str = "Enabled";

/// The grant types AUTHENTICATED registration permits for a configuration that
/// names none: "If you don't set this value, authenticated registration permits
/// the `code` and `client_credentials` grant types"
/// (`DcrConfigurationType.AuthenticatedGrantTypes`), in the order that sentence
/// names them.
pub const DEFAULT_AUTHENTICATED_DCR_GRANT_TYPES: &[&str] = &["code", "client_credentials"];

/// The grant types OPEN registration permits for a configuration that names
/// none: "If you don't set this value, open registration permits only the
/// `code` grant type" (`DcrConfigurationType.OpenDcrGrantTypes`).
pub const DEFAULT_OPEN_DCR_GRANT_TYPES: &[&str] = &["code"];

/// The `DcrConfiguration` a pool is STORED with when a write carries
/// `requested`: the members it names, and the documented default of every member
/// it leaves out.
///
/// "Members that you omit revert to their default values, and an omitted
/// `EnableStatus` turns dynamic client registration on"
/// (`UpdateUserPool.DcrConfiguration`, this service's model), so a write that
/// carries a configuration at all is stored with a complete one and every later
/// read reports what registration the pool actually admits. `AllowedScopes` has
/// no default set — "If you don't set this value, registered app clients can
/// request only the OIDC scopes" — so an omitted one stays absent.
///
/// Every member is taken from `requested` by moving the value it holds or, where
/// it holds none, the constant above: nothing here indexes, unwraps or computes
/// over a value the request carried, so no request can make this fail.
pub fn effective_dcr_configuration(requested: DcrConfigurationType) -> DcrConfigurationType {
    DcrConfigurationType {
        enable_status: Some(
            requested
                .enable_status
                .unwrap_or_else(|| DCR_ENABLED_STATUS.to_string()),
        ),
        // `OpenDcrEnabled` carries the model's own `@default` of `false`, so a
        // configuration that names none is stored with open registration off.
        open_dcr_enabled: requested.open_dcr_enabled,
        authenticated_grant_types: Some(
            requested
                .authenticated_grant_types
                .unwrap_or_else(|| owned(DEFAULT_AUTHENTICATED_DCR_GRANT_TYPES)),
        ),
        open_dcr_grant_types: Some(
            requested
                .open_dcr_grant_types
                .unwrap_or_else(|| owned(DEFAULT_OPEN_DCR_GRANT_TYPES)),
        ),
        allowed_scopes: requested.allowed_scopes,
    }
}

/// A default value list as the wire collection it is reported as.
fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}
