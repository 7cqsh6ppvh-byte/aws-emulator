// SPDX-License-Identifier: CC0-1.0

//! What a test template DECLARES, and the refusals a create or an update of a test keyed on
//! that declaration is answered with.
//!
//! A `TestTemplate` is "a pre-configured, AWS recommended test that defines which resilience
//! capability to validate, the fault actions it runs, and the parameters it accepts", so the
//! template — not the operation — is what says which parameter values a test may carry and
//! which state a service has to be in before that capability can be exercised on it. Both
//! readings live here, beside the catalog they read ([`super::TEST_TEMPLATE_CATALOG`]), so
//! `CreateTest`, `UpdateTest` and `GetTestTemplate` all take them the same way:
//!
//! * [`TestTemplateParameterSpec`] is one row of a template's declared parameter schema —
//!   its name, its `ParameterType`, whether it is required and how many values it accepts —
//!   and [`parameter_rejection`] answers the refusal for a parameter map that breaks it —
//!   [`created_parameter_rejection`] for the map a CREATE states, which is the whole of the
//!   test's configuration rather than a patch of one.
//! * [`TemplatePrecondition`] is the state a template requires OF THE SERVICE, and
//!   [`precondition_rejection`] answers the refusal for a service that is not in it. A
//!   template that exercises recovery within a Region needs the recovery-time objective it
//!   measures against to be in force; one that exercises Multi-Region operation needs the
//!   service to have resources in more than one Region; a template that exercises neither
//!   requires nothing of the service's policy or Regions.
//! * [`to_test_template`] projects a catalog row as the modelled `TestTemplate` shape
//!   `GetTestTemplate` reports, so the full read and the `ListTestTemplates` summary cannot
//!   drift from each other or from what validation enforced.
//! * [`resolved_test_role_name`] is the execution role a test configured from the template
//!   runs with when the request names none.

use std::collections::{BTreeSet, HashMap};

use crate::ops::types::{
    EffectivePolicyValues, ResourceNotFoundException, TestAction, TestTemplate,
    TestTemplateParameter, ValidationException,
};

use super::{
    not_found_message, test_template_arn, ServiceRecord, TestTemplateCatalogEntry,
    TEST_TEMPLATE_RESOURCE_TYPE,
};

/// The `ParameterType` values a template's parameter schema is written with — the modelled
/// enum's own values ("The data type of a test template parameter": `STRING`, `STRING_LIST`,
/// `INTEGER`).
pub const PARAMETER_TYPE_STRING: &str = "STRING";
/// See [`PARAMETER_TYPE_STRING`].
pub const PARAMETER_TYPE_STRING_LIST: &str = "STRING_LIST";
/// See [`PARAMETER_TYPE_STRING`].
pub const PARAMETER_TYPE_INTEGER: &str = "INTEGER";

/// How a refusal's MESSAGE names a test template, which is not the shape name
/// [`TEST_TEMPLATE_RESOURCE_TYPE`] reports: the words the service uses in prose.
const TEST_TEMPLATE_LABEL: &str = "Test template";

/// How the DEFAULT execution role of a test is named: `TestRole` followed by the capability
/// the configured template validates, as that template's own name spells it with its
/// punctuation and spacing dropped — `TestRole` + `Dependency validation` is
/// `TestRoleDependencyValidation`.
///
/// SOURCE: the execution role AWS reports on a test created from a published template with no
/// `roleName` of its own. One naming rule serves the whole catalog, so a template's default
/// role follows from the template rather than from the request or from this emulator's own
/// state.
const DEFAULT_TEST_ROLE_PREFIX: &str = "TestRole";

/// The IAM execution role a test configured from `entry` runs with, given the `roleName` the
/// request stated (`None` when it stated none).
///
/// `Test$roleName` is "the name of the IAM execution role used to run the test" and a run
/// reports it as "the IAM execution role name snapshotted from the test", while `CreateTest`'s
/// own `roleName` is OPTIONAL: a test therefore always runs with an execution role, so a
/// request that names one configures the test with it and one that names none takes the
/// template's own default ([`DEFAULT_TEST_ROLE_PREFIX`]). Resolved where the test is WRITTEN,
/// so the create and every later read of that test report the one role its runs will assume.
pub fn resolved_test_role_name(
    entry: &TestTemplateCatalogEntry,
    stated: Option<String>,
) -> Option<String> {
    Some(stated.unwrap_or_else(|| default_test_role_name(entry)))
}

/// The name of `entry`'s default execution role — see [`DEFAULT_TEST_ROLE_PREFIX`].
///
/// The template's name is read as the words it is written in (every run of characters that
/// are not letters or digits separates two words), each capitalised, so the result carries
/// only characters `IamRoleName`'s pattern admits however the name is punctuated.
fn default_test_role_name(entry: &TestTemplateCatalogEntry) -> String {
    let mut role_name = String::from(DEFAULT_TEST_ROLE_PREFIX);
    for word in entry
        .name
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            role_name.push(first.to_ascii_uppercase());
            role_name.push_str(characters.as_str());
        }
    }
    role_name
}

/// The refusal MESSAGE for a `testTemplateArn` that names no published template, as the
/// operations that CONFIGURE a test from one word it.///
/// Fixed text for this error class: a caller fixes this by naming a template the service
/// publishes, so neither the ARN it supplied nor any part of it is in the sentence.
pub const TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE: &str =
    "The specified test template does not exist. Verify the test template ARN and try again.";

/// The refusal MESSAGE for a service whose policy puts no multi-AZ RTO in force, for a
/// template that measures recovery against one.
///
/// Fixed text for this error class: what the template requires and what to do about it. The
/// service, its policy and the template are no part of it — the caller fixes this by
/// configuring the objective on the policy the service references.
pub const MULTI_AZ_RTO_REQUIRED_MESSAGE: &str =
    "The test template requires a policy with Multi-AZ RTO configured. Configure Multi-AZ RTO \
     on the service's policy and try again.";

/// The refusal MESSAGE for a service whose resources live in a single Region, for a template
/// that exercises Multi-Region operation. Fixed text for this error class, for the reason
/// [`MULTI_AZ_RTO_REQUIRED_MESSAGE`] is.
pub const MULTI_REGION_RESOURCES_REQUIRED_MESSAGE: &str =
    "The test template requires the service to have resources configured in multiple Regions. \
     Add resources in the required Regions and try again.";

/// How many Regions a service's resources have to be configured in before a Multi-Region
/// template can be exercised on it: more than one, which is what "multiple Regions" is.
const MULTIPLE_REGIONS: usize = 2;

/// `ValidationExceptionReason`'s value for a member whose value is not one the named
/// template accepts — one of the modelled `VALIDATION_EXCEPTION_REASON_VALUES`.
const INVALID_FIELD_VALUE: &str = "INVALID_FIELD_VALUE";

/// One fault action a test template runs, as the modelled `TestAction` describes it
/// ("Represents a fault action that a test runs, along with the resource type it targets").
///
/// SOURCE of the ids: the AWS Fault Injection Service actions each capability is exercised
/// with, under the ids FIS publishes them as. `resourceType` is the CloudFormation type of
/// the resource the action targets — the vocabulary this service names resource types in
/// everywhere else (`ListResources`' own `resourceTypes` filter is "the CloudFormation
/// resource types"). The actions are the TEMPLATE's — a test runs the actions of the template
/// it was configured from — so they are declared on the catalog row rather than per test.
#[derive(Debug, Clone, Copy)]
pub struct TestActionSpec {
    /// `TestAction$actionId` — "The identifier of the fault action."
    pub action_id: &'static str,
    /// `TestAction$description` — "A description of the fault action": what the action does
    /// to the resources it targets.
    pub description: &'static str,
    /// `TestAction$resourceType` — "The resource type that the action targets."
    pub resource_type: &'static str,
}

impl TestActionSpec {
    /// This row as the modelled `TestAction` a test and its template both report.
    fn to_action(self) -> TestAction {
        TestAction {
            action_id: self.action_id.to_string(),
            description: Some(self.description.to_string()),
            resource_type: self.resource_type.to_string(),
        }
    }
}

/// The fault actions `entry` runs, as the modelled `TestActionList` both `TestTemplate` and
/// `Test` carry them: one list, so a test cannot report actions its template does not run.
pub fn template_actions(entry: &TestTemplateCatalogEntry) -> Vec<TestAction> {
    entry
        .actions
        .iter()
        .map(|action| action.to_action())
        .collect()
}

/// One parameter a test template declares, as the modelled `TestTemplateParameter` describes
/// it ("Describes a parameter accepted by a test template").
#[derive(Debug, Clone, Copy)]
pub struct TestTemplateParameterSpec {
    /// `TestTemplateParameter$name` — "The name of the parameter", and the key a
    /// `TestParameters` entry carries it under.
    pub name: &'static str,
    /// `TestTemplateParameter$description`.
    pub description: &'static str,
    /// `TestTemplateParameter$type` — one of the [`PARAMETER_TYPE_STRING`] values.
    pub parameter_type: &'static str,
    /// `TestTemplateParameter$required` — "Indicates whether the parameter is required".
    pub required: bool,
    /// `TestTemplateParameter$maxValues` — "The maximum number of values the parameter
    /// accepts", or `None` for one the template sets no ceiling of its own on (the modelled
    /// `StringList` bound of 10 values still holds at the boundary).
    pub max_values: Option<i32>,
}

impl TestTemplateParameterSpec {
    /// This row as the modelled `TestTemplateParameter` a full template read reports.
    ///
    /// `defaultValue` is left ABSENT: the catalog declares no default for any of these
    /// parameters, and a create stores the values the request supplied, so reporting one
    /// would report a value no test would be configured with.
    fn to_parameter(self) -> TestTemplateParameter {
        TestTemplateParameter {
            name: self.name.to_string(),
            description: Some(self.description.to_string()),
            r#type: self.parameter_type.to_string(),
            required: self.required,
            default_value: None,
            max_values: self.max_values,
        }
    }
}

/// The state a template requires OF THE SERVICE it is configured on, beyond the references
/// resolving.
///
/// A test template "defines which resilience capability to validate", so what it needs of
/// the service follows from that capability and from nothing about the request: a template
/// is one of these whichever caller configures it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplatePrecondition {
    /// Nothing beyond the service existing — the capability is exercised against the
    /// service as it stands.
    None,
    /// The service's resilience policy has to put a multi-AZ RTO in force: the capability is
    /// recovery within a Region, which is measured against that recovery-time objective.
    MultiAzRto,
    /// The service's resources have to be configured in more than one Region: the capability
    /// is Multi-Region operation, which a single-Region service has nothing to exercise.
    MultiRegionResources,
}

/// The refusal a template's precondition answers a service that does not satisfy it with, or
/// `None` when the service is in the state the template requires.
///
/// `effective` is the service's `EffectivePolicyValues` — the objectives every policy that
/// reaches it puts in force — so one reading covers every way the multi-AZ RTO can be
/// missing: no policy attached, a `policyArn` that resolves to no stored policy, and a
/// policy that states other targets but not this one.
pub fn precondition_rejection(
    entry: &TestTemplateCatalogEntry,
    service: &ServiceRecord,
    effective: &EffectivePolicyValues,
) -> Option<ValidationException> {
    let message = match entry.precondition {
        TemplatePrecondition::None => return None,
        TemplatePrecondition::MultiAzRto => {
            if effective
                .multi_az_rto
                .as_ref()
                .is_some_and(|target| target.value.is_some())
            {
                return None;
            }
            MULTI_AZ_RTO_REQUIRED_MESSAGE
        }
        TemplatePrecondition::MultiRegionResources => {
            if service.regions.len() >= MULTIPLE_REGIONS {
                return None;
            }
            MULTI_REGION_RESOURCES_REQUIRED_MESSAGE
        }
    };
    Some(state_not_ready(message))
}

/// A `ValidationException` for a request whose own fields are all well formed and whose
/// SURROUNDING state is not ready for it.
///
/// `reason` classifies the VALUE of a request field (invalid, duplicated, missing) and
/// `fieldList` carries a sentence per field: neither states this refusal — no field of the
/// request is wrong — so the message carries it alone.
fn state_not_ready(message: &str) -> ValidationException {
    ValidationException {
        message: message.to_string(),
        reason: None,
        field_list: None,
    }
}

/// The refusal the parameter map a test is CREATED with is answered with, or `None` when the
/// request configures `entry` with values it accepts.
///
/// A create states the test's WHOLE configuration — there is no stored map for it to leave
/// alone — so a request that states no `parameters` member at all states the EMPTY map: a
/// parameter the template requires is missing from it exactly as it is from a map that leaves
/// the key out, and the create is refused rather than storing a test the template's own
/// schema says is not configured. An UPDATE states a patch of a configuration that already
/// exists, which is why [`parameter_rejection`] reads an absent map there as "keep the stored
/// one".
pub fn created_parameter_rejection(
    entry: &TestTemplateCatalogEntry,
    parameters: Option<&HashMap<String, Vec<String>>>,
) -> Option<ValidationException> {
    let empty = HashMap::new();
    parameter_rejection(entry, Some(parameters.unwrap_or(&empty)))
}

/// The refusal a parameter map that breaks `entry`'s declared parameter schema is answered
/// with, or `None` when every value the map carries is one the template accepts.
///
/// The classes are checked in the order a caller can act on them: a key the template does
/// not declare at all, then each supplied value against the parameter it was supplied for
/// (how many values it may carry, then whether the values have its type), then a required
/// parameter the map leaves out. Each refusal names the parameter the request supplied (or
/// failed to) and the template's own ceiling for it; nothing else varies.
///
/// `parameters` is the map as the request stated it — `None` for a request that states no
/// parameter map at all, which for an update is "leave the stored map alone" and so cannot
/// break the contract. A CREATE states no stored map to leave alone, so it reads an absent
/// map through [`created_parameter_rejection`] instead.
pub fn parameter_rejection(
    entry: &TestTemplateCatalogEntry,
    parameters: Option<&HashMap<String, Vec<String>>>,
) -> Option<ValidationException> {
    let supplied = parameters?;

    // A key the template does not declare names no parameter of the test, so the refusal
    // reports what the template DOES accept, in a stable (alphabetical) order rather than
    // the request map's own iteration order.
    if supplied
        .keys()
        .any(|key| declared(entry, key).is_none())
    {
        let declared_names: BTreeSet<&str> = entry
            .parameters
            .iter()
            .map(|parameter| parameter.name)
            .collect();
        let valid: Vec<&str> = declared_names.into_iter().collect();
        return Some(invalid_parameter(format!(
            "Unknown parameter provided. Valid parameters for this template: {}.",
            valid.join(", ")
        )));
    }

    // Walked in the TEMPLATE's declared order, so a map that breaks the contract in more
    // than one way is refused the same way every time however the map was serialized.
    for parameter in entry.parameters {
        let Some(values) = supplied.get(parameter.name) else {
            continue;
        };
        if let Some(max_values) = parameter.max_values {
            if values.len() > max_values as usize {
                return Some(invalid_parameter(format!(
                    "Parameter '{}' exceeds maximum of {max_values} values.",
                    parameter.name
                )));
            }
        }
        if parameter.parameter_type == PARAMETER_TYPE_INTEGER
            && values.iter().any(|value| value.parse::<i64>().is_err())
        {
            return Some(invalid_parameter(format!(
                "Parameter '{}' must be a valid integer.",
                parameter.name
            )));
        }
    }

    // A required parameter is required of the whole map, so this is read last: a map that
    // also breaks one of the rules above is refused for that, which is what the caller has
    // to fix first.
    for parameter in entry.parameters {
        if parameter.required && !supplied.contains_key(parameter.name) {
            return Some(invalid_parameter(format!(
                "The '{}' parameter is required.",
                parameter.name
            )));
        }
    }
    None
}

/// The parameter `entry` declares under `name`, if it declares one at all.
fn declared<'a>(
    entry: &'a TestTemplateCatalogEntry,
    name: &str,
) -> Option<&'a TestTemplateParameterSpec> {
    entry
        .parameters
        .iter()
        .find(|parameter| parameter.name == name)
}

/// A `ValidationException` for a request whose `parameters` map states a value the named
/// template does not accept.
///
/// `reason` is the modelled classification of exactly that — a field whose VALUE is invalid
/// — and `fieldList` names the member the value arrived on, so a client can route the
/// refusal to the input it came from rather than parsing the sentence.
fn invalid_parameter(message: String) -> ValidationException {
    ValidationException {
        message,
        reason: Some(INVALID_FIELD_VALUE.to_string()),
        field_list: None,
    }
}

/// The catalog row `entry` as the modelled `TestTemplate` `GetTestTemplate` reports, for a
/// request signed for `region`.
///
/// `actions` is the fault actions the row declares ([`template_actions`]) — the same list a
/// test configured from the template reports, because those are the actions that test runs.
pub fn to_test_template(entry: &TestTemplateCatalogEntry, region: &str) -> TestTemplate {
    TestTemplate {
        test_template_arn: test_template_arn(region, entry.resource_id),
        name: entry.name.to_string(),
        description: Some(entry.description.to_string()),
        parameters: Some(
            entry
                .parameters
                .iter()
                .map(|parameter| parameter.to_parameter())
                .collect(),
        ),
        actions: Some(template_actions(entry)),
    }
}

/// The refusal a READ of a test template that names no published one is answered with.
///
/// A reader of a template reports which template was not found, so the message names it —
/// the template's own identifier, without the revision code the catalog's resource id
/// carries after it, because that identifier is what a caller asked for. The operations that
/// CONFIGURE a test from a template word their refusal differently
/// ([`TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE`]): there, the caller is told to verify the ARN it
/// supplied rather than which template is missing.
pub fn test_template_read_not_found(arn: &str) -> ResourceNotFoundException {
    let identifier = template_identifier(arn);
    ResourceNotFoundException {
        message: not_found_message(TEST_TEMPLATE_LABEL, identifier),
        resource_id: Some(identifier.to_string()),
        resource_type: Some(TEST_TEMPLATE_RESOURCE_TYPE.to_string()),
    }
}

/// The identifier of the template a test-template ARN names: its catalog id up to the
/// revision code — `test-template/<identifier>:<revision>` — which is the template itself
/// rather than one published revision of it.
fn template_identifier(arn: &str) -> &str {
    let catalog_id = super::service_tests::template_id_of(arn);
    catalog_id
        .split_once(':')
        .map_or(catalog_id, |(identifier, _revision)| identifier)
}
