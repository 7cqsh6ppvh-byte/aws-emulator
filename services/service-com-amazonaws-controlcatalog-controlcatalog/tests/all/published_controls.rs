// SPDX-License-Identifier: CC0-1.0

//! What identifies a published control, and what the catalog publishes one record for.
//!
//! The rules under test, all read off the modeled `ControlSummary` /
//! `GetControlResponse` (`smithy_query(query="operation",
//! operation="ListControls,GetControl")`) and the documentation of their members:
//!
//! 1. The catalog publishes ONE record per published control, each with its own `Arn`,
//!    `Aliases` and `Implementation`. `Implementation` does not identify a control: two
//!    published controls may report the same implementation type and identifier (a
//!    Control Tower detective control and the Config-rule control behind it), so
//!    `ListControls`' `Identifiers` filter answers with EVERY control that carries the
//!    identifier, not one.
//! 2. An alias is a "human-readable designator, such as SH.S3.1" that can "refer to the
//!    same control across different Amazon Web Services services or compliance
//!    frameworks", so it names the control ON the surface that issues it: a `SH.…`
//!    designator belongs to a control Security Hub implements, an `AWS-GR_…` designator
//!    to the control Control Tower publishes under it, and a `CONFIG.…` designator to a
//!    control an AWS Config rule implements. An alias therefore identifies exactly one
//!    control catalog-wide. WHICH designator a surface issues is published content, not a
//!    function of the control's implementation identifier: the catalog publishes most
//!    Security Hub controls under `SH.` followed by the control's own Security Hub id and
//!    others under a designator of its own, so the rule tested is that every Security Hub
//!    control is published under a `SH.…` designator of exactly one Security Hub control.
//!    A surface's own identifier is a designator too: the catalog publishes some controls
//!    an AWS Config managed rule implements under that rule's identifier rather than under
//!    a `CONFIG.…` designator of the catalog's own.
//! 3. `ParameterRequirementSummary` is "[a] summary that indicates whether the control
//!    requires parameters, accepts optional parameters, or does not support parameters":
//!    a function of the control's own `Parameters` list, not an independent fact.
//!
//! Each test is a TABLE whose rows are every control the service serves, crossed with
//! every designator family and every implementation surface the catalog publishes —
//! never one entry picked by hand.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::control_catalog::{drain, Emulator};

/// The AWS Config implementation type, as the catalog spells it.
///
/// `pub(crate)`: the spelling the sibling suite that reads the artefact rule imports,
/// rather than respelling it beside its own table. Other suites in this target still
/// carry their own copies.
pub(crate) const CONFIG_RULE: &str = "AWS::Config::ConfigRule";

/// The Security Hub implementation type.
pub(crate) const SECURITY_HUB_CONTROL: &str = "AWS::SecurityHub::SecurityControl";

/// The Organizations service control policy implementation type; the optional fourth
/// segment names the policy kind the control is deployed as.
pub(crate) const SERVICE_CONTROL_POLICY: &str = "AWS::Organizations::Policy::SERVICE_CONTROL_POLICY";

/// The Organizations resource control policy implementation type.
pub(crate) const RESOURCE_CONTROL_POLICY: &str =
    "AWS::Organizations::Policy::RESOURCE_CONTROL_POLICY";

/// The CloudFormation hook implementation type, which a proactive control is deployed as.
pub(crate) const CLOUDFORMATION_HOOK: &str = "AWS::CloudFormation::Type::HOOK";

/// The implementation types this catalog publishes controls for, and whether Control
/// Tower deploys a control of that type (which is what a `CT.…` designator marks).
/// Source: the `ImplementationType` of the controls the catalog serves, each a published
/// identifier of the implementing surface; the modeled shape itself is an open string
/// (`smithy_query(query="shape", shape="ImplementationType")`).
const IMPLEMENTATION_SURFACES: [(&str, bool); 5] = [
    (CONFIG_RULE, false),
    (SECURITY_HUB_CONTROL, false),
    (SERVICE_CONTROL_POLICY, true),
    (RESOURCE_CONTROL_POLICY, true),
    (CLOUDFORMATION_HOOK, true),
];

/// The implementation types of a control deployed AS the artefact that enforces it: an
/// Organizations policy, whose kind the implementation type's optional fourth segment
/// names (`smithy_query(query="shape", shape="ImplementationDetails")`), or the
/// CloudFormation hook a proactive control is deployed as. Such a control IS that
/// artefact, so no implementing service assigns it a per-control identifier.
const DEPLOYED_ARTIFACT_SURFACES: [&str; 3] = [
    SERVICE_CONTROL_POLICY,
    RESOURCE_CONTROL_POLICY,
    CLOUDFORMATION_HOOK,
];

/// The implementation types of a control deployed as an Organizations policy, the
/// artefact kind whose type carries that fourth segment.
const ORGANIZATIONS_POLICY_SURFACES: [&str; 2] = [SERVICE_CONTROL_POLICY, RESOURCE_CONTROL_POLICY];

/// The designator prefix a Security Hub control is published under, as the `Aliases`
/// documentation's `SH.S3.1` example spells it.
const SECURITY_HUB_PREFIX: &str = "SH.";
/// The designator prefix of a control Amazon Web Services Control Tower publishes.
const CONTROL_TOWER_PREFIX: &str = "AWS-GR_";
/// The designator prefix of a catalog designator issued for an AWS Config rule.
const CONFIG_PREFIX: &str = "CONFIG.";
/// The designator prefix of a catalog designator issued for a Control Tower control.
const CONTROL_TOWER_DESIGNATOR_PREFIX: &str = "CT.";
/// The designator family of a control the catalog publishes under the implementing
/// surface's OWN identifier rather than under a designator of the catalog's own: the
/// alias is that identifier, which is as human-readable a designator as the prefixed
/// families and names the control on the surface that issues it just as they do. Named
/// rather than prefixed, because the family is recognised by the alias EQUALLING the
/// control's `Implementation.Identifier`.
const IMPLEMENTATION_IDENTIFIER_FAMILY: &str = "<Implementation.Identifier>";

/// The `Aliases` of a control summary, as strings.
fn aliases(control: &Value) -> Vec<String> {
    control["Aliases"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|alias| alias.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Every control the catalog publishes, read over the wire.
async fn published_controls(emulator: &Emulator) -> Vec<Value> {
    let controls = drain(emulator, "/list-controls", "Controls", None, "{}").await;
    assert!(
        !controls.is_empty(),
        "case catalog: ListControls must publish the catalog's controls"
    );
    controls
}

/// Every designator names the control on the surface that issues it, and no two
/// controls are published under the same designator.
#[tokio::test]
async fn every_alias_names_the_control_on_the_surface_that_issues_it() {
    let emulator = Emulator::new();
    let controls = published_controls(&emulator).await;

    let control_tower_deployed: BTreeMap<&str, bool> =
        IMPLEMENTATION_SURFACES.iter().copied().collect();
    let mut owner_of_alias: BTreeMap<String, String> = BTreeMap::new();
    let mut families_seen: BTreeSet<&str> = BTreeSet::new();

    for control in &controls {
        let arn = control["Arn"].as_str().expect("a control carries its ARN");
        let implementation_type = control["Implementation"]["Type"].as_str().unwrap_or_default();
        let identifier = control["Implementation"]["Identifier"].as_str();

        for alias in aliases(control) {
            // An alias identifies one control: whichever family it belongs to, no
            // second control may be published under it.
            if let Some(first) = owner_of_alias.insert(alias.clone(), arn.to_string()) {
                panic!(
                    "case alias {alias}: expected one control to carry it, got both {first} \
                     and {arn}"
                );
            }

            if alias.starts_with(SECURITY_HUB_PREFIX) {
                families_seen.insert(SECURITY_HUB_PREFIX);
                assert_eq!(
                    implementation_type, SECURITY_HUB_CONTROL,
                    "case alias {alias} on {arn}: a Security Hub designator belongs to a \
                     Security Hub control, got implementation type {implementation_type}"
                );
                assert!(
                    identifier.is_some_and(|identifier| !identifier.is_empty()),
                    "case alias {alias} on {arn}: the control it designates must report \
                     its own Security Hub id, got {identifier:?}"
                );
            } else if alias.starts_with(CONTROL_TOWER_PREFIX) {
                families_seen.insert(CONTROL_TOWER_PREFIX);
                // The designator IS the control's Control Tower identifier, so the
                // Control Tower ARN form built from it resolves to this same control.
                let requested = format!("arn:aws:controltower:us-east-1::control/{alias}");
                let resolved = emulator
                    .ok("/get-control", &format!(r#"{{"ControlArn":"{requested}"}}"#))
                    .await;
                assert_eq!(
                    resolved["Arn"].as_str(),
                    Some(arn),
                    "case alias {alias} on {arn}: a Control Tower designator must resolve \
                     to the control that carries it, got {resolved:?}"
                );
            } else if alias.starts_with(CONFIG_PREFIX) {
                families_seen.insert(CONFIG_PREFIX);
                assert_eq!(
                    implementation_type, CONFIG_RULE,
                    "case alias {alias} on {arn}: a Config designator belongs to a control \
                     an AWS Config rule implements, got implementation type \
                     {implementation_type}"
                );
            } else if alias.starts_with(CONTROL_TOWER_DESIGNATOR_PREFIX) {
                families_seen.insert(CONTROL_TOWER_DESIGNATOR_PREFIX);
                assert_eq!(
                    control_tower_deployed.get(implementation_type),
                    Some(&true),
                    "case alias {alias} on {arn}: a CT designator belongs to a control \
                     Control Tower deploys, got implementation type {implementation_type}"
                );
            } else if identifier == Some(alias.as_str()) {
                families_seen.insert(IMPLEMENTATION_IDENTIFIER_FAMILY);
                assert_eq!(
                    implementation_type, CONFIG_RULE,
                    "case alias {alias} on {arn}: a designator that is the implementing \
                     surface's own identifier belongs to a control an AWS Config rule \
                     implements, got implementation type {implementation_type}"
                );
            } else {
                panic!(
                    "case alias {alias} on {arn}: no published designator family issues it"
                );
            }
        }

        // The rule holds in the other direction too: a Security Hub control IS
        // published under a Security Hub designator of its own.
        if implementation_type == SECURITY_HUB_CONTROL {
            assert!(
                aliases(control)
                    .iter()
                    .any(|alias| alias.starts_with(SECURITY_HUB_PREFIX)),
                "case {arn}: expected the {SECURITY_HUB_PREFIX} designator the catalog \
                 publishes this control under, got {:?}",
                aliases(control)
            );
        }
    }

    // Every family the rule distinguishes is exercised by the catalog, so no branch
    // above is asserted vacuously.
    for family in [
        SECURITY_HUB_PREFIX,
        CONTROL_TOWER_PREFIX,
        CONFIG_PREFIX,
        CONTROL_TOWER_DESIGNATOR_PREFIX,
        IMPLEMENTATION_IDENTIFIER_FAMILY,
    ] {
        assert!(
            families_seen.contains(family),
            "case family {family}: the catalog must publish a designator of this family \
             for the rule to be tested, saw {families_seen:?}"
        );
    }
}

/// `ParameterRequirementSummary` summarises the control's own `Parameters`, over every
/// control the catalog publishes — and the catalog exercises all three modeled values.
#[tokio::test]
async fn parameter_requirement_summary_summarises_the_parameter_list() {
    let emulator = Emulator::new();
    let controls = published_controls(&emulator).await;
    let mut summaries_seen: BTreeSet<String> = BTreeSet::new();

    for summary in &controls {
        let arn = summary["Arn"].as_str().expect("a control carries its ARN");
        let control = emulator
            .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
            .await;
        let parameters = control["Parameters"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let requirements: Vec<&str> = parameters
            .iter()
            .map(|parameter| {
                parameter["Requirement"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {arn}: a parameter states its requirement"))
            })
            .collect();

        // The modeled `ParameterRequirementSummary` admits exactly these three values.
        let expected = if requirements.is_empty() {
            "NONE"
        } else if requirements.contains(&"REQUIRED") {
            "REQUIRED"
        } else {
            "OPTIONAL"
        };
        let actual = control["ParameterRequirementSummary"].as_str();
        assert_eq!(
            actual,
            Some(expected),
            "case {arn} with parameters {requirements:?}: expected \
             ParameterRequirementSummary {expected}, got {actual:?}"
        );
        // The summary a client reads from the list page is the same summary.
        assert_eq!(
            summary["ParameterRequirementSummary"].as_str(),
            actual,
            "case {arn}: ListControls and GetControl must report one summary"
        );
        summaries_seen.insert(expected.to_string());
    }

    for value in ["NONE", "OPTIONAL", "REQUIRED"] {
        assert!(
            summaries_seen.contains(value),
            "case {value}: the catalog must publish a control summarised this way for the \
             rule to be tested, saw {summaries_seen:?}"
        );
    }
}

/// An implementation identifier does not identify a control: every control carrying it
/// is published, each under its own ARN and designators, and the `Identifiers` filter
/// answers with all of them.
#[tokio::test]
async fn an_implementation_identifier_can_be_shared_by_several_published_controls() {
    let emulator = Emulator::new();
    let controls = published_controls(&emulator).await;

    let mut by_identifier: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for control in &controls {
        if let Some(identifier) = control["Implementation"]["Identifier"].as_str() {
            by_identifier
                .entry(identifier.to_string())
                .or_default()
                .push(control.clone());
        }
    }
    assert!(
        !by_identifier.is_empty(),
        "case catalog: controls must report their implementation identifiers"
    );

    let mut shared_identifiers = 0usize;
    for (identifier, expected) in &by_identifier {
        let body = format!(r#"{{"Filter":{{"Implementations":{{"Identifiers":["{identifier}"]}}}}}}"#);
        // Page size 1 as well, so a shared identifier is walked across pages.
        for page_size in [None, Some(1u32)] {
            let filtered = drain(
                &emulator,
                "/list-controls",
                "Controls",
                page_size,
                &body,
            )
            .await;
            assert_eq!(
                &filtered,
                expected,
                "case identifier {identifier} maxResults={page_size:?}: expected the {} \
                 control(s) that carry it, got {filtered:?}",
                expected.len()
            );
        }

        if expected.len() > 1 {
            shared_identifiers += 1;
            // Each of them is its own published control: its own ARN, its own
            // designators, and readable on its own.
            let arns: BTreeSet<&str> = expected
                .iter()
                .filter_map(|control| control["Arn"].as_str())
                .collect();
            assert_eq!(
                arns.len(),
                expected.len(),
                "case identifier {identifier}: each control that carries it must have its \
                 own ARN, got {arns:?}"
            );
            for control in expected {
                let arn = control["Arn"].as_str().expect("a control carries its ARN");
                let read_back = emulator
                    .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                    .await;
                assert_eq!(
                    read_back["Arn"].as_str(),
                    Some(arn),
                    "case {arn}: a control sharing an implementation must still be \
                     readable by its own ARN, got {read_back:?}"
                );
                assert_eq!(
                    read_back["Implementation"]["Identifier"].as_str(),
                    Some(identifier.as_str()),
                    "case {arn}: expected implementation identifier {identifier}, got \
                     {read_back:?}"
                );
            }
        }
    }
    assert!(
        shared_identifiers >= 1,
        "case catalog: at least one implementation identifier must back more than one \
         published control for this rule to be tested"
    );
}

/// Every implementation surface the catalog publishes controls for is served, and each
/// control reports the surface's own identifier where that surface issues one.
#[tokio::test]
async fn every_published_implementation_surface_is_served() {
    let emulator = Emulator::new();
    let controls = published_controls(&emulator).await;

    for (implementation_type, _) in IMPLEMENTATION_SURFACES {
        let body =
            format!(r#"{{"Filter":{{"Implementations":{{"Types":["{implementation_type}"]}}}}}}"#);
        let filtered = drain(&emulator, "/list-controls", "Controls", Some(5), &body).await;
        let expected: Vec<&Value> = controls
            .iter()
            .filter(|control| {
                control["Implementation"]["Type"].as_str() == Some(implementation_type)
            })
            .collect();
        assert!(
            !expected.is_empty(),
            "case type {implementation_type}: the catalog must publish a control \
             implemented this way"
        );
        assert_eq!(
            filtered.len(),
            expected.len(),
            "case type {implementation_type}: expected {} control(s), got {filtered:?}",
            expected.len()
        );
        for control in filtered {
            let arn = control["Arn"].as_str().unwrap_or_default();
            assert_eq!(
                control["Implementation"]["Type"].as_str(),
                Some(implementation_type),
                "case {arn}: the filter returned a control of another surface"
            );
            // A control deployed AS the artefact that enforces it IS that artefact, so it
            // has no per-control identifier; a surface that identifies the check itself
            // issues one.
            if DEPLOYED_ARTIFACT_SURFACES.contains(&implementation_type) {
                assert!(
                    control["Implementation"]["Identifier"].is_null(),
                    "case {arn}: a control deployed as the artefact that enforces it has \
                     no identifier of its own, got {control:?}"
                );
            } else {
                assert!(
                    control["Implementation"]["Identifier"]
                        .as_str()
                        .is_some_and(|identifier| !identifier.is_empty()),
                    "case {arn}: expected the implementing surface's own identifier, got \
                     {control:?}"
                );
            }
        }
    }
}

/// The `Implementation` a control deployed AS the artefact that enforces it is served
/// with, on the list page and on the control itself.
///
/// The rule: a control's `Implementation` reports the surface that implements it —
/// `Type` is `@required` while `Identifier` is OPTIONAL and is "[t]he identifier
/// originally assigned by the Amazon Web Services service that implements the control"
/// (`smithy_query(query="shape", shape="ImplementationSummary")`) — so a control a
/// service deploys as the artefact that enforces it, an Organizations policy or the
/// CloudFormation hook behind a proactive control, which IS the control, is published
/// with its `Type` ALONE and no `Identifier`; an Organizations-policy type additionally
/// names the policy kind in its optional fourth segment.
///
/// The rows are every artefact kind the catalog publishes a control as, plus a contrast
/// row per surface that DOES issue a per-control identifier, so the rule is not satisfied
/// by a catalog that serves no identifier at all. Each row is walked at more than one page
/// size, and the control is read back through `GetControl`.
#[tokio::test]
async fn a_control_deployed_as_the_artifact_that_enforces_it_is_served_with_its_type_alone() {
    let emulator = Emulator::new();

    // Rows: each implementation surface the catalog publishes, with whether a control of
    // that surface carries the implementing service's own identifier.
    for (implementation_type, _) in IMPLEMENTATION_SURFACES {
        let is_artifact = DEPLOYED_ARTIFACT_SURFACES.contains(&implementation_type);
        let is_policy = ORGANIZATIONS_POLICY_SURFACES.contains(&implementation_type);
        // An Organizations-policy type carries the optional fourth segment that names the
        // kind of policy; the modeled pattern admits three or four segments.
        if is_policy {
            let segments: Vec<&str> = implementation_type.split("::").collect();
            assert_eq!(
                segments.len(),
                4,
                "case type {implementation_type}: a policy-deployed control's type names \
                 the policy kind in a fourth segment, got {segments:?}"
            );
        }

        let body =
            format!(r#"{{"Filter":{{"Implementations":{{"Types":["{implementation_type}"]}}}}}}"#);
        // Page sizes: the service's default, one control per page and the modeled maximum
        // of `MaxListControlsResults` (`@range 1..100`), so the class is reached however
        // the catalog is walked.
        for page_size in [None, Some(1u32), Some(100u32)] {
            let listed = drain(&emulator, "/list-controls", "Controls", page_size, &body).await;
            assert!(
                !listed.is_empty(),
                "case type {implementation_type} maxResults={page_size:?}: the catalog \
                 must publish a control implemented this way"
            );

            for summary in &listed {
                let arn = summary["Arn"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {summary:?}: a control carries its ARN"));
                let case = format!("{implementation_type} control {arn} maxResults={page_size:?}");
                let served_members: BTreeSet<&str> = summary["Implementation"]
                    .as_object()
                    .unwrap_or_else(|| {
                        panic!("case {case}: expected an Implementation object, got {summary:?}")
                    })
                    .keys()
                    .map(String::as_str)
                    .collect();
                let expected_members: BTreeSet<&str> = if is_artifact {
                    ["Type"].into_iter().collect()
                } else {
                    ["Identifier", "Type"].into_iter().collect()
                };
                assert_eq!(
                    served_members, expected_members,
                    "case {case}: expected the Implementation members \
                     {expected_members:?}, got {:?}",
                    summary["Implementation"]
                );
                let served_aliases = aliases(summary);
                if is_policy {
                    // A control the catalog deploys as a policy is still published under
                    // the designator a client looks it up by, so the absent identifier
                    // leaves it no less identifiable.
                    assert!(
                        !served_aliases.is_empty(),
                        "case {case}: expected the designators the catalog publishes this \
                         control under, got {:?}",
                        summary["Aliases"]
                    );
                }

                // The summary is a projection of the record GetControl answers with, so
                // the control reports the same implementation and the same designators.
                let read_back = emulator
                    .ok("/get-control", &format!(r#"{{"ControlArn":"{arn}"}}"#))
                    .await;
                assert_eq!(
                    read_back["Implementation"], summary["Implementation"],
                    "case {case}: GetControl and ListControls must report one \
                     implementation, got {read_back:?}"
                );
                assert_eq!(
                    aliases(&read_back),
                    served_aliases,
                    "case {case}: GetControl and ListControls must report one designator \
                     set, got {read_back:?}"
                );
            }
        }
    }
}
