// SPDX-License-Identifier: CC0-1.0

//! How this service words a request the framework refused BEFORE any handler ran — a
//! request that omits a parameter the model requires, and one whose value falls outside the
//! form a member's modelled `@pattern` admits.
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
//! A value outside a member's modelled `@pattern` is the same kind of fault — a parameter of
//! the request is not one this API admits — and is stated in the same sentence, with the
//! clause naming what the value failed. For a form the model writes as a run of one character
//! set between two length bounds (`^<class>{min,max}$`, which is how it constrains every
//! identifier of this service) that is the bound the value missed, or the character set it
//! strayed out of where that set is one this API names; for any other form — one carrying
//! literal structure, one branching between shapes — it is the expression itself, which fixes
//! no bound to name ([`super::pattern_length`] decides which the form is). The parameter is
//! named as the model spells the member, as in every other clause of this sentence.
//!
//! Those two classes are reworded here, and a refusal is reworded only when EVERY violation
//! it carries is one of them. Every OTHER violation class the walk reports keeps the
//! framework's wording, which is what this service's recorded refusals of a value outside a
//! modelled `@range` carry (`tests/all/optional_page_size.rs` pins that for the page size of
//! every list operation).
//!
//! The sentence this module chooses reaches the caller in the body member this service's
//! model declares for it through [`super::error_message_member`]: the framework's own
//! renderer writes a pre-handler refusal's text under the synthetic `message`, and
//! `ValidationException` declares `Message`.

use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

use super::pattern_length::length_bounded_run;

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
/// sentence names only the parameters it has to carry and does not. A refusal naming no
/// absent parameter is stated as the same sentence over the parameters whose values are
/// outside their members' modelled form, one clause each, and only when every violation it
/// carries is one of those. Anything else — a value outside a declared `@range`, a refused
/// caller — keeps the framework's wording.
pub(crate) fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let clauses = parameter_fault_clauses(violations);
    (!clauses.is_empty()).then(|| Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: crate::state::parameters_not_valid_message(&clauses),
    })
}

/// One clause per fault of the request's own parameters that this service words, in the
/// order the walk found them, or no clause at all for a refusal of another class.
///
/// The absent-parameter phase comes first and alone: a request that omits a parameter the
/// model requires is refused before any value of it is judged, so its sentence names the
/// parameters it has to carry and nothing else.
fn parameter_fault_clauses(violations: &[Violation]) -> Vec<String> {
    let absent: Vec<String> = absent_parameters(violations)
        .iter()
        .map(|path| crate::state::required_parameter(path))
        .collect();
    if !absent.is_empty() {
        return absent;
    }
    malformed_parameters(violations)
}

/// The clause for every parameter whose value is outside the form its member's modelled
/// `@pattern` admits, in the order the walk found them and each stated once — or no clause at
/// all unless EVERY violation of the refusal is one of those.
///
/// A refusal even partly about another constraint keeps the framework's wording whole: a
/// sentence stating one of two faults would report a partial fault as the whole of what was
/// wrong, so a mixed refusal is declined rather than half-stated — the reading
/// `service_common::validation_message::parameter_pattern_refusal` states for every service
/// that words this class.
///
/// A violation the walk reports no value for declines the refusal for the same reason: a
/// `@sensitive` member's value never reaches a refusal, so there is neither a length to judge
/// nor anything to quote, and this service cannot say what was wrong with it.
fn malformed_parameters(violations: &[Violation]) -> Vec<String> {
    let mut clauses: Vec<String> = Vec::new();
    for violation in violations {
        let ViolationKind::Pattern(pattern) = &violation.kind else {
            return Vec::new();
        };
        let Some(value) = violation.value.as_deref() else {
            return Vec::new();
        };
        let clause =
            outside_the_admitted_form(&api_parameter_path(&violation.path), value, pattern);
        if !clauses.contains(&clause) {
            clauses.push(clause);
        }
    }
    clauses
}

/// Which clause states `value`'s fault against the form `pattern` admits.
///
/// A form that is a run of one character set between two length bounds
/// ([`super::pattern_length`]) states the bound the value missed where its LENGTH is what put
/// it outside, and the character set it strayed out of where that set is one this API names.
/// Any other form — one carrying literal structure, one branching between shapes — fixes no
/// bound and names no set, so the expression itself is stated.
///
/// The clauses are tried in the order the recorded refusals of this service show a value
/// being judged — too short, too long, then the characters it carries — so a value outside
/// one bound is stated by that bound and never twice. A value the walk held to its echo
/// ceiling is longer than any maximum a pattern of this model fixes, so an elided value falls
/// into the same clause the value itself does.
fn outside_the_admitted_form(parameter: &str, value: &str, pattern: &str) -> String {
    let Some(run) = length_bounded_run(pattern) else {
        return crate::state::not_of_admitted_form(parameter, value, pattern);
    };
    let length = value.chars().count();
    if let Some(min) = run.min.filter(|min| length < *min) {
        return crate::state::shorter_than_admitted(parameter, min);
    }
    if let Some(max) = run.max.filter(|max| length > *max) {
        return crate::state::longer_than_admitted(parameter, max);
    }
    if run.alphanumerics {
        return crate::state::not_alphanumeric_only(parameter);
    }
    crate::state::not_of_admitted_form(parameter, value, pattern)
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

    /// The `@pattern` of an identifier of this service
    /// (`smithy_query(query="shape", shape="Id")`), which fixes a shortest and a longest
    /// value as well as the characters it admits.
    const ID_PATTERN: &str = r"^[a-zA-Z0-9]{30,40}$";

    /// One value outside a member's modelled pattern, as the framework reports it.
    fn outside_pattern(path: &str, value: &str, pattern: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::Pattern(pattern.to_string()),
            value: Some(value.to_string()),
            sensitive: false,
        }
    }

    /// RULE: a value outside a member's modelled form is stated as the same parameter-fault
    /// sentence, whose clause names the bound the value missed where its length put it
    /// outside and the form itself where its characters did.
    ///
    /// The rows differ along what the rule generalises over: which bound the value missed
    /// (one short of the fewest, far short of it, one past the most, far past it, and inside
    /// both with characters the form does not admit), the member the fault is reported on,
    /// and the parameter's spelling in the report.
    #[test]
    fn a_value_outside_its_modelled_form_is_stated_as_a_parameter_fault() {
        // (case, reported path, value, expected clause)
        let rows: &[(&str, &str, String, String)] = &[
            (
                "one character short of the fewest admitted",
                "jobId",
                "b".repeat(29),
                "\"JobId\" length must be at least 30 characters long".to_string(),
            ),
            (
                "far short of the fewest admitted",
                "dataSetId",
                "abc123".to_string(),
                "\"DataSetId\" length must be at least 30 characters long".to_string(),
            ),
            (
                "the empty value, which is shorter still",
                "revisionId",
                String::new(),
                "\"RevisionId\" length must be at least 30 characters long".to_string(),
            ),
            (
                "one character past the most admitted",
                "assetId",
                "c".repeat(41),
                "\"AssetId\" length must be less than or equal to 40 characters long".to_string(),
            ),
            (
                "a length the form admits, carrying a character it does not",
                "jobId",
                format!("{}-{}", "d".repeat(20), "e".repeat(14)),
                "\"JobId\" must only contain alpha-numeric characters".to_string(),
            ),
            (
                "another length the form admits, carrying another such character",
                "dataSetId",
                format!("{}_{}", "f".repeat(16), "9".repeat(16)),
                "\"DataSetId\" must only contain alpha-numeric characters".to_string(),
            ),
        ];

        for (case, path, value, clause) in rows {
            let refusal = Refusal::Invalid(vec![outside_pattern(path, value, ID_PATTERN)]);
            let stated = stated_refusal(&refusal).expect("a value outside its form is reworded");
            let expected = crate::state::parameters_not_valid_message(std::slice::from_ref(clause));
            assert_eq!(
                stated.code, VALIDATION_EXCEPTION,
                "case {case}: expected {VALIDATION_EXCEPTION}, got {:?}",
                stated.code
            );
            assert_eq!(
                stated.message, expected,
                "case {case}: expected {expected:?}, got {:?}",
                stated.message
            );
        }
    }

    /// RULE: a pattern that fixes no length, a character set this API does not name, and a
    /// member whose value the walk withholds all leave the fault stated as the expression
    /// itself \u2014 and a withheld value keeps the framework's wording rather than a sentence
    /// that cannot say what was wrong.
    #[test]
    fn a_form_this_api_does_not_name_states_the_expression() {
        let unbounded = r"^[a-z]+$";
        let refusal = Refusal::Invalid(vec![outside_pattern("name", "A", unbounded)]);
        let stated = stated_refusal(&refusal).expect("a value outside its form is reworded");
        assert_eq!(
            stated.message,
            crate::state::parameters_not_valid_message(&[format!(
                "\"Name\" with value \"A\" fails to match the required pattern: /{unbounded}/"
            )]),
            "case a form with no longest value and a set this API does not name: got {:?}",
            stated.message
        );

        let withheld = Refusal::Invalid(vec![Violation {
            path: "jobId".to_string(),
            kind: ViolationKind::Pattern(ID_PATTERN.to_string()),
            value: None,
            sensitive: true,
        }]);
        let stated = stated_refusal(&withheld);
        assert!(
            stated.is_none(),
            "case a withheld value: expected the framework's wording, got {stated:?}"
        );
    }

    /// RULE: a refusal that is even partly about a constraint this service does not word
    /// keeps the framework's wording WHOLE, so a sentence stating one of two faults can never
    /// report a partial fault as the whole of what was wrong.
    #[test]
    fn a_refusal_partly_about_another_constraint_keeps_the_frameworks_wording() {
        let out_of_range = Violation {
            path: "maxResults".to_string(),
            kind: ViolationKind::MaxValue("200".to_string()),
            value: Some("201".to_string()),
            sensitive: false,
        };
        let malformed = outside_pattern("dataSetId", "abc123", ID_PATTERN);
        // The rows differ along the order the walk found the two faults in, so neither order
        // states a half-sentence.
        let cases = [
            (
                "the malformed value first",
                vec![malformed.clone(), out_of_range.clone()],
            ),
            ("the value past its range first", vec![out_of_range, malformed]),
        ];
        for (case, violations) in cases {
            let stated = stated_refusal(&Refusal::Invalid(violations));
            assert!(
                stated.is_none(),
                "case {case}: expected the framework's wording, got {stated:?}"
            );
        }
    }
}
