// SPDX-License-Identifier: CC0-1.0

//! The PIPELINE VARIABLE slice of a pipeline run: the ONE reading of the schema's
//! `{"Get": "<reference>"}` form, and the substitution a run makes of it.
//!
//! A pipeline definition does not only carry literals. Wherever a value may stand, the
//! schema admits a pipeline-variable reference — `{"Get": "Parameters.<name>"}` — which
//! stands for the value the RUN resolves that reference to: the value the start call
//! assigned the parameter, or the `DefaultValue` the definition declared for it
//! ([`pipeline_parameter_values`]). The service substitutes it when the execution runs, so
//! nothing a run performs, hands over or reports carries the expression: a worker handed a
//! callback step's `Arguments` reads the ticket id, the Amazon S3 URI or the destination
//! itself, not a JSON object describing where that value was to come from.
//!
//! The substitution is therefore made over the WHOLE document a run performs
//! ([`performed_pipeline_step_declarations`]) rather than at the one member a caller
//! happened to write a reference in: a reference may sit anywhere — a step's `Arguments`, a
//! callback step's `SqsQueueUrl`, a fail step's `ErrorMessage`, a condition's operands,
//! nested inside any object or list of them — and it means the same thing in every one of
//! those places.
//!
//! A reference this run resolves NOTHING for is left exactly as the definition wrote it:
//! one addressing another step's properties or the execution names something no step of this
//! emulator produced, and one addressing a parameter that carries neither an assignment nor
//! a default has no value at all. Substituting an invented value there would hand a worker a
//! value the caller never named.
//!
//! ## What one substitution pass may cost
//!
//! A substitution REPLACES a short reference with a value, so it is the one step here that
//! can make a document larger than the text it was read from, and both factors of that
//! growth are the caller's: how many references a definition writes, and how long the value
//! each one stands for is. Three bounds cap the PRODUCT before anything is copied
//! ([`MAX_SUBSTITUTED_VARIABLE_LEN`], [`MAX_PIPELINE_VARIABLE_EXPANSION`],
//! [`MAX_PIPELINE_VARIABLE_DEPTH`]), and a reference the bounds stop is left as written —
//! the same answer this reading already gives a reference it resolves nothing for. They are
//! the emulator's own bounds on one definition, the way the step and dependency counts one
//! definition is validated under are, so one request's work stays proportional to the
//! document it was read from however large the megabyte the modelled member admits is.

use super::*;

/// How deep a document may nest before this substitution stops descending and leaves the
/// subtree as written: a reference inside a list inside an object is ordinary, and a tower
/// of them deeper than this is a document no pipeline author writes.
///
/// Bounded so a definition — whose modelled length admits a megabyte — cannot drive the
/// walk into unbounded recursion, exactly as the condition walk's own
/// `MAX_CONDITION_DEPTH` bounds the nesting of a condition.
const MAX_PIPELINE_VARIABLE_DEPTH: usize = 32;

/// The longest value ONE reference may be substituted by, in the characters its JSON text
/// carries.
///
/// A pipeline parameter holds the kind of value a start call may assign it, and
/// `Parameter$Value` is modelled `String1024` (`len 0..1024`,
/// `smithy_query(query="shape",shape="Parameter")`): no caller can assign a longer one. A
/// `DefaultValue` the definition itself wrote is under no such bound, so one past it is NOT
/// substituted — the reference is left as written rather than copied into the document at
/// every place it appears.
const MAX_SUBSTITUTED_VARIABLE_LEN: usize = 1_024;

/// The most characters all of one document's substitutions together may ADD to it.
///
/// `PipelineDefinition` is modelled `len 1..1048576`, so this is the length a whole
/// definition may carry: the document a run performs therefore stays within twice the bound
/// the text it was read from was accepted under, whatever number of references that text
/// packs into it. Once the budget is spent the remaining references are left as written.
const MAX_PIPELINE_VARIABLE_EXPANSION: usize = 1_048_576;

/// The reference `value` IS, where it is one: a definition writes a pipeline variable as the
/// schema's `{"Get": "<reference>"}`, so an object carrying that key names a value to be
/// substituted and everything else is a value of its own.
#[must_use]
pub fn pipeline_variable_reference(value: &::serde_json::Value) -> Option<&str> {
    value
        .as_object()?
        .get(PIPELINE_PROPERTY_REFERENCE_KEY)
        .and_then(::serde_json::Value::as_str)
}

/// The parameter `reference` addresses, where it addresses one at all: the only references a
/// run has values for are the pipeline's own parameters (see this module's header).
#[must_use]
fn referenced_parameter(reference: &str) -> Option<&str> {
    reference.strip_prefix(PIPELINE_PARAMETER_REFERENCE_PREFIX)
}

/// The value a run carrying `parameters` substitutes for `reference`, or `None` where it
/// resolves nothing for it (see this module's header).
///
/// The single-value reading, for a caller that resolves ONE reference it already holds — a
/// condition's operand ([`pipeline_conditions_hold`]). A whole document goes through
/// [`resolve_pipeline_variables`], which bounds what the substitutions together may cost.
#[must_use]
pub fn resolved_pipeline_variable(
    reference: &str,
    parameters: &BTreeMap<String, ::serde_json::Value>,
) -> Option<::serde_json::Value> {
    parameters.get(referenced_parameter(reference)?).cloned()
}

/// One value this pass may substitute: the value itself and the characters its JSON text
/// carries, measured ONCE per parameter rather than at every reference to it.
struct Substitution<'a> {
    value: &'a ::serde_json::Value,
    length: usize,
}

/// `document` with every pipeline-variable reference inside it replaced by the value a run
/// carrying `parameters` resolves it to.
///
/// A substituted value is NOT walked again: it is a value the run already resolved, so
/// nothing inside it is a reference of this definition's. What the substitutions together
/// may add to the document is bounded — see this module's header — and a reference a bound
/// stops is left as the definition wrote it.
#[must_use]
pub fn resolve_pipeline_variables(
    document: &::serde_json::Value,
    parameters: &BTreeMap<String, ::serde_json::Value>,
) -> ::serde_json::Value {
    // Measured, and the over-long dropped, BEFORE the walk: a value no reference may be
    // substituted by is not one the walk has to weigh again at every reference to it.
    let substitutions: BTreeMap<&str, Substitution<'_>> = parameters
        .iter()
        .filter_map(|(name, value)| {
            let length = value.to_string().len();
            (length <= MAX_SUBSTITUTED_VARIABLE_LEN)
                .then_some((name.as_str(), Substitution { value, length }))
        })
        .collect();
    let mut budget = MAX_PIPELINE_VARIABLE_EXPANSION;
    resolve_at_depth(document, &substitutions, &mut budget, 1)
}

/// See [`resolve_pipeline_variables`]: one level of the walk, which stops descending at
/// [`MAX_PIPELINE_VARIABLE_DEPTH`] and substitutes only while `budget` characters are left
/// to add.
fn resolve_at_depth(
    value: &::serde_json::Value,
    substitutions: &BTreeMap<&str, Substitution<'_>>,
    budget: &mut usize,
    depth: usize,
) -> ::serde_json::Value {
    if depth > MAX_PIPELINE_VARIABLE_DEPTH {
        return value.clone();
    }
    match value {
        ::serde_json::Value::Object(members) => {
            if let Some(substitution) = pipeline_variable_reference(value)
                .and_then(referenced_parameter)
                .and_then(|parameter| substitutions.get(parameter))
                .filter(|substitution| substitution.length <= *budget)
            {
                *budget -= substitution.length;
                return substitution.value.clone();
            }
            ::serde_json::Value::Object(
                members
                    .iter()
                    .map(|(key, member)| {
                        (
                            key.clone(),
                            resolve_at_depth(member, substitutions, budget, depth + 1),
                        )
                    })
                    .collect(),
            )
        }
        ::serde_json::Value::Array(entries) => ::serde_json::Value::Array(
            entries
                .iter()
                .map(|entry| resolve_at_depth(entry, substitutions, budget, depth + 1))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// The steps a run PERFORMS: the steps `definition` declares, read off the document with
/// every pipeline-variable reference substituted by the value the run carrying `parameters`
/// resolved it to.
///
/// The one reading both the start and the step dispatch take, so every member a step is
/// performed from carries a value: a callback step's `Arguments` and `SqsQueueUrl`, a fail
/// step's `ErrorMessage`, a condition's operands. The STORED definition is left untouched —
/// `DescribePipelineDefinitionForExecution` reports the definition the run was started with,
/// which is the document the caller wrote — and the substituted document is read directly
/// rather than written back out as text, so nothing is serialised and parsed a second time.
///
/// A text that does not parse declares no steps, exactly as
/// [`pipeline_definition_step_declarations`] answers for one: a definition is validated when
/// the pipeline is written, so there is nothing to perform in one that is not a document.
#[must_use]
pub fn performed_pipeline_step_declarations(
    definition: &str,
    parameters: &BTreeMap<String, ::serde_json::Value>,
) -> Vec<PipelineStepDeclaration> {
    let Ok(parsed) = ::serde_json::from_str::<::serde_json::Value>(definition) else {
        return Vec::new();
    };
    pipeline_definition_step_declarations_of(&resolve_pipeline_variables(&parsed, parameters))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A parameter map from `(name, value)` pairs, the values as the run resolved them.
    fn parameters(pairs: &[(&str, ::serde_json::Value)]) -> BTreeMap<String, ::serde_json::Value> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone()))
            .collect()
    }

    /// RULE: a `{"Get": "Parameters.<name>"}` reference stands for the value the run
    /// resolved that parameter to, wherever in a document it sits — and a reference the run
    /// resolves nothing for is left as written.
    #[test]
    fn a_reference_is_substituted_by_the_value_the_run_resolved() {
        let values = parameters(&[
            ("Ticket", ::serde_json::json!("T-1")),
            ("Retries", ::serde_json::json!(3)),
            ("Queue", ::serde_json::json!("https://sqs.us-east-1.amazonaws.com/1/q")),
        ]);
        // Rows differ along WHERE the reference sits (the whole value, a member, a list
        // entry, a key of a nested object, the document itself), the type of the value it
        // stands for, and whether the run resolves it at all.
        let rows: Vec<(&str, ::serde_json::Value, ::serde_json::Value)> = vec![
            (
                "a reference as a member's whole value",
                ::serde_json::json!({ "ticket": { "Get": "Parameters.Ticket" } }),
                ::serde_json::json!({ "ticket": "T-1" }),
            ),
            (
                "a reference standing for a number",
                ::serde_json::json!({ "retries": { "Get": "Parameters.Retries" } }),
                ::serde_json::json!({ "retries": 3 }),
            ),
            (
                "a reference as the whole document",
                ::serde_json::json!({ "Get": "Parameters.Ticket" }),
                ::serde_json::json!("T-1"),
            ),
            (
                "a reference inside a list",
                ::serde_json::json!({ "tickets": [{ "Get": "Parameters.Ticket" }, "fixed"] }),
                ::serde_json::json!({ "tickets": ["T-1", "fixed"] }),
            ),
            (
                "a reference nested several levels down",
                ::serde_json::json!({
                    "outer": { "inner": [{ "deep": { "Get": "Parameters.Queue" } }] },
                }),
                ::serde_json::json!({
                    "outer": {
                        "inner": [{ "deep": "https://sqs.us-east-1.amazonaws.com/1/q" }],
                    },
                }),
            ),
            (
                "several references in one document",
                ::serde_json::json!({
                    "ticket": { "Get": "Parameters.Ticket" },
                    "retries": { "Get": "Parameters.Retries" },
                }),
                ::serde_json::json!({ "ticket": "T-1", "retries": 3 }),
            ),
            (
                "a document carrying no reference at all",
                ::serde_json::json!({ "ticket": "literal", "count": [1, 2] }),
                ::serde_json::json!({ "ticket": "literal", "count": [1, 2] }),
            ),
            (
                "a reference to a parameter the run resolves nothing for",
                ::serde_json::json!({ "ticket": { "Get": "Parameters.Unset" } }),
                ::serde_json::json!({ "ticket": { "Get": "Parameters.Unset" } }),
            ),
            (
                "a reference to something other than a parameter",
                ::serde_json::json!({ "model": { "Get": "Steps.Train.ModelArtifacts" } }),
                ::serde_json::json!({ "model": { "Get": "Steps.Train.ModelArtifacts" } }),
            ),
        ];

        for (case, document, expected) in rows {
            let actual = resolve_pipeline_variables(&document, &values);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected} for {document}, got {actual}"
            );
        }
    }

    /// RULE: what the substitutions of one document may add to it is bounded, and a
    /// reference a bound stops is left as the definition wrote it — so no document a caller
    /// can write makes one request copy without end.
    #[test]
    fn the_substitutions_of_one_document_are_bounded() {
        // A value no start call could assign (`Parameter$Value` is `len 0..1024`) is never
        // substituted; one at the bound still is.
        let at_the_bound = "v".repeat(MAX_SUBSTITUTED_VARIABLE_LEN - 2);
        let past_the_bound = "v".repeat(MAX_SUBSTITUTED_VARIABLE_LEN + 1);
        let values = parameters(&[
            ("AtTheBound", ::serde_json::json!(at_the_bound)),
            ("PastTheBound", ::serde_json::json!(past_the_bound)),
        ]);
        let document = ::serde_json::json!({
            "at": { "Get": "Parameters.AtTheBound" },
            "past": { "Get": "Parameters.PastTheBound" },
        });
        let resolved = resolve_pipeline_variables(&document, &values);
        assert_eq!(
            resolved.get("at").and_then(::serde_json::Value::as_str),
            Some(at_the_bound.as_str()),
            "case \"at the bound\": a value a start could assign is substituted, got \
             {resolved}"
        );
        assert_eq!(
            resolved.get("past"),
            document.get("past"),
            "case \"past the bound\": a value longer than one a start could assign is left \
             as written, got {resolved}"
        );

        // The references of one document together add no more than the budget: the rest are
        // left as written, so the resolved document cannot grow without end.
        let one = "w".repeat(MAX_SUBSTITUTED_VARIABLE_LEN - 2);
        let values = parameters(&[("Big", ::serde_json::json!(one))]);
        let references = 4 * MAX_PIPELINE_VARIABLE_EXPANSION / MAX_SUBSTITUTED_VARIABLE_LEN;
        let document = ::serde_json::Value::Array(
            (0..references)
                .map(|_| ::serde_json::json!({ "Get": "Parameters.Big" }))
                .collect(),
        );
        let resolved = resolve_pipeline_variables(&document, &values);
        let substituted = resolved
            .as_array()
            .expect("the resolved document is the list it was read from")
            .iter()
            .filter(|entry| entry.is_string())
            .count();
        assert!(
            substituted > 0 && substituted * MAX_SUBSTITUTED_VARIABLE_LEN
                <= MAX_PIPELINE_VARIABLE_EXPANSION,
            "case \"the expansion budget\": expected the substitutions to stop inside the \
             budget of {MAX_PIPELINE_VARIABLE_EXPANSION} characters, got {substituted} of \
             {references} substituted"
        );

        // A document nested past the depth bound is answered as written rather than walked
        // without end.
        let mut deep = ::serde_json::json!({ "Get": "Parameters.Big" });
        for _ in 0..=MAX_PIPELINE_VARIABLE_DEPTH {
            deep = ::serde_json::json!({ "nested": deep });
        }
        assert_eq!(
            resolve_pipeline_variables(&deep, &values),
            deep,
            "case \"past the depth bound\": a document nested deeper than the walk \
             descends is answered as written"
        );
    }

    /// RULE: the steps a run performs are read off the stored definition with its pipeline
    /// variables substituted — at every member a reference may sit in — and a text that is
    /// no document declares no steps.
    #[test]
    fn the_steps_a_run_performs_carry_values_rather_than_references() {
        let definition = ::serde_json::json!({
            "Version": PIPELINE_DEFINITION_VERSION,
            "Parameters": [{ "Name": "Ticket", "Type": "String", "DefaultValue": "none" }],
            "Steps": [{
                "Name": "AwaitApproval",
                "Type": PIPELINE_CALLBACK_STEP_TYPE,
                "SqsQueueUrl": { "Get": "Parameters.Queue" },
                "Arguments": { "ticket": { "Get": "Parameters.Ticket" } },
            }],
        })
        .to_string();
        let values = parameters(&[
            ("Ticket", ::serde_json::json!("T-9")),
            ("Queue", ::serde_json::json!("https://sqs.us-east-1.amazonaws.com/1/q")),
        ]);

        let declared = performed_pipeline_step_declarations(&definition, &values);
        let step = declared
            .first()
            .expect("the run performs the step the definition declares");
        assert_eq!(
            step.arguments,
            Some(::serde_json::json!({ "ticket": "T-9" })),
            "case \"arguments\": the step hands over the value, got {step:?}"
        );
        assert_eq!(
            step.sqs_queue_url.as_deref(),
            Some("https://sqs.us-east-1.amazonaws.com/1/q"),
            "case \"queue\": a queue written as a reference resolves, got {step:?}"
        );
        assert!(
            performed_pipeline_step_declarations("not a document", &values).is_empty(),
            "case \"unparsable\": a text that is no document declares no steps"
        );
    }
}
