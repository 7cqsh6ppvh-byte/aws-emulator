// SPDX-License-Identifier: CC0-1.0

//! The PRE-PROVISIONING HOOK of a provisioning template: the function AWS IoT asks before it
//! provisions a device, and what its answer decides.
//!
//! A provisioning template may carry a hook (`CreateProvisioningTemplate$preProvisioningHook`,
//! "the ARN of the target function" — "only Lambda functions are currently supported"), and a
//! template that carries one admits nothing on its own: the fleet-provisioning request is
//! handed to that function first, and the device is provisioned ONLY when the function answers
//! that provisioning is allowed. So the hook is the account's admission control on fleet
//! provisioning — a device holding a certificate still provisions nothing the hook did not
//! allow — and it also SHAPES what is provisioned: the overrides its answer carries join the
//! parameter values the template is rendered with, which is how a template's own properties are
//! built from values the device never sent.
//!
//! The event carries what the request established about the device: the certificate it proved
//! ownership of and that certificate's PEM, the template being carried out, and the parameters
//! the request supplied — so a function decides on the request rather than on anything this
//! emulator invented. ONE certificate is observable here: the broker's wire carries no
//! client-certificate identity, so which certificate a device's session authenticated with is
//! not something this exchange can read, and the certificate the request's ownership token
//! proves is what both certificate members report.
//!
//! The invocation is this service's own hop into AWS Lambda, made exactly as every other half
//! of this service makes one: the in-process client
//! ([`super::super::custom_authorizer::lambda_client_over`]), admitted by the FUNCTION's own
//! resource-based policy for this service principal narrowed by the invoking TEMPLATE's ARN
//! ([`super::super::lambda_invoke_grant`]), and bounded by the same ceiling a custom
//! authorizer's function is given. The transport is all the exchange lends it: a device
//! publishing on the broker's wire serves no request of this service's, so there is no caller
//! and no credential of a caller's, and this service's own identity stands in for neither.
//! Nothing is provisioned for a hook that could not be asked or that answered nothing readable:
//! a verdict nobody gave is never read as an allow.

use ::std::collections::HashMap;

use ::serde_json::{json, Map, Value};

use super::super::custom_authorizer::{
    lambda_client_over, INVOCATION_CEILING, LAMBDA_ARN_NAMESPACE,
};
use super::super::lambda_invoke_grant::{invocation_grant_over, InvocationGrant};
use crate::ops::types::ProvisioningHook;

/// The members of the event the hook is invoked with: the certificate the device holds and its
/// PEM, the template being carried out, and the parameters the request supplied.
const CLAIM_CERTIFICATE_ID_MEMBER: &str = "claimCertificateId";
/// See [`CLAIM_CERTIFICATE_ID_MEMBER`].
const CERTIFICATE_ID_MEMBER: &str = "certificateId";
/// See [`CLAIM_CERTIFICATE_ID_MEMBER`].
const CERTIFICATE_PEM_MEMBER: &str = "certificatePem";
/// See [`CLAIM_CERTIFICATE_ID_MEMBER`].
const TEMPLATE_ARN_MEMBER: &str = "templateArn";
/// See [`CLAIM_CERTIFICATE_ID_MEMBER`].
const PARAMETERS_MEMBER: &str = "parameters";

/// The member of the hook's answer that decides whether the device is provisioned at all.
const ALLOW_PROVISIONING_MEMBER: &str = "allowProvisioning";

/// The member of the hook's answer that carries the parameter values it supplies, which join
/// the ones the request sent.
const PARAMETER_OVERRIDES_MEMBER: &str = "parameterOverrides";

/// What the hook answered about one fleet-provisioning request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAnswer {
    /// Provisioning is allowed, with the parameter values the answer supplied — empty for an
    /// answer that supplied none.
    Allowed(HashMap<String, String>),
    /// The hook did not allow provisioning, so nothing is provisioned.
    Denied,
}

/// The event one invocation of the hook carries.
///
/// `parameters` is the map the request supplied, as text, so what the function reads under each
/// name is what the template would be rendered with.
#[must_use]
pub fn hook_event(
    certificate_id: &str,
    certificate_pem: Option<&str>,
    template_arn: &str,
    parameters: &HashMap<String, String>,
) -> Value {
    let supplied: Map<String, Value> = parameters
        .iter()
        .map(|(name, value)| (name.clone(), Value::String(value.clone())))
        .collect();
    let mut event = Map::new();
    // One certificate is observable on this exchange (see the module docs), so the id the
    // ownership token proves is what both members carry.
    event.insert(
        CLAIM_CERTIFICATE_ID_MEMBER.to_string(),
        json!(certificate_id),
    );
    event.insert(CERTIFICATE_ID_MEMBER.to_string(), json!(certificate_id));
    if let Some(certificate_pem) = certificate_pem {
        event.insert(CERTIFICATE_PEM_MEMBER.to_string(), json!(certificate_pem));
    }
    event.insert(TEMPLATE_ARN_MEMBER.to_string(), json!(template_arn));
    event.insert(PARAMETERS_MEMBER.to_string(), Value::Object(supplied));
    Value::Object(event)
}

/// How this service states that the hook a template names could not be asked, so no verdict
/// exists: the function refused the invocation, nothing answered it, or what it answered is no
/// verdict at all.
///
/// The fixed text is this failure class's and the variable part is what Lambda or the function
/// said, so a template owner reads which half of the hop is at fault.
#[must_use]
pub fn unasked_hook_message(target_arn: &str, detail: &str) -> String {
    format!("The pre-provisioning hook {target_arn} answered no verdict: {detail}")
}

/// Ask the template's hook about one request and read the verdict back.
///
/// `callback` is the TRANSPORT the hop rides and nothing else: this exchange serves no request
/// of this service's, so there is no caller and no credential of a caller's, and the emulator's
/// own identity stands in for none — what admits the invocation is the FUNCTION's resource
/// policy for this service principal, narrowed by the invoking template's ARN.
///
/// `Err` is the hook answering NO verdict — an invocation the function's policy does not admit,
/// an invocation nothing answered, a function that failed, or a payload that carries no
/// `allowProvisioning` this service can read. None of those is an allow, and none of them is a
/// denial the device caused either, so each is reported as the failure it is and the caller
/// provisions nothing.
///
/// Call it with this service's state lock RELEASED: nothing here reads or writes that store,
/// and holding the lock across the hop would make every other request of this service wait on
/// the function.
pub async fn hook_answer(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    request_region: &str,
    hook: &ProvisioningHook,
    template_arn: &str,
    event: &Value,
) -> Result<HookAnswer, String> {
    let target_arn = hook.target_arn.as_str();
    // The invocation is made as this service's own principal, so the FUNCTION's resource-based
    // policy is what admits it, narrowed by the invoking template's ARN. One a policy admits
    // nothing is never made.
    if invocation_grant_over(callback, request_region, target_arn, template_arn).await
        == InvocationGrant::Denied
    {
        return Err(unasked_hook_message(
            target_arn,
            "the function's resource policy admits no invocation of it for this template",
        ));
    }
    let Some(region) = ::service_common::arn::region_of(target_arn, LAMBDA_ARN_NAMESPACE)
        .or_else(|| ::service_common::arn::region_label(request_region))
    else {
        // The Region ends up in the endpoint URL's AUTHORITY the in-process client is
        // addressed by, so a value that is no Region LABEL addresses nothing: nothing is
        // asked, and no verdict is read.
        return Err(unasked_hook_message(
            target_arn,
            "it names no Region the function could be reached in",
        ));
    };
    let invocation = lambda_client_over(callback, region)
        .invoke()
        .function_name(target_arn)
        // Synchronous: the verdict IS what the function returns, so there is nothing to
        // provision on until it has returned.
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(
            event.to_string().into_bytes(),
        ))
        .send();
    let Ok(answered) = ::tokio::time::timeout(INVOCATION_CEILING, invocation).await else {
        return Err(unasked_hook_message(
            target_arn,
            "the invocation was never answered",
        ));
    };
    let output = match answered {
        Ok(output) => output,
        Err(error) => {
            return Err(unasked_hook_message(
                target_arn,
                ::aws_smithy_types::error::metadata::ProvideErrorMetadata::code(&error)
                    .unwrap_or("the invocation was refused"),
            ))
        }
    };
    // "FunctionError: if present, indicates that an error occurred during function execution"
    // (Lambda's `Invoke` model), so a function that failed answered no verdict either.
    if let Some(function_error) = output.function_error() {
        return Err(unasked_hook_message(target_arn, function_error));
    }
    let payload = output
        .payload()
        .map(|payload| payload.as_ref().to_vec())
        .unwrap_or_default();
    read_answer(&payload).map_err(|detail| unasked_hook_message(target_arn, &detail))
}

/// The verdict a hook's payload states, or why it states none.
///
/// A payload that is an object carrying `allowProvisioning` IS a verdict: `true` allows the
/// request, with whatever `parameterOverrides` it supplies, and any other value of that member
/// allows nothing. Anything else — a payload that is no object, or an object that does not
/// answer the question — is no verdict at all.
pub fn read_answer(payload: &[u8]) -> Result<HookAnswer, String> {
    let Ok(Value::Object(answer)) = ::serde_json::from_slice::<Value>(payload) else {
        return Err("its answer is no JSON object".to_string());
    };
    let Some(allowed) = answer.get(ALLOW_PROVISIONING_MEMBER).and_then(Value::as_bool) else {
        return Err(format!(
            "its answer carries no {ALLOW_PROVISIONING_MEMBER} boolean"
        ));
    };
    if !allowed {
        return Ok(HookAnswer::Denied);
    }
    Ok(HookAnswer::Allowed(parameter_overrides(&answer)?))
}

/// The parameter values a hook's answer supplies, or why its `parameterOverrides` are no
/// parameter values at all.
///
/// `ProvisioningHook`'s answer states them as a map of STRING to STRING — a provisioning
/// template substitutes text into its properties — so a member that is not an object, or an
/// entry whose value is not a string, is a payload this service reads as no verdict rather than
/// one it coerces or silently drops. An answer that supplies none supplies nothing.
fn parameter_overrides(answer: &Map<String, Value>) -> Result<HashMap<String, String>, String> {
    let Some(supplied) = answer.get(PARAMETER_OVERRIDES_MEMBER) else {
        return Ok(HashMap::new());
    };
    let Some(overrides) = supplied.as_object() else {
        return Err(format!("its {PARAMETER_OVERRIDES_MEMBER} is no map of values"));
    };
    let mut values = HashMap::with_capacity(overrides.len());
    for (name, value) in overrides {
        let Some(text) = value.as_str() else {
            return Err(format!(
                "its {PARAMETER_OVERRIDES_MEMBER} states {name} as no text"
            ));
        };
        values.insert(name.clone(), text.to_string());
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a hook's payload is a verdict only when it carries an `allowProvisioning`
    /// boolean; `true` allows the request with the parameter values it supplies, any other
    /// value of that member allows nothing, and a payload that answers the question not at all
    /// — or that states its overrides as anything but text — is no verdict.
    ///
    /// The rows span what the rule generalises over: the two boolean values, overrides present
    /// and absent, several overrides at once, an override value of each non-string JSON type,
    /// an overrides member that is no map, a verdict member of the wrong type, a missing
    /// member, a payload that is no object and an empty payload.
    #[test]
    fn a_hook_answers_a_verdict_only_when_it_says_whether_provisioning_is_allowed() {
        let rows: &[(&str, &str, Option<HookAnswer>)] = &[
            (
                "an allow with no overrides",
                r#"{"allowProvisioning": true}"#,
                Some(HookAnswer::Allowed(HashMap::new())),
            ),
            (
                "an allow carrying one override",
                r#"{"allowProvisioning": true, "parameterOverrides": {"Gate": "passed"}}"#,
                Some(HookAnswer::Allowed(HashMap::from([(
                    "Gate".to_string(),
                    "passed".to_string(),
                )]))),
            ),
            (
                "an allow carrying several overrides at once",
                r#"{"allowProvisioning": true, "parameterOverrides": {
                    "Gate": "passed", "Site": "plant-4", "Empty": ""
                }}"#,
                Some(HookAnswer::Allowed(HashMap::from([
                    ("Gate".to_string(), "passed".to_string()),
                    ("Site".to_string(), "plant-4".to_string()),
                    ("Empty".to_string(), String::new()),
                ]))),
            ),
            (
                "an override stated as a number",
                r#"{"allowProvisioning": true, "parameterOverrides": {"Count": 45}}"#,
                None,
            ),
            (
                "an override stated as a boolean",
                r#"{"allowProvisioning": true, "parameterOverrides": {"Live": true}}"#,
                None,
            ),
            (
                "an override stated as an object",
                r#"{"allowProvisioning": true, "parameterOverrides": {"Nested": {"a": 1}}}"#,
                None,
            ),
            (
                "an override stated as null",
                r#"{"allowProvisioning": true, "parameterOverrides": {"Gate": null}}"#,
                None,
            ),
            (
                "an overrides member that is no map",
                r#"{"allowProvisioning": true, "parameterOverrides": "Gate=passed"}"#,
                None,
            ),
            (
                "an allow whose overrides are empty",
                r#"{"allowProvisioning": true, "parameterOverrides": {}}"#,
                Some(HookAnswer::Allowed(HashMap::new())),
            ),
            (
                "a denial",
                r#"{"allowProvisioning": false}"#,
                Some(HookAnswer::Denied),
            ),
            (
                "a denial that still carries overrides",
                r#"{"allowProvisioning": false, "parameterOverrides": {"Gate": "passed"}}"#,
                Some(HookAnswer::Denied),
            ),
            (
                "a member that is no boolean",
                r#"{"allowProvisioning": "true"}"#,
                None,
            ),
            ("an answer that carries no verdict", r#"{"ok": 1}"#, None),
            ("an empty object", "{}", None),
            ("an answer that is no object", "[true]", None),
            ("an empty payload", "", None),
            ("a payload that is no JSON", "allowProvisioning=true", None),
        ];
        for (case, payload, expected) in rows {
            let read = read_answer(payload.as_bytes());
            match expected {
                Some(answer) => assert_eq!(
                    read.as_ref(),
                    Ok(answer),
                    "case {case:?}: expected {answer:?}, got {read:?}"
                ),
                None => assert!(
                    read.is_err(),
                    "case {case:?}: expected no verdict, got {read:?}"
                ),
            }
        }
    }

    /// RULE: the event carries what the request established — the certificate the device proved
    /// ownership of and its PEM, the template being carried out, and the parameters the request
    /// supplied, each as the text it spells.
    #[test]
    fn the_event_carries_the_request_the_hook_decides_on() {
        let parameters = HashMap::from([
            ("SerialNumber".to_string(), "SN-7".to_string()),
            ("Site".to_string(), "plant-4".to_string()),
        ]);
        let event = hook_event(
            "cert-id",
            Some("-----BEGIN CERTIFICATE-----"),
            "arn:aws:iot:us-east-1:000000000000:provisioningtemplate/fleet-1",
            &parameters,
        );
        assert_eq!(
            event,
            json!({
                "claimCertificateId": "cert-id",
                "certificateId": "cert-id",
                "certificatePem": "-----BEGIN CERTIFICATE-----",
                "templateArn": "arn:aws:iot:us-east-1:000000000000:provisioningtemplate/fleet-1",
                "parameters": {"SerialNumber": "SN-7", "Site": "plant-4"},
            }),
            "case \"a request with parameters\": the event states the request, got {event}"
        );

        // A certificate whose PEM the store does not hold carries no `certificatePem` member
        // rather than an empty one: the member is what the record says, never a placeholder.
        let without = hook_event(
            "cert-id",
            None,
            "arn:aws:iot:us-east-1:000000000000:provisioningtemplate/fleet-1",
            &HashMap::new(),
        );
        assert_eq!(
            without.get("certificatePem"),
            None,
            "case \"a certificate with no stored PEM\": expected no certificatePem, got {without}"
        );
        assert_eq!(
            without.get("parameters"),
            Some(&json!({})),
            "case \"a request with no parameters\": expected an empty parameters map, got \
             {without}"
        );
    }
}
