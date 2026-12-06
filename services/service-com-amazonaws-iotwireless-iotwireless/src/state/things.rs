// SPDX-License-Identifier: CC0-1.0

//! The AWS IoT THING a wireless resource is associated with: what a request's `ThingArn`
//! resolves to, and the sentence an association naming one that does not exist is refused
//! with.
//!
//! # The rule
//!
//! A `ThingArn` names "the thing to associate with the wireless device"
//! (`AssociateWirelessDeviceWithThing$ThingArn`), and that record belongs to the AWS IoT
//! control plane rather than to this service: nothing here registers a thing, and an
//! association stored against a thing nobody created would name a resource this account does
//! not hold. So an association is accepted only where that plane HOLDS the thing the request
//! names, and refused with the modelled 404 otherwise ([`thing_not_found`]).
//!
//! # What establishes what
//!
//! The question is put to the component that HOLDS the answer, over the emulator's in-process
//! callback (which opens no socket and reaches nothing outside this process), through this
//! workspace's one reading of a `ThingArn` and of that plane's answer about it
//! ([`::service_common::iot_thing_registry`]). Nothing here decides it itself.
//!
//! Only what was ANSWERED refuses an association: an IoT control plane that is not there to
//! ask establishes NOTHING, so the association is accepted — refusing on evidence this
//! emulator does not have would deny an association AWS permits. A value that names no thing
//! at all is the other way round, and is refused: no thing of that name exists to associate
//! with, because the request spells none.

use super::*;

/// The thing `thing_arn` names, as the name this service stores and reports for it
/// (`GetWirelessDevice$ThingName`), or the modelled 404 for a thing the AWS IoT registry does
/// not hold.
///
/// `request_region` is the Region the request was signed for, used only when the ARN names
/// none of its own.
///
/// Call it with NO store guard held — it awaits.
pub async fn resolve_thing_name(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    request_region: &str,
    thing_arn: &str,
) -> Result<String, ResourceNotFoundException> {
    // A value that names no thing of that plane — not an `iot` thing ARN, or a name outside
    // the IoT family's own `ThingName` grammar — spells no existing thing, and no reader of
    // that plane addresses it either.
    let Some(thing_name) = ::service_common::iot_thing_registry::thing_name_of_arn(thing_arn)
    else {
        return Err(thing_not_found());
    };
    // The record lives in the Region its own ARN names; a value whose Region field names no
    // endpoint falls back to the request's Region, and this service's default answers for a
    // request that names none.
    let region = ::service_common::iot_thing_registry::registry_region(thing_arn, request_region)
        .unwrap_or(DEFAULT_REGION);
    if ::service_common::iot_thing_registry::thing_is_absent(ctx.callback(), region, thing_name)
        .await
    {
        return Err(thing_not_found());
    }
    Ok(thing_name.to_string())
}
