// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for the account's own Amazon SES Virtual Deliverability Manager
//! configuration and what `Fn::GetAtt` reads off it — one concern of [`super`], carried here so
//! that file stays inside the line bound this project holds a file to.
//!
//! `PutAccountVdmAttributes` takes the configuration and NO identifier at all, and `GetAccount`
//! answers it the same way — so the configuration is the SINGLETON of the account the call was
//! signed for, and the account is what names one. That is why the type publishes a single
//! read-only `VdmAttributesResourceId` rather than a name property: a declaration of the type
//! asks for the account's own configuration, and a second declaration of it in the same account
//! names the same configuration rather than a second one.
//!
//! The identifier is `VdmAttributes_for_<account id>`, the form the type's own provider assigns
//! — the fixed text with the account the configuration belongs to in it — so it is computed from
//! the one account this emulator mints rather than generated per stack, and the physical id a
//! `Ref` resolves to is that identifier.

use super::*;

/// The fixed text the identifier of an account's VDM configuration is built from, which the
/// account the configuration belongs to follows.
const VDM_ATTRIBUTES_RESOURCE_ID_PREFIX: &str = "VdmAttributes_for_";

/// The one read-only property the type publishes, which carries that identifier, lives beside
/// the arms that provision the type
/// ([`crate::state::provisioner::ses_v2_resources::VDM_ATTRIBUTES_RESOURCE_ID_ATTRIBUTE`]).
use crate::state::provisioner::ses_v2_resources::VDM_ATTRIBUTES_RESOURCE_ID_ATTRIBUTE;

/// What `Ref` returns for the account's VDM configuration, and what `Fn::GetAtt` reads off it.
///
/// `attributes` is the map the caller is building for the resource, so this adds to the one map
/// every row of the table adds to.
pub(super) fn vdm_attributes_return_values(
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let identity = format!(
        "{VDM_ATTRIBUTES_RESOURCE_ID_PREFIX}{}",
        ::emulator_server::emulator_account_id()
    );
    attributes.insert(
        VDM_ATTRIBUTES_RESOURCE_ID_ATTRIBUTE.to_string(),
        identity.clone(),
    );
    (identity, attributes)
}
