// SPDX-License-Identifier: CC0-1.0

//! The `name` a resource of a GraphQL API carries, and the ID an operation addresses one
//! by: the form `ResourceName` declares for either, and the refusal a value outside that
//! form takes.
//!
//! `ResourceName` is a string `@length` 1..65536 with `@pattern
//! "^[_A-Za-z][_0-9A-Za-z]*$"` (`smithy_query(query="shape", shape="ResourceName")`) — a
//! GraphQL identifier, which is why no name may start with a digit or hold a hyphen.
//!
//! THE REFUSAL IS THE SERVICE'S, not the framework's. A value outside that form is
//! answered with the operation's own modelled `BadRequestException` (HTTP 400) carrying
//! ONE sentence that names the resource whose name was refused, where the framework's
//! generic report would name `ValidationException` — a shape no operation of this service
//! models, so a client's typed-error dispatch would miss it entirely — and recite the
//! member's expression.
//!
//! That is why the check runs HERE rather than at the request boundary (`skip_validation`
//! on `name` in `src/ops/types/`, the same split [`crate::state::api_name_refusal`] is
//! there for): the seam that words a boundary refusal
//! (`smithy_server_runtime::Service::override_refusal`) is handed the broken clauses
//! alone, with no operation to key on, and the sentence names the RESOURCE the operation
//! creates — so the operation's own handler is the one place it can be chosen.
//!
//! # An identifier that only ADDRESSES a resource
//!
//! The form is read where the value NAMES a resource the call writes — a create's or an
//! update's `name`, and the FIELD a resolver is attached to — and NOT where it only
//! ADDRESSES or REFERENCES one that already exists: a `name`, `typeName`, `fieldName`,
//! `functionId` or `dataSourceName` bound to the URI of a read or a delete, or naming a
//! dependency the call resolves, is a LOOKUP KEY, and AppSync resolves it and reports the
//! absent resource (the operation's modelled `NotFoundException`, HTTP 404, with that
//! lookup's own sentence) rather than refusing the value for its characters. Those members
//! therefore carry `skip_validation` in `src/ops/types/` and no handler checks their form:
//! a value outside the form matches no stored resource, which is the answer.
//!
//! What such a member IS still read for is its SIZE
//! ([`looked_up_identifier_refusal`]): a value past the length this service admits is one
//! no identifier of this service could ever be, so it is refused as malformed input rather
//! than reported as a resource that happens to be missing.
//!
//! What the form is still read for is where the value NAMES a resource a call writes, which
//! is every create and the updates that state a resource's own name
//! ([`resource_name_refusal`], and `api_name_refusal` for an API's).

/// `ResourceName`'s modelled length bounds.
pub const RESOURCE_NAME_MIN_LEN: usize = 1;
pub const RESOURCE_NAME_MAX_LEN: usize = 65_536;

/// The longest identifier this service ADMITS, which is one character SHORT of the ceiling
/// the shape declares.
///
/// Recorded behaviour: a value of exactly [`RESOURCE_NAME_MAX_LEN`] characters is refused.
/// The two recorded calls that establish it are a `CreateResolver` whose `fieldName` is
/// 65,536 characters long — which AWS refuses as an invalid name where the member NAMES a
/// resource the call writes, rather than attaching the resolver — and a `CreateFunction`
/// whose `dataSourceName` is that long, which AWS refuses as an invalid reference rather
/// than reporting the data source absent the way it does for a shorter name it does not
/// hold. So the window this service reads ends below the modelled ceiling rather than on it.
/// Nothing in the model states that, which is why it is carried here as the bound the
/// service applies.
pub const ADMITTED_NAME_MAX_LEN: usize = RESOURCE_NAME_MAX_LEN - 1;

/// `ResourceName`'s modelled `@pattern`, as the model writes it — anchored at both ends,
/// so the expression has to admit the WHOLE name.
pub const RESOURCE_NAME_PATTERN: &str = r"^[_A-Za-z][_0-9A-Za-z]*$";

/// The resource a function's name belongs to, as the service names it in a refusal of
/// that name.
pub const FUNCTION_RESOURCE: &str = "Function";

/// The subject a refusal names a function's ID by, as the service writes it — the id an
/// operation ADDRESSES a function with, rather than the `name` the function carries.
pub const FUNCTION_ID_SUBJECT: &str = "Function Id";

/// The resource a data source's name belongs to, as the service names it in a refusal of
/// that name.
///
/// The noun is the one AWS writes in the sentence for this resource — recorded behaviour
/// for a `CreateDataSource` whose `name` breaks the expression — which is why each
/// resource carries its own spelling rather than one derived from the shape's name.
pub const DATA_SOURCE_RESOURCE: &str = "data source";

/// The resource a resolver's FIELD name belongs to, as the service names it in a refusal of
/// that name — the subject [`invalid_field_name_message`] states, where the sentence it
/// composes is explained.
pub const FIELD_NAME_RESOURCE: &str = "field name";

/// The subject a refusal names an EMPTY field name by, as the service writes it at the start
/// of the sentence ([`name_not_specified_message`]).
pub const FIELD_NAME_SUBJECT: &str = "Field name";

/// [`RESOURCE_NAME_PATTERN`] compiled, which is how it is EVALUATED: see
/// [`super::declared_pattern`] for the one reading of a `@pattern` a handler checks
/// itself.
static RESOURCE_NAME_REGEX: super::declared_pattern::CompiledPattern =
    ::std::sync::LazyLock::new(|| ::regex::Regex::new(RESOURCE_NAME_PATTERN).ok());

/// Whether `name` satisfies [`RESOURCE_NAME_PATTERN`].
fn matches_resource_name_pattern(name: &str) -> bool {
    super::declared_pattern::matches_declared_pattern(&RESOURCE_NAME_REGEX, name)
}

/// Whether `name` is INSIDE the form `ResourceName` declares — the length this service
/// admits ([`ADMITTED_NAME_MAX_LEN`]) and the expression together.
///
/// The ONE reading of that form: what a value NAMING a resource the call writes is refused
/// against ([`resource_name_refusal`]), and what an identifier that only ADDRESSES one is
/// read against — no stored resource can carry a name outside the form, so a value outside
/// it matches nothing and the lookup answers the absence (see the module docs).
pub fn is_resource_name(name: &str) -> bool {
    let length = name.chars().count();
    (RESOURCE_NAME_MIN_LEN..=ADMITTED_NAME_MAX_LEN).contains(&length)
        && matches_resource_name_pattern(name)
}

/// The text `BadRequestException` (HTTP 400) carries for a `resource`'s name that is
/// outside the form `ResourceName` declares.
///
/// The sentence states WHICH resource's name was refused and sends the caller to the
/// documentation for the form: it recites neither the expression nor the submitted value,
/// which is how the service words a refusal of this member.
pub fn invalid_resource_name_message(resource: &str) -> String {
    invalid_identifier_message(&format!("{resource} name"))
}

/// The text `BadRequestException` (HTTP 400) carries for an identifier that is outside
/// the form the shape it targets declares, naming the identifier by `subject`.
/// One sentence, whose only variable part is WHICH identifier was refused: it recites
/// neither the expression the value broke nor the value itself — the form a caller has to
/// satisfy lives in the documentation the sentence sends them to. Every identifier of this
/// service whose malformed value the service states itself is stated in this one sentence;
/// a resource's `name` ([`invalid_resource_name_message`]) is the same sentence with the
/// resource and the member as its subject.
pub fn invalid_identifier_message(subject: &str) -> String {
    format!("The {subject} is invalid. Please refer to the documentation for more details.")
}

/// The text `BadRequestException` (HTTP 400) carries for a name the call REQUIRES that
/// arrived EMPTY, naming it by `subject`.
///
/// AppSync tells a value that is NOT SPECIFIED apart from one that is INVALID: an empty
/// value supplies no name at all, so the sentence states the member as missing rather than
/// sending the caller to the documentation for a form its value never had
/// ([`invalid_identifier_message`]). `subject` is the name as the service writes it at the
/// start of a sentence ("Data source name", "Field name").
///
/// `crate::state::DATA_SOURCE_NAME_MISSING_MESSAGE` is this sentence for a data source's
/// name, kept as a constant because a `const` cannot call a function; the test below holds
/// the two to each other.
pub fn name_not_specified_message(subject: &str) -> String {
    format!("{subject} not specified.")
}

/// The refusal text for a `resource`'s `name` outside the form `ResourceName` declares —
/// its length bounds or its expression — or `None` for one inside it.
///
/// The length is counted in CHARACTERS, which is what Smithy's `@length` bounds on a
/// string, so a multi-byte name is measured the way the model measures it. Both
/// constraints take the SAME sentence: the service states the member as invalid rather
/// than stating which clause it broke.
pub fn resource_name_refusal(resource: &str, name: &str) -> Option<String> {
    (!is_resource_name(name)).then(|| invalid_resource_name_message(resource))
}

/// The text `BadRequestException` (HTTP 400) carries for a RESOLVER's `fieldName` outside
/// that form: the sentence AppSync states for that member.
///
/// The word `name` appears TWICE in it — "The field name name is invalid. …" — once as the
/// member AppSync names ("field name", [`FIELD_NAME_RESOURCE`]) and once from the template
/// every malformed resource name is stated through ([`invalid_resource_name_message`]). The
/// doubling is the recorded text and not a slip, which is why the sentence has an entry
/// point of its own and the test below pins it in full: a reader "correcting" it to "The
/// field name is invalid." would make the refusal diverge from AWS's.
pub fn invalid_field_name_message() -> String {
    invalid_resource_name_message(FIELD_NAME_RESOURCE)
}

/// The subject a refusal names a function's data source REFERENCE by, as the service writes
/// it — the data source a function resolves against, rather than the `name` a data source
/// carries ([`DATA_SOURCE_RESOURCE`]).
pub const DATA_SOURCE_SUBJECT: &str = "DataSource";

/// The refusal text for an identifier that only names a resource to LOOK UP and is too long
/// to name one at all, or `None` for a value the lookup can answer.
///
/// An identifier that addresses or references a resource is resolved rather than
/// pattern-checked (see the module docs): a value outside the form no stored name can carry
/// simply matches nothing, and the absent resource is the answer. What is NOT a lookup is a
/// value past the length this service admits ([`ADMITTED_NAME_MAX_LEN`]): the request
/// carries a value no identifier of this service could ever be, so it is refused as the
/// malformed input it is — in the service's one sentence for an invalid identifier, naming
/// it by `subject` ([`invalid_identifier_message`]) — rather than reported as a resource
/// that happens to be missing, which a client would retry.
pub fn looked_up_identifier_refusal(subject: &str, name: &str) -> Option<String> {
    (name.chars().count() > ADMITTED_NAME_MAX_LEN).then(|| invalid_identifier_message(subject))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a name outside the declared form takes the service's one sentence, naming the
    /// resource and nothing of the request.
    #[test]
    fn a_name_outside_the_declared_form_is_refused_by_naming_the_resource() {
        for (case, name) in [
            ("a hyphen, which the expression does not admit", "bad-name"),
            ("a leading digit", "1function"),
            ("a dot", "my.function"),
            ("a space", "my function"),
            ("an empty name, short of the minimum length", ""),
            ("a non-ASCII letter", "fonctionné"),
        ] {
            let refusal = resource_name_refusal(FUNCTION_RESOURCE, name);
            assert_eq!(
                refusal.as_deref(),
                Some(
                    "The Function name is invalid. Please refer to the documentation for more \
                     details."
                ),
                "case {case:?}: expected the service's sentence for {name:?}, got {refusal:?}"
            );
            let stated = refusal.unwrap_or_default();
            assert!(
                !stated.contains(name) || name.is_empty(),
                "case {case:?}: expected nothing of the submitted name quoted, got {stated:?}"
            );
        }
    }

    /// RULE: a name INSIDE the declared form is not refused — at each published bound of
    /// the length and over every character class the expression admits.
    #[test]
    fn a_name_inside_the_declared_form_is_not_refused() {
        for (case, name) in [
            ("one character, the shortest the bound admits", "f".to_string()),
            ("an underscore start", "_private".to_string()),
            ("digits after the first character", "f1_2".to_string()),
            ("every class the expression admits", "Fn_0az".to_string()),
            (
                "the longest name this service admits",
                "f".repeat(ADMITTED_NAME_MAX_LEN),
            ),
        ] {
            let refusal = resource_name_refusal(FUNCTION_RESOURCE, &name);
            assert!(
                refusal.is_none(),
                "case {case:?}: expected no refusal, got {refusal:?}"
            );
        }

        // The modelled ceiling itself is refused, and so is anything past it, so the bound
        // above is the bound this service applies.
        for (case, length) in [
            ("the modelled ceiling", RESOURCE_NAME_MAX_LEN),
            ("one character past the modelled ceiling", RESOURCE_NAME_MAX_LEN + 1),
        ] {
            let over_long = "f".repeat(length);
            assert!(
                resource_name_refusal(FUNCTION_RESOURCE, &over_long).is_some(),
                "case {case:?}: expected a refusal"
            );
        }
    }

    /// RULE: an identifier that only names a resource to LOOK UP is left to the lookup —
    /// whatever characters it holds — until it is longer than this service admits, which is
    /// a value no identifier could be and is refused as invalid input.
    ///
    /// The rows differ along the LENGTH (inside the window, on the longest admitted, on the
    /// modelled ceiling and well past it) and along the characters the value holds, which
    /// this rule does not read.
    #[test]
    fn a_looked_up_identifier_is_refused_only_past_the_admitted_length() {
        for (case, name) in [
            ("a name of the declared form", "orders".to_string()),
            ("a hyphenated name the expression does not admit", "a-b".to_string()),
            ("a name starting with a digit", "9orders".to_string()),
            ("an empty name", String::new()),
            (
                "the longest name this service admits",
                "d".repeat(ADMITTED_NAME_MAX_LEN),
            ),
        ] {
            let refusal = looked_up_identifier_refusal(DATA_SOURCE_SUBJECT, &name);
            assert!(
                refusal.is_none(),
                "case {case:?}: expected the value left to the lookup, got {refusal:?}"
            );
        }

        for (case, length) in [
            ("the modelled ceiling", RESOURCE_NAME_MAX_LEN),
            ("far past the modelled ceiling", RESOURCE_NAME_MAX_LEN * 2),
        ] {
            let name = "d".repeat(length);
            let refusal = looked_up_identifier_refusal(DATA_SOURCE_SUBJECT, &name);
            assert_eq!(
                refusal.as_deref(),
                Some(
                    "The DataSource is invalid. Please refer to the documentation for more \
                     details."
                ),
                "case {case:?}: expected the service's sentence for an invalid identifier, got \
                 {refusal:?}"
            );
        }
    }

    /// RULE: the sentence names whichever resource it was asked about.
    #[test]
    fn the_sentence_names_the_resource_it_was_asked_about() {
        for resource in [FUNCTION_RESOURCE, "DataSource"] {
            let stated = invalid_resource_name_message(resource);
            assert_eq!(
                stated,
                format!(
                    "The {resource} name is invalid. Please refer to the documentation for \
                     more details."
                ),
                "case {resource:?}: got {stated:?}"
            );
        }
    }

    /// RULE: an identifier outside the declared form takes the same sentence, named by its
    /// own subject — so a function's ID is stated as the service states it, with nothing
    /// of the request in it.
    #[test]
    fn the_sentence_names_whichever_identifier_it_was_asked_about() {
        for (case, subject, expected) in [
            (
                "a function's id",
                FUNCTION_ID_SUBJECT,
                "The Function Id is invalid. Please refer to the documentation for more \
                 details.",
            ),
            (
                "a resource's name, through the subject the name sentence builds",
                "Function name",
                "The Function name is invalid. Please refer to the documentation for more \
                 details.",
            ),
        ] {
            let stated = invalid_identifier_message(subject);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the service's sentence, got {stated:?}"
            );
        }
    }

    /// RULE: a name the call requires that arrived EMPTY is stated as NOT SPECIFIED rather
    /// than as invalid, named by its own subject — and the sentence the service states for a
    /// data source's name is that same sentence.
    #[test]
    fn an_empty_name_is_stated_as_not_specified() {
        for (case, subject, expected) in [
            (
                "a data source's name",
                "Data source name",
                super::super::DATA_SOURCE_NAME_MISSING_MESSAGE,
            ),
            ("a resolver's field name", "Field name", "Field name not specified."),
        ] {
            let stated = name_not_specified_message(subject);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the service's sentence, got {stated:?}"
            );
            assert!(
                !stated.contains("invalid"),
                "case {case:?}: expected the missing-value sentence rather than the invalid \
                 one, got {stated:?}"
            );
        }
    }

    /// RULE: a resolver's `fieldName` outside the declared form takes the sentence AppSync
    /// states for that member, in which the word `name` appears twice — once as the member
    /// AppSync names and once from the template every malformed name is stated through.
    ///
    /// Pinned in FULL here, so the doubling cannot be "corrected" into a sentence AWS does
    /// not state.
    #[test]
    fn a_field_names_refusal_states_the_member_and_the_template() {
        let stated = invalid_field_name_message();
        assert_eq!(
            stated,
            "The field name name is invalid. Please refer to the documentation for more \
             details.",
            "case \"a resolver's field name\": expected AppSync's sentence, got {stated:?}"
        );
        assert_eq!(
            stated,
            resource_name_refusal(FIELD_NAME_RESOURCE, "echo-v2").unwrap_or_default(),
            "case \"a value outside the form\": expected the same sentence the form refusal \
             states, got {stated:?}"
        );
    }
}
