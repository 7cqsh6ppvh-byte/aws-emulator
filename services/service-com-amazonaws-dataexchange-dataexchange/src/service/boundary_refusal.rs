// SPDX-License-Identifier: CC0-1.0

//! How this service words a request the framework refused BEFORE any handler ran —
//! specifically, a request that omits a parameter the model requires.
//!
//! A parameter the request has to carry and does not is found in two places: by a
//! handler, for a nested member set no model trait can express (the `Details` member a
//! job's `Type` demands), and by the framework's own request walk, for every
//! `@required` member the model declares. Both are the SAME fault to a caller, so both
//! are stated in the one sentence this service states a fault of the request's own
//! parameters with — `crate::state::parameters_not_valid_message` over
//! `crate::state::required_parameter` clauses — rather than one of them falling
//! through to the framework's generic constraint prose, which words the fault as a
//! constraint on a value (`Value null at '<path>' failed to satisfy constraint: …`) and
//! names the member by the lowerCamel path its walk builds.
//!
//! Only an absent required parameter is reworded here. Every other violation class the
//! walk reports keeps the framework's wording, which is what this service's recorded
//! refusals of a value outside a modelled bound carry.

use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// The error shape this service reports a fault of the request's own parameters as, and
/// the code a client branches on. The model declares it for every operation that takes
/// parameters at all, and it is the code the framework already answers such a refusal
/// with, so rewording the message does not move a client to another branch.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How this service states `refusal`, or `None` to keep the framework's own wording.
///
/// A refusal naming at least one absent required parameter is stated as this service's
/// parameter-fault sentence, one clause per absent parameter: the required-parameter
/// check is a phase of its own, so a request that omits one is refused for THAT and the
/// sentence names only the parameters it has to carry and does not. Anything else —
/// a value outside a declared bound, a refused caller — keeps the framework's wording.
pub(crate) fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let clauses: Vec<String> = absent_parameters(violations)
        .iter()
        .map(|path| crate::state::required_parameter(path))
        .collect();
    (!clauses.is_empty()).then(|| Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: crate::state::parameters_not_valid_message(&clauses),
    })
}

/// Every parameter `violations` reports as absent, as this API names it, in the order
/// the walk found them and each named once: a clause states WHICH parameter the request
/// has to carry, so repeating one states no second fault. Two values of one collection
/// that each omit the same member are two parameters, because each is addressed by its
/// own position.
fn absent_parameters(violations: &[Violation]) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    for violation in violations {
        if violation.kind != ViolationKind::MissingRequiredMember {
            continue;
        }
        let path = api_parameter_path(&violation.path);
        if !named.contains(&path) {
            named.push(path);
        }
    }
    named
}

/// A violation's path as THIS API names the parameter it reports:
/// `details.importAssetFromApiGatewayApi.protocolType` ->
/// `Details.ImportAssetFromApiGatewayApi.ProtocolType`.
///
/// Two renderings compose, in this order:
///
/// * a step from a collection into one of its values is not a parameter of the API, so
///   `service_common::validation_message::api_parameter_path` — the fleet's one reading
///   of that step — addresses a list element by its index on the member holding it and a
///   map entry by its key;
/// * every member name is then spelled as the MODEL spells it. The framework builds a
///   path segment by lowercasing a member name's first character
///   (`aws_smithy_schema_server::constraints::path::member`), so uppercasing it back
///   recovers the declared name exactly — including `ApiSpecificationMd5Hash`, whose
///   later characters it never touched — and every member of this model is declared in
///   PascalCase, which is also how a caller sends it on the wire.
///
/// An index and a map key are left alone: a position is not a name, and a key is a value
/// the CALLER chose rather than a member of the model.
fn api_parameter_path(path: &str) -> String {
    let addressed = ::service_common::validation_message::api_parameter_path(path);
    addressed
        .split('.')
        .map(as_declared)
        .collect::<Vec<String>>()
        .join(".")
}

/// One path segment with its first character upper-cased, which is the name the model
/// declares for the member the framework lower-cased. A segment that starts with
/// anything but a letter — a map key the caller chose, an index — comes back unchanged,
/// because upper-casing leaves it as it is.
fn as_declared(segment: &str) -> String {
    let mut characters = segment.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One absent member, as the framework reports it.
    fn absent(path: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        }
    }

    #[test]
    fn a_path_is_spelled_as_the_model_declares_its_members() {
        // Rows differ along the depth of the path and along what the framework's walk
        // stepped through to reach the member: a top-level member, a member of a nested
        // structure, a member of a structure in a list, and a member whose declared name
        // carries characters the walk never re-cased.
        let cases = [
            ("name", "Name"),
            (
                "details.importAssetFromApiGatewayApi.protocolType",
                "Details.ImportAssetFromApiGatewayApi.ProtocolType",
            ),
            (
                "details.importAssetsFromS3.assetSources.1.member.bucket",
                "Details.ImportAssetsFromS3.AssetSources[0].Bucket",
            ),
            (
                "details.importAssetFromApiGatewayApi.apiSpecificationMd5Hash",
                "Details.ImportAssetFromApiGatewayApi.ApiSpecificationMd5Hash",
            ),
        ];
        for (reported, expected) in cases {
            let named = api_parameter_path(reported);
            assert_eq!(
                named, expected,
                "case {reported:?}: expected {expected:?}, got {named:?}"
            );
        }
    }

    #[test]
    fn each_absent_parameter_is_named_once() {
        // Rows differ along how the reports relate: two values of one collection omitting
        // the same member are two parameters, while the same parameter reported twice is
        // one.
        let cases = [
            (
                "two elements of one list",
                vec![
                    absent("details.importAssetsFromS3.assetSources.1.member.bucket"),
                    absent("details.importAssetsFromS3.assetSources.2.member.bucket"),
                ],
                vec![
                    "Details.ImportAssetsFromS3.AssetSources[0].Bucket".to_string(),
                    "Details.ImportAssetsFromS3.AssetSources[1].Bucket".to_string(),
                ],
            ),
            (
                "one parameter reported twice",
                vec![absent("type"), absent("type")],
                vec!["Type".to_string()],
            ),
        ];
        for (case, violations, expected) in cases {
            let named = absent_parameters(&violations);
            assert_eq!(
                named, expected,
                "case {case}: expected {expected:?}, got {named:?}"
            );
        }
    }

    #[test]
    fn a_violation_of_another_class_keeps_the_frameworks_wording() {
        let refusal = Refusal::Invalid(vec![Violation {
            path: "maxResults".to_string(),
            kind: ViolationKind::MaxValue("200".to_string()),
            value: Some("201".to_string()),
            sensitive: false,
        }]);
        let stated = stated_refusal(&refusal);
        assert!(
            stated.is_none(),
            "case a value past its modelled bound: expected the framework's wording, got \
             {stated:?}"
        );
    }

    #[test]
    fn an_absent_parameter_is_stated_as_this_services_parameter_fault() {
        let refusal = Refusal::Invalid(vec![absent(
            "details.importAssetFromApiGatewayApi.protocolType",
        )]);
        let stated = stated_refusal(&refusal).expect("an absent parameter is reworded");
        assert_eq!(
            stated.code, VALIDATION_EXCEPTION,
            "case an absent parameter: expected {VALIDATION_EXCEPTION}, got {:?}",
            stated.code
        );
        assert_eq!(
            stated.message,
            "The following parameter(s) are not valid: \
             \"Details.ImportAssetFromApiGatewayApi.ProtocolType\" is required.",
            "case an absent parameter: got {:?}",
            stated.message
        );
    }
}
