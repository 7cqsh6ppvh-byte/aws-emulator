// SPDX-License-Identifier: CC0-1.0

//! The PARAMETER slice of a pipeline run: the parameters a started execution ran with, as
//! the control plane reports them back.
//!
//! A run's parameters are the ones its pipeline definition declares, each resolved to the
//! value the start call assigned it or, where it assigned none, to the default the
//! definition declared — the very map the run's condition steps are evaluated against
//! ([`pipeline_parameter_values`]). This module turns that map into the modelled
//! `Parameter` records a reader answers with, so the values a run is reported to carry and
//! the values it really ran with cannot disagree.

use super::*;

/// The parameters a run carries, in the order its definition declares them.
///
/// Reported from the definition rather than from the start call's own list, because a run
/// carries every parameter its pipeline declares: one the call assigned no value to still
/// ran with the default the definition gave it. A parameter the definition declared
/// without a default and the call assigned nothing to has no value at all, so it is left
/// out rather than reported with an invented one — `Parameter$Value` is modelled required.
///
/// Declaration order is a total order over the names of one definition (a name is declared
/// once, and a repeat of it declares nothing further), so a page boundary resolved against
/// a freshly computed result set lands in the same place.
#[must_use]
pub fn pipeline_execution_parameters(definition: &str, assigned: &[Parameter]) -> Vec<Parameter> {
    let values = pipeline_parameter_values(definition, assigned);
    let mut reported: Vec<Parameter> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for name in pipeline_definition_parameter_names(definition) {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(value) = values.get(&name) {
            reported.push(Parameter {
                name,
                value: parameter_value_text(value),
            });
        }
    }
    reported
}

/// A resolved parameter value as `Parameter$Value` carries it: the literal value, which
/// the model types as text whatever the definition declared the parameter as.
///
/// A definition writes a default as JSON, so an integer, a float or a boolean parameter
/// arrives here as that JSON value and is reported as the text that spells it; a string
/// arrives as itself and keeps its own text rather than the quoted JSON of it. Anything
/// else is reported as the JSON the definition wrote, which loses nothing of a value no
/// parameter type declares.
fn parameter_value_text(value: &::serde_json::Value) -> String {
    match value {
        ::serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A definition declaring `parameters`, each an entry as the SageMaker Python SDK
    /// serialises one (`Name`, `Type` and an optional `DefaultValue`).
    fn definition(parameters: ::serde_json::Value) -> String {
        ::serde_json::json!({
            "Version": "2020-12-01",
            "Metadata": {},
            "Parameters": parameters,
            "Steps": [],
        })
        .to_string()
    }

    /// An assignment of `value` to the parameter `name`, as a start call carries one.
    fn assigned(name: &str, value: &str) -> Parameter {
        Parameter {
            name: name.to_string(),
            value: value.to_string(),
        }
    }

    /// One case: its name, the definition the run is of, what the start call assigned and
    /// the `(name, value)` pairs the run then carries.
    type Row = (&'static str, String, Vec<Parameter>, Vec<(&'static str, &'static str)>);

    /// RULE: a run carries every parameter its definition declares, resolved to the value
    /// the start call assigned it and otherwise to the declared default, in declaration
    /// order; a parameter with neither is carried by nothing.
    #[test]
    fn a_run_carries_its_definitions_parameters_resolved() {
        // Rows span the declared types (string, integer, float, boolean), whether the run
        // assigned a value, whether the declaration carried a default, and the declaration
        // order.
        let cases: Vec<Row> = vec![
            (
                "no-parameters-declared",
                definition(::serde_json::json!([])),
                vec![assigned("Absent", "ignored")],
                vec![],
            ),
            (
                "defaults-of-every-declared-type",
                definition(::serde_json::json!([
                    { "Name": "Text", "Type": "String", "DefaultValue": "alpha" },
                    { "Name": "Count", "Type": "Integer", "DefaultValue": 7 },
                    { "Name": "Ratio", "Type": "Float", "DefaultValue": 0.5 },
                    { "Name": "Enabled", "Type": "Boolean", "DefaultValue": true },
                ])),
                vec![],
                vec![
                    ("Text", "alpha"),
                    ("Count", "7"),
                    ("Ratio", "0.5"),
                    ("Enabled", "true"),
                ],
            ),
            (
                "assignment-overrides-the-default",
                definition(::serde_json::json!([
                    { "Name": "Text", "Type": "String", "DefaultValue": "alpha" },
                    { "Name": "Count", "Type": "Integer", "DefaultValue": 7 },
                ])),
                vec![assigned("Count", "11")],
                vec![("Text", "alpha"), ("Count", "11")],
            ),
            (
                "declared-without-a-default",
                definition(::serde_json::json!([
                    { "Name": "Unset", "Type": "String" },
                    { "Name": "Assigned", "Type": "String" },
                ])),
                vec![assigned("Assigned", "given")],
                vec![("Assigned", "given")],
            ),
            (
                "declaration-order-is-kept",
                definition(::serde_json::json!([
                    { "Name": "Zulu", "Type": "String", "DefaultValue": "z" },
                    { "Name": "Alpha", "Type": "String", "DefaultValue": "a" },
                ])),
                vec![],
                vec![("Zulu", "z"), ("Alpha", "a")],
            ),
            (
                "a-definition-that-is-no-document",
                "not a definition".to_string(),
                vec![assigned("Text", "alpha")],
                vec![],
            ),
        ];

        for (case, definition, assignments, expected) in cases {
            let reported = pipeline_execution_parameters(&definition, &assignments);
            let actual: Vec<(&str, &str)> = reported
                .iter()
                .map(|parameter| (parameter.name.as_str(), parameter.value.as_str()))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
