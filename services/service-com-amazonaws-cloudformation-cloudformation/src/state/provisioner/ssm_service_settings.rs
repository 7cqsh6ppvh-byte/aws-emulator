// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arm of an AWS Systems Manager SERVICE SETTING: the account-level
//! setting an `AWS::SSM::ServiceSetting` puts in force. One file of [`super`]'s per-type arms,
//! dispatched to by its `Provisioner`.
//!
//! ## What the type is
//!
//! A service setting is not a resource anything CREATES: "services map a `SettingId` object to
//! a setting value. Amazon Web Services services teams define the default value for a
//! `SettingId`. You can't create a new `SettingId`, but you can overwrite the default value"
//! (`ServiceSetting`). So the type's three arms are the three calls that service publishes for
//! one:
//!
//! * the CREATE is `UpdateServiceSetting` — the call that overwrites the default value — and a
//!   `SettingId` no service team provisions is refused `ServiceSettingNotFound` by that
//!   service, which fails the resource;
//! * a CHANGED declaration is the same call again;
//! * the DELETE is `ResetServiceSetting`, which "resets the service setting for the account to
//!   the default value as provisioned by the Amazon Web Services service team" — taking the
//!   account back to where it was before the stack put the setting in force, which is what
//!   deleting this resource means.
//!
//! The setting's identity is the `SettingId` the declaration states — the handle every call of
//! that service on a setting takes — so the type's `Id` property IS this resource's physical
//! id (`template::declared_name_property` names it) and nothing of that identifier is Systems
//! Manager's to mint
//! (`smithy_query(operation="UpdateServiceSetting,GetServiceSetting,ResetServiceSetting",
//! model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/\
//! com-amazonaws-ssm-amazonssm.json")`).

use super::*;

/// The resource type this module provisions.
pub(in crate::state) const SSM_SERVICE_SETTING: &str = "AWS::SSM::ServiceSetting";

/// The property that carries the setting's id, which is this resource's identity, and the one
/// that carries the value put in force.
pub(in crate::state) const SETTING_ID_PROPERTY: &str = "Id";
const SETTING_VALUE_PROPERTY: &str = "Value";

/// The Systems Manager operations this module asks for, by name: the one that overwrites a
/// setting's value, the one that reads it back and the one that puts the service team's own
/// default back.
///
/// Named rather than spelled at each call because the provider REPORTS which of them was
/// refused ([`handler_refusal`]), so the name in the report and the name in the
/// `X-Amz-Target` cannot drift apart.
const UPDATE_SERVICE_SETTING: &str = "UpdateServiceSetting";
const GET_SERVICE_SETTING: &str = "GetServiceSetting";
const RESET_SERVICE_SETTING: &str = "ResetServiceSetting";

/// The members those calls take, and the ones the read answers the setting under.
const SETTING_ID: &str = "SettingId";
const SETTING_VALUE: &str = "SettingValue";
const SERVICE_SETTING: &str = "ServiceSetting";

/// The error code Systems Manager answers for a `SettingId` no service team provisions
/// (`ServiceSettingNotFound`: "the specified service setting wasn't found" — the modelled
/// refusal of all three calls).
const SERVICE_SETTING_NOT_FOUND: &str = "ServiceSettingNotFound";

/// Put the value an `AWS::SSM::ServiceSetting` declares in force for the setting its `Id`
/// names, so a client that deployed the stack and then calls `ssm get-service-setting` for
/// that id reads the declared value rather than the service team's default.
///
/// A setting id that service holds nothing for is its own refusal
/// ([`SERVICE_SETTING_NOT_FOUND`]), reported as the failure of this resource: a stack that
/// reported the resource created would be claiming a setting is in force that no service team
/// publishes.
pub(super) async fn create_ssm_service_setting(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    apply_setting(
        ctx,
        region,
        &resource.physical_resource_id,
        &resource.properties,
    )
    .await
}

/// Apply a CHANGED declaration to the setting the stack put in force, through the same
/// `UpdateServiceSetting`: the setting is identified by its id, and the id is this resource's
/// physical id, so a changed value reaches that service as a new value for the same setting.
pub(super) async fn update_ssm_service_setting(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    apply_setting(ctx, region, &resource.physical_resource_id, declared).await
}

/// Take the setting back to the value the service team provisions, through
/// `ResetServiceSetting` — "resets the service setting for the account to the default value as
/// provisioned by the Amazon Web Services service team".
///
/// A setting id that service holds nothing for is already in the state the delete asks for,
/// judged on the CODE and never on a message that carries the request's own values.
pub(super) async fn delete_ssm_service_setting(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ SETTING_ID: physical_resource_id });
    match call_ssm(ctx, region, RESET_SERVICE_SETTING, &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == SERVICE_SETTING_NOT_FOUND => Ok(()),
        Err(refusal) => Err(handler_refusal(RESET_SERVICE_SETTING, refusal)),
    }
}

/// The setting's configuration as Systems Manager reports it, for drift detection: the id and
/// the value `GetServiceSetting` answers for this resource's physical id, under the property
/// names the type declares. One that service holds nothing for reports as deleted (`None`).
pub(super) async fn describe_ssm_service_setting(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ SETTING_ID: physical_resource_id });
    match call_ssm(ctx, region, GET_SERVICE_SETTING, &request).await {
        Ok(answer) => Ok(Some(reported_as_properties(
            &reported_member(&answer, SERVICE_SETTING),
            &[
                (SETTING_ID_PROPERTY, SETTING_ID),
                (SETTING_VALUE_PROPERTY, SETTING_VALUE),
            ],
        ))),
        Err(refusal) if refusal.code == SERVICE_SETTING_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The one call both the create and the update make: the declared value put in force for the
/// setting this resource is known by.
///
/// The value travels as the TEXT that member takes (`UpdateServiceSetting$SettingValue`), and
/// a declaration stating none states no value at all — which is a request that service
/// refuses, reported as its own refusal rather than as a call this provider guessed at.
async fn apply_setting(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    setting_id: &str,
    properties: &Value,
) -> Result<Created, Refusal> {
    let mut request = Map::new();
    request.insert(SETTING_ID.to_string(), Value::String(setting_id.to_string()));
    if let Some(value) = properties
        .get(SETTING_VALUE_PROPERTY)
        .filter(|value| !value.is_null())
    {
        request.insert(SETTING_VALUE.to_string(), value.clone());
    }
    call_ssm(
        ctx,
        region,
        UPDATE_SERVICE_SETTING,
        &Value::Object(request),
    )
    .await
    .map_err(|refusal| handler_refusal(UPDATE_SERVICE_SETTING, refusal))?;
    Ok(Created::default())
}
