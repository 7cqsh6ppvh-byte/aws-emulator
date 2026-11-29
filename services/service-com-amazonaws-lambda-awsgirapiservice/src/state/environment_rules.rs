// SPDX-License-Identifier: CC0-1.0

//! The rules an `Environment` a request carries is judged by, for every operation that
//! accepts one.
//!
//! Three questions, asked in the order a caller meets them:
//!
//! 1. the SHAPE of each variable's name — the `@pattern` the map's key shape declares, which
//!    no walk ahead of a handler applies ([`environment_key_shape_refusal`]);
//! 2. the names Lambda RESERVES for the runtime, which a configuration may not set;
//! 3. the published 4 KB quota on the variables in aggregate.
//!
//! The first is a fact of the request's shape and is answered the way the request boundary
//! answers one (a 400 `ValidationException`); the other two are Lambda's own rules about what
//! an environment MEANS and carry its own sentences
//! ([`environment_variables`]) under the modelled `InvalidParameterValueException`.
//! Every operation that accepts an `Environment` asks all three, so one set of variables
//! cannot be judged two ways.

use super::*;

/// AWS's published Lambda quota for environment variables: 4 KB for all of a function's
/// environment variables combined.
pub const MAX_ENVIRONMENT_BYTES: usize = 4 * 1024;

/// The environment variable names Lambda sets itself and will not let a function's
/// configuration set.
///
/// The Lambda Developer Guide's "Use Lambda environment variables" lists these as the
/// RESERVED runtime environment variables: "Lambda reserves [them] … you cannot set these
/// keys in your function's configuration." The variables the runtime sets that the guide
/// does NOT reserve (`TZ`, `LANG`, `PATH`, `LD_LIBRARY_PATH`,
/// `AWS_XRAY_CONTEXT_MISSING`, the X-Ray daemon address and port) are deliberately absent:
/// a function may set those, and the run's own environment applies its value
/// (`crate::state::execution`). A request naming a reserved key is refused whole, so the
/// function keeps the environment it had.
const RESERVED_ENVIRONMENT_KEYS: &[&str] = &[
    "AWS_ACCESS_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_DEFAULT_REGION",
    "AWS_EXECUTION_ENV",
    "AWS_LAMBDA_FUNCTION_MEMORY_SIZE",
    "AWS_LAMBDA_FUNCTION_NAME",
    "AWS_LAMBDA_FUNCTION_VERSION",
    "AWS_LAMBDA_INITIALIZATION_TYPE",
    "AWS_LAMBDA_LOG_GROUP_NAME",
    "AWS_LAMBDA_LOG_STREAM_NAME",
    "AWS_LAMBDA_RUNTIME_API",
    "AWS_REGION",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SECRET_KEY",
    "AWS_SESSION_TOKEN",
    "LAMBDA_RUNTIME_DIR",
    "LAMBDA_TASK_ROOT",
    "_HANDLER",
    "_X_AMZN_TRACE_ID",
];

/// How large a set of environment variables measures against the budget: the UTF-8 bytes of
/// the STRING those variables are, which is the JSON object of names and values they travel
/// as — `{"NAME":"VALUE","NAME":"VALUE"}`, each name and each value escaped as it is on the
/// wire.
///
/// The quota is on the variables "in aggregate" rather than on any one of them, and what
/// Lambda measures in aggregate is the one string it serializes them to: the refusal it
/// answers reports the SIZE of a measured string ([`environment_too_large_message`]), so the
/// punctuation that string carries — the braces, the quotes around each name and value, the
/// colon between them and the comma between entries — is measured beside their characters.
/// One quantity is therefore both compared against the budget and reported, and a set whose
/// rendering is inside the budget is accepted whatever its shape.
///
/// The rendering cannot fail for a map of strings; a serializer that nevertheless answered
/// nothing leaves the names and values themselves measured, which is never larger, so no set
/// is refused for a rendering that could not be produced.
#[must_use]
pub fn measured_environment_bytes(variables: &BTreeMap<String, String>) -> usize {
    match ::serde_json::to_string(variables) {
        Ok(rendered) => rendered.len(),
        Err(_) => variables
            .iter()
            .map(|(key, value)| key.len().saturating_add(value.len()))
            .fold(0_usize, usize::saturating_add),
    }
}

/// The refusal a set of environment variables past [`MAX_ENVIRONMENT_BYTES`] gets.
///
/// Fixed text, with the SIZE the quota was measured on as its one variable part: the bytes the
/// variables measure ([`measured_environment_bytes`]). That number is what tells a caller how
/// far over the limit it is, and it is the only part of the request the refusal carries — a
/// refusal that quoted the measured string itself would hand the whole environment back,
/// values included.
#[must_use]
pub fn environment_too_large_message(measured: usize) -> String {
    format!(
        "Lambda was unable to configure your environment variables because the environment \
         variables you have provided exceeded the 4KB limit. Measured size: {measured} bytes"
    )
}

/// The refusal a set of environment variables naming a key Lambda reserves gets.
///
/// Fixed text, with the reserved keys the REQUEST used as its one variable part — which is
/// what tells a caller which of its own variables to drop. Listed in the order
/// [`RESERVED_ENVIRONMENT_KEYS`] states, so one request is refused one way.
#[must_use]
pub fn reserved_environment_keys_message(reserved: &[&str]) -> String {
    format!(
        "Lambda was unable to configure your environment variables because the environment \
         variables you have provided contains reserved keys that are currently not supported \
         for modification. Reserved keys used in this request: {}",
        reserved.join(", ")
    )
}

/// The environment variables an `Environment` member asks a function to hold, ordered so
/// a read reports them deterministically.
///
/// `Err` carries the message of the refusal, in the words AWS gives each: the set names a
/// key Lambda reserves for the runtime, or it is larger than the documented quota. Both
/// state what Lambda could not do and then the part of the REQUEST that stopped it — the
/// reserved keys the request used, and the SIZE the set was measured at — so a caller can
/// see which of its own variables to change. Every operation that accepts an `Environment`
/// applies the same two rules, so the check lives here rather than once per operation.
pub fn environment_variables(
    environment: Option<&Environment>,
) -> Result<BTreeMap<String, String>, String> {
    let variables: BTreeMap<String, String> = environment
        .and_then(|environment| environment.variables.clone())
        .map(|variables| variables.into_iter().collect())
        .unwrap_or_default();
    // The reserved keys are checked FIRST: a request naming one is refused for the key
    // whatever the set's size, because the key is what the caller has to drop.
    let reserved: Vec<&str> = RESERVED_ENVIRONMENT_KEYS
        .iter()
        .copied()
        .filter(|key| variables.contains_key(*key))
        .collect();
    if !reserved.is_empty() {
        return Err(reserved_environment_keys_message(&reserved));
    }
    let measured = measured_environment_bytes(&variables);
    if measured > MAX_ENVIRONMENT_BYTES {
        return Err(environment_too_large_message(measured));
    }
    Ok(variables)
}

/// `EnvironmentVariableName`'s modelled `@pattern`, exactly as the model writes it: a letter
/// followed by one or more letters, digits or underscores.
///
/// Source: `smithy_query(query="shape", shape="EnvironmentVariableName")` —
/// `@pattern("^[a-zA-Z]([a-zA-Z0-9_])+$")` and `@sensitive`, which is also what the
/// `EnvironmentVariables` map declares for its key. The shape declares no `@length`, so the
/// clause below lists this one requirement and nothing more.
const ENVIRONMENT_VARIABLE_NAME_PATTERN: &str = r"^[a-zA-Z]([a-zA-Z0-9_])+$";

/// How a clause about an environment variable's name names the map it was held in: the
/// `Environment$Variables` member as a violation path spells it, which is the same for every
/// operation that takes one.
const ENVIRONMENT_VARIABLES_MEMBER: &str = "environment.variables";

/// [`ENVIRONMENT_VARIABLE_NAME_PATTERN`] as the framework's constraint walk reads it.
static ENVIRONMENT_VARIABLE_NAME_TRAITS: ::std::sync::LazyLock<::aws_smithy_schema::TraitMap> =
    ::std::sync::LazyLock::new(|| {
        let mut traits = ::aws_smithy_schema::TraitMap::new();
        traits.insert(Box::new(
            ::aws_smithy_schema_server::constraints::PatternTrait::new(
                ENVIRONMENT_VARIABLE_NAME_PATTERN,
            ),
        ));
        traits
    });

/// The key leaf of an `EnvironmentVariables` map, as the member it arrives on: a string shape
/// carrying the key shape's own traits, which is what the walk below runs over.
static ENVIRONMENT_VARIABLE_NAME_SCHEMA: ::std::sync::LazyLock<::aws_smithy_schema::Schema> =
    ::std::sync::LazyLock::new(|| {
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                "com.amazonaws.lambda#EnvironmentVariables$key",
                "com.amazonaws.lambda",
                ENVIRONMENT_VARIABLES_MEMBER,
            ),
            ::aws_smithy_schema::ShapeType::String,
            ENVIRONMENT_VARIABLES_MEMBER,
            0,
        )
        .with_traits(&ENVIRONMENT_VARIABLE_NAME_TRAITS)
    });

/// Whether `name` is inside the shape the model declares for an environment variable's name,
/// judged by the framework's own constraint walk — the same regular-expression engine a
/// reported member is judged by.
#[must_use]
pub fn is_shaped_environment_variable_name(name: &str) -> bool {
    use ::aws_smithy_schema::serde::ShapeSerializer as _;

    let mut validator = ::aws_smithy_schema_server::constraints::ValidatingSerializer::new();
    // Infallible: the validator accumulates violations instead of failing.
    let _ = validator.write_string(&ENVIRONMENT_VARIABLE_NAME_SCHEMA, name);
    validator.into_violations().is_empty()
}

/// The refusal a request whose `Environment$Variables` map carries a name outside its
/// modelled shape gets, or `None` when every name is inside it.
///
/// The framework's constraint walk captures a map entry's key as the path segment for that
/// entry's VALUE and never judges the key against the key shape's own constraints, so the
/// `@pattern` of this map's key has to be applied by the operation that accepts the map;
/// nothing else in the request walk will. A name outside it is otherwise STORED and reported
/// back as persisted, which tells a caller the runtime will export a variable it cannot.
///
/// One clause for the MAP member, listing the whole set of requirements a key of it has —
/// which is what a clause about a map key states, whatever a key got wrong and however many
/// keys got it wrong (`service_common::validation_message::map_key_requirements_refusal`). The
/// clause states NO value: both the key and the value shape of this map are `@sensitive`, so
/// the map has no rendering a refusal may quote — unlike the tag map, whose clause quotes it
/// ([`super::tag_key_shape`]). The expression is rendered the way every other clause this
/// service states renders one (`service_common::validation::unanchored`).
#[must_use]
pub fn environment_key_shape_refusal(environment: Option<&Environment>) -> Option<String> {
    let names = environment.and_then(|environment| environment.variables.as_ref())?;
    if names
        .keys()
        .all(|name| is_shaped_environment_variable_name(name))
    {
        return None;
    }
    Some(
        ::service_common::validation_message::map_key_requirements_refusal(
            ENVIRONMENT_VARIABLES_MEMBER,
            None,
            &[::service_common::validation_message::requirement(
                ::smithy_server_runtime::ViolationKind::Pattern(
                    ::service_common::validation::unanchored(ENVIRONMENT_VARIABLE_NAME_PATTERN),
                ),
            )],
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an environment variable's name is inside its modelled shape when it is a letter
    /// followed by one or more letters, digits or underscores, and outside it otherwise.
    ///
    /// The rows span what the pattern generalises over: each admitted character class, each
    /// position it admits one in, the shortest admitted name, and the ways a name falls
    /// outside it. None of them is the name the report cited.
    #[test]
    fn a_variable_name_is_judged_by_the_shape_the_model_declares() {
        // (case, the name, whether the shape admits it)
        let rows: &[(&str, &str, bool)] = &[
            ("letters", "TABLE", true),
            ("letters and digits", "TABLE2", true),
            ("an underscore inside", "OLD_TABLE_NAME", true),
            ("lower case letters", "table", true),
            ("the shortest admitted name", "AB", true),
            ("a single letter, one short of the pattern", "A", false),
            ("a leading digit", "1TABLE", false),
            ("a leading underscore", "_TABLE", false),
            ("a hyphen", "OLD-TABLE", false),
            ("a dot", "old.table", false),
            ("a space", "OLD TABLE", false),
            ("an empty name", "", false),
            ("a non-ASCII letter", "TABLÉ", false),
        ];
        for (case, name, admitted) in rows {
            let shaped = is_shaped_environment_variable_name(name);
            assert_eq!(
                shaped, *admitted,
                "case {case:?}: expected the shape to admit it = {admitted}, got {shaped}"
            );
        }
    }

    /// One row of the refusal table: the case name, the variables the request carried, and
    /// whether the map is refused for a name outside the shape.
    type RefusalRow<'row> = (&'row str, Option<Vec<(&'row str, &'row str)>>, bool);

    /// RULE: a map carrying any name outside the shape is refused with one clause at the map
    /// member, listing every requirement a key has and quoting NO value; a map whose names
    /// are all inside it, and a request carrying no environment at all, are not refused.
    #[test]
    fn the_refusal_states_the_requirement_a_variable_name_has() {
        let expected = "1 validation error detected: Value at 'environment.variables' failed \
                        to satisfy constraint: Map keys must satisfy constraint: [Member must \
                        satisfy regular expression pattern: [a-zA-Z]([a-zA-Z0-9_])+]";
        // (case, the variables the request carried, whether it is refused)
        let rows: &[RefusalRow<'_>] = &[
            ("no environment at all", None, false),
            ("no variable in it", Some(Vec::new()), false),
            (
                "names the shape admits",
                Some(vec![("OLD_TABLE_NAME", "old"), ("NEW_TABLE_NAME", "new")]),
                false,
            ),
            ("one name outside the shape", Some(vec![("A-B", "1")]), true),
            (
                "one admitted name beside one outside the shape",
                Some(vec![("OLD_TABLE_NAME", "old"), ("1BAD", "x")]),
                true,
            ),
            (
                "two names outside the shape, stated once",
                Some(vec![("A-B", "1"), ("_C", "2")]),
                true,
            ),
        ];
        for (case, variables, refused) in rows {
            let environment = variables.as_ref().map(|variables| Environment {
                variables: Some(
                    variables
                        .iter()
                        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                        .collect(),
                ),
            });
            let stated = environment_key_shape_refusal(environment.as_ref());
            let wanted = refused.then_some(expected.to_string());
            assert_eq!(
                stated, wanted,
                "case {case:?}: expected {wanted:?}, got {stated:?}"
            );
        }
    }
}
