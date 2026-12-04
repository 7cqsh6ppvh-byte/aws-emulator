// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for the account's own autoshift observer notification status and what
//! `Fn::GetAtt` reads off it — one concern of [`super`], carried here so that file stays
//! inside the line bound this project holds a file to.
//!
//! `UpdateAutoshiftObserverNotificationStatus` takes the status and NO identifier at all, and
//! `GetAutoshiftObserverNotificationStatus` answers it the same way — so the setting is the
//! singleton of the account and Region the call was signed for, and those two are what name
//! one. That pair is the type's primary identifier
//! ([`crate::state::template::composite_identity_properties`]), which is what its `Ref`
//! resolves to and what it publishes as its two read-only properties; both are values these
//! naming rules compute — the one account this emulator mints and the Region the stack
//! belongs to — rather than values ARC assigns, so a second declaration of the type in the
//! same account and Region names the same resource.
//!
//! (The zonal autoshift configuration beside it needs no row: its identity is the
//! `ResourceIdentifier` the declaration states, which the naming rules already read as its
//! physical id, and the type publishes no `Fn::GetAtt` attribute of its own.)

use super::*;

/// What `Ref` returns for the account's notification status, and what `Fn::GetAtt` reads off
/// it.
///
/// `attributes` is the map the caller is building for the resource, so this adds to the one
/// map every row of the table adds to.
pub(super) fn observer_notification_status_return_values(
    region: &str,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let account_id = ::emulator_server::emulator_account_id().to_string();
    let identity = format!("{account_id}{COMPOSITE_IDENTITY_SEPARATOR}{region}");
    attributes.insert(
        crate::state::provisioner::arc_zonal_shift::ACCOUNT_ID_ATTRIBUTE.to_string(),
        account_id,
    );
    attributes.insert(
        crate::state::provisioner::arc_zonal_shift::REGION_ATTRIBUTE.to_string(),
        region.to_string(),
    );
    (identity, attributes)
}
