// SPDX-License-Identifier: CC0-1.0

//! What IDENTIFIES a Device Defender audit suppression, as the suites about them state it.
//!
//! A suppression's identity is the PAIR `checkName` + `resourceIdentifier`, and the half that
//! is a structure is stated — in a refusal, and in these suites' expectations — as the JSON
//! object of the members a request named, in the order the MODEL declares them. Both suites
//! about suppressions need that rendering and the sentence built from it, so the member order
//! is written here ONCE: two copies of a model's member order drift the moment the model
//! gains a member.
//!
//! Nothing here drives a request; it is what the suites compare an answer against.

use serde_json::Value;

/// Every member of the modelled `ResourceIdentifier`, in model order, read off
/// `smithy_query(query="shape",shape="ResourceIdentifier")`: the identifier members a
/// suppression can be about.
pub const RESOURCE_IDENTIFIER_MEMBERS: &[&str] = &[
    "deviceCertificateId",
    "caCertificateId",
    "cognitoIdentityPoolId",
    "clientId",
    "policyVersionIdentifier",
    "account",
    "iamRoleArn",
    "roleAliasArn",
    "issuerCertificateIdentifier",
    "deviceCertificateArn",
];

/// The members of `PolicyVersionIdentifier`, in model order, read off
/// `smithy_query(query="shape",shape="PolicyVersionIdentifier")`.
pub const POLICY_VERSION_IDENTIFIER_MEMBERS: &[&str] = &["policyName", "policyVersionId"];

/// The members of `IssuerCertificateIdentifier`, in model order, read off
/// `smithy_query(query="shape",shape="IssuerCertificateIdentifier")`.
pub const ISSUER_CERTIFICATE_IDENTIFIER_MEMBERS: &[&str] = &[
    "issuerCertificateSubject",
    "issuerId",
    "issuerCertificateSerialNumber",
];

/// The nested identifier order a member of `ResourceIdentifier` is rendered in, empty for a
/// member that is not a nested identifier.
fn nested_member_order(member: &str) -> &'static [&'static str] {
    match member {
        "policyVersionIdentifier" => POLICY_VERSION_IDENTIFIER_MEMBERS,
        "issuerCertificateIdentifier" => ISSUER_CERTIFICATE_IDENTIFIER_MEMBERS,
        _ => &[],
    }
}

/// `value` as compact JSON with its members in `order` — serde's own object order is
/// alphabetical, which is not the order the model declares the members in.
pub fn ordered_json(value: &Value, order: &[&str]) -> String {
    let members = value
        .as_object()
        .unwrap_or_else(|| panic!("expected an object to render, got {value}"));
    let rendered: Vec<String> = order
        .iter()
        .filter_map(|name| {
            members.get(*name).map(|member| {
                let text = if member.is_object() {
                    ordered_json(member, nested_member_order(name))
                } else {
                    member.to_string()
                };
                format!("{}:{text}", Value::from(*name))
            })
        })
        .collect();
    format!("{{{}}}", rendered.join(","))
}

/// How this service states that the account already holds a suppression for a pair: both
/// halves of that pair, the check by name and the identifier as the JSON object of the
/// members the request named.
pub fn already_exists_message(check_name: &str, identifier: &Value) -> String {
    format!(
        "Audit Suppression with checkName={check_name} and ResourceIdentifier={} already exists",
        ordered_json(identifier, RESOURCE_IDENTIFIER_MEMBERS)
    )
}
