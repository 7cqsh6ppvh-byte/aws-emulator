// SPDX-License-Identifier: CC0-1.0

//! The SCHEMA of a metadata form type: which members the type declares, and how a form
//! instance whose content document carries a member the type does not declare is refused.
//!
//! A metadata form is an instance OF a form type, and the type's model is the schema of
//! that instance: `CreateFormType` takes a Smithy structure as the type's `model.smithy`
//! (smithy_query shape="Model" — `smithy` is the union's only member) and a read of the
//! type reports that same structure back, so the members the structure declares are the
//! members an instance may carry. Nothing in the model text is interpreted beyond those
//! member NAMES: the schema of a member's TARGET shape is not part of a form type's
//! stored model, so only the top level of a content document is decided here.
//!
//! The service reports a document carrying an undeclared member as a schema violation
//! against the form's node of the schema ([`form_schema_node`]), and a violation is
//! refused BEFORE anything is stored, so a refused call leaves the store as it was.

use std::collections::BTreeSet;

/// The Smithy IDL keyword that opens the shape a form type's model declares — the only
/// shape kind a form's content is an instance of, since a form instance is a document of
/// named members.
const STRUCTURE_KEYWORD: &str = "structure";

/// How much of a form type's model text this reading looks at: the modelled ceiling of the
/// `smithy` member, 1..100000 CHARACTERS (smithy_query shape="Model"), counted the way
/// that constraint counts, so a whole stored model is read and nothing longer than one is.
///
/// The reading of the model is BOUNDED and iterative: it walks the text once, never
/// recurses on anything a caller controls, and gives up past [`MAX_MODEL_NESTING`] levels
/// of nesting — a model it cannot read states no member set, so the content of a form
/// naming it is checked against nothing rather than refused.
const MAX_MODEL_TEXT_LEN: usize = 100_000;

/// How deeply nested a model text this reading follows. Smithy nests a member's traits and
/// their arguments, which is a level or two; far past that the text is not a shape
/// declaration this reading can place members in.
const MAX_MODEL_NESTING: usize = 32;

/// How many shape bodies this reading keeps from one model text: a form type declares the
/// form's own structure and the shapes its members target, so a handful. A CHOSEN bound,
/// which exists so the reading of one model cannot grow the emulator's heap however the
/// text is written.
const MAX_MODEL_SHAPES: usize = 64;

/// The suffix DataZone's form type NAMES carry over the name of the form itself: the data
/// quality form type is `amazon.datazone.DataQualityResultFormType` and the form it
/// declares is `DataQualityResultForm`, so the schema node a content document is reported
/// against is the type's name without this suffix.
const FORM_TYPE_NAME_SUFFIX: &str = "Type";

/// The node of the schema a form's content document sits at, as a refusal names it: the
/// form type's own name, unqualified (the service's namespace is not part of the node) and
/// without the `Type` suffix a form TYPE's name carries over the form's
/// ([`FORM_TYPE_NAME_SUFFIX`]).
///
/// Derived from the `typeIdentifier` the request named and from nothing else, so the same
/// form type is reported under the same node on every call.
#[must_use]
pub fn form_schema_node(form_type_name: &str) -> String {
    let unqualified = unqualified_name(form_type_name);
    match unqualified.strip_suffix(FORM_TYPE_NAME_SUFFIX) {
        Some(form) if !form.is_empty() => form.to_string(),
        _ => unqualified.to_string(),
    }
}

/// A form type's own name, without the namespace a qualified `FormTypeIdentifier` carries:
/// the name the model declares the form's structure under, and the one reading of a type
/// name both the schema node and the model lookup go through.
#[must_use]
fn unqualified_name(form_type_name: &str) -> &str {
    form_type_name
        .split('.')
        .next_back()
        .unwrap_or(form_type_name)
}

/// The members the form type's model declares, when the model declares a structure to read
/// them from.
///
/// `None` for a model this reading cannot place a structure in — a model is stored exactly
/// as the create supplied it, so a text that declares no structure body states no member
/// set, and a content document is then checked against nothing. A model declaring several
/// structures is read at the one named after the form type (`expected_structure`), since
/// that is the shape the form is an instance of; the others are the targets its members
/// point at.
#[must_use]
pub fn declared_form_members(
    expected_structure: &str,
    model_smithy: &str,
) -> Option<BTreeSet<String>> {
    let bodies = structure_bodies(model_smithy);
    let body = bodies
        .iter()
        .find(|(name, _)| *name == expected_structure)
        .or_else(|| bodies.first())?
        .1;
    declared_members(body)
}

/// The `ValidationException` message a form whose content document carries a member its
/// form type does not declare is refused with.
///
/// Fixed text apart from two substitutions, both read off the request: the node the form's
/// schema sits at ([`form_schema_node`], from the posted `typeIdentifier`) and the path of
/// the offending member inside the posted content. Nothing else about the request, the
/// caller or the store appears in it.
#[must_use]
pub fn undeclared_content_member_message(schema_node: &str, member_path: &str) -> String {
    format!(
        "$.{schema_node}.{member_path}: is not defined in the schema and the schema does \
         not allow additional properties"
    )
}

/// The refusal a form's `content` is due against the model of the form type it names, or
/// `None` when the content is one that model admits.
///
/// The content of a form is a JSON document of the form type's members, so a member the
/// type does not declare is refused ([`undeclared_content_member_message`]), naming the
/// FIRST such member. A content this reading cannot resolve a member set or a document of
/// members for — a model that declares no structure, or a content that is not a JSON
/// object — states no undeclared member, so it is left to the rest of the form's
/// resolution.
#[must_use]
pub fn content_schema_refusal(
    form_type_name: &str,
    model_smithy: &str,
    content: &str,
) -> Option<String> {
    let schema_node = form_schema_node(form_type_name);
    let declared = declared_form_members(unqualified_name(form_type_name), model_smithy)?;
    let document: serde_json::Value = serde_json::from_str(content).ok()?;
    let members = document.as_object()?;
    let undeclared = members.keys().find(|member| !declared.contains(*member))?;
    Some(undeclared_content_member_message(&schema_node, undeclared))
}

/// Every structure the model text declares, as `(name, body)` pairs in the order they are
/// declared — the body being what stands between the structure's own braces.
///
/// ONE forward pass: the cursor only ever moves past the keyword it has considered or past
/// the body it has read, the body is looked for at the first non-whitespace character
/// after the shape's name and nowhere further on, and the walk ends at the first body
/// nothing closes (every character past it stands inside it). So no character of the model
/// is scanned twice however the text is written, and at most [`MAX_MODEL_SHAPES`] bodies
/// are kept.
fn structure_bodies(model_smithy: &str) -> Vec<(&str, &str)> {
    let mut bodies = Vec::new();
    // A model longer than one the service stores is not read at all, so the work this
    // reading does is bounded by the member's own modelled ceiling, counted the way the
    // model's `@length` counts it.
    if model_smithy.chars().count() > MAX_MODEL_TEXT_LEN {
        return bodies;
    }
    let mut cursor = 0usize;
    while bodies.len() < MAX_MODEL_SHAPES {
        let Some(found) = model_smithy[cursor..].find(STRUCTURE_KEYWORD) else {
            break;
        };
        let at = cursor + found;
        cursor = at + STRUCTURE_KEYWORD.len();
        // The keyword stands on its own: a member or a shape name that merely ends in
        // these letters does not open a structure.
        if model_smithy[..at]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_whitespace())
        {
            continue;
        }
        let rest = &model_smithy[cursor..];
        let name_at = match rest.find(|c: char| !c.is_whitespace()) {
            Some(offset) if offset > 0 => offset,
            _ => continue,
        };
        let name_len = rest[name_at..]
            .find(|c: char| !is_name_char(c))
            .unwrap_or(rest.len() - name_at);
        if name_len == 0 {
            continue;
        }
        let name = &rest[name_at..name_at + name_len];
        let after_name = &rest[name_at + name_len..];
        // The body opens at the first character past the name that is not whitespace:
        // anything else standing there is not a shape body, and looking no further is what
        // keeps the walk forward-only.
        let Some(open) = after_name.find(|c: char| !c.is_whitespace()) else {
            break;
        };
        cursor += name_at + name_len + open;
        if !after_name[open..].starts_with('{') {
            continue;
        }
        let Some((body, read)) = braced_body(&after_name[open..]) else {
            break;
        };
        bodies.push((name, body));
        cursor += read;
    }
    bodies
}

/// What stands between the brace `text` opens with and the brace that closes it, with how
/// many bytes that span took (braces included) — or `None` when nothing closes it, or when
/// it nests deeper than [`MAX_MODEL_NESTING`].
///
/// A bracket inside a QUOTED span is text rather than nesting (a trait argument may carry
/// one), so quoted spans are skipped ([`Quoting`]).
fn braced_body(text: &str) -> Option<(&str, usize)> {
    let mut depth = 0usize;
    let mut quoting = Quoting::default();
    for (at, character) in text.char_indices() {
        if quoting.consumes(character) {
            continue;
        }
        match character {
            '{' | '[' | '(' => {
                depth += 1;
                if depth > MAX_MODEL_NESTING {
                    return None;
                }
            }
            '}' | ']' | ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((&text[1..at], at + character.len_utf8()));
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether the scan is inside a quoted span of the model text, and whether the character
/// before it escaped the next one.
///
/// What a quoted span holds is TEXT — a documentation trait's argument, an enum value —
/// whatever brackets, separators or colons stand in it, so a reading of the model's own
/// structure walks past it rather than counting it.
#[derive(Debug, Default)]
struct Quoting {
    inside: bool,
    escaped: bool,
}

impl Quoting {
    /// Take the next character, answering whether the quoting state consumed it — i.e.
    /// whether it is part of a quoted span and so says nothing about the model's
    /// structure.
    fn consumes(&mut self, character: char) -> bool {
        if self.inside {
            if self.escaped {
                self.escaped = false;
            } else if character == '\\' {
                self.escaped = true;
            } else if character == '"' {
                self.inside = false;
            }
            return true;
        }
        if character == '"' {
            self.inside = true;
            return true;
        }
        false
    }
}

/// The member names a structure's body declares.
///
/// A member is `name: Target`, optionally preceded by trait annotations, and the members
/// are separated by a newline or a comma; a trait's own arguments are nested, so only a
/// separator and a `:` at the body's own level are read. A statement that carries no
/// member name — a trait on a line of its own, a comment, a blank line — contributes
/// nothing, and a body nesting deeper than [`MAX_MODEL_NESTING`] states no member set at
/// all (`None`), so the content of a form naming it is checked against nothing. A quoted
/// span is text, so nothing in it separates or nests ([`Quoting`]).
fn declared_members(body: &str) -> Option<BTreeSet<String>> {
    let mut members = BTreeSet::new();
    let mut depth = 0usize;
    let mut statement_at = 0usize;
    let mut colon_at: Option<usize> = None;
    let mut quoting = Quoting::default();
    for (at, character) in body.char_indices() {
        if quoting.consumes(character) {
            continue;
        }
        match character {
            '{' | '[' | '(' => {
                depth += 1;
                if depth > MAX_MODEL_NESTING {
                    return None;
                }
            }
            '}' | ']' | ')' => depth = depth.saturating_sub(1),
            ':' if depth == 0 && colon_at.is_none() => colon_at = Some(at),
            '\n' | ',' if depth == 0 => {
                if let Some(member) = member_name(body, statement_at, colon_at) {
                    members.insert(member.to_string());
                }
                statement_at = at + character.len_utf8();
                colon_at = None;
            }
            _ => {}
        }
    }
    if let Some(member) = member_name(body, statement_at, colon_at) {
        members.insert(member.to_string());
    }
    Some(members)
}

/// The member one statement of a structure body declares: the last word before the
/// statement's own `:`, when that word is a member name.
fn member_name(body: &str, statement_at: usize, colon_at: Option<usize>) -> Option<&str> {
    let colon_at = colon_at?;
    let candidate = body[statement_at..colon_at].split_whitespace().next_back()?;
    (!candidate.is_empty()
        && candidate.chars().all(is_name_char)
        && candidate.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_'))
    .then_some(candidate)
}

/// Whether `c` may appear in a Smithy shape or member name (`\w`, as the model's own name
/// patterns spell it).
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_members_of_a_managed_form_type() {
        let data_quality = super::super::managed_form_type("amazon.datazone.DataQualityResultFormType")
            .expect("the service defines the data quality form type");
        let members = declared_form_members("DataQualityResultFormType", data_quality.model_smithy)
            .expect("its model declares a structure");
        assert_eq!(
            members.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["evaluations", "evaluationsCount", "passingPercentage"],
            "the declared members must be the ones the model annotates, got {members:?}"
        );
    }

    #[test]
    fn a_trait_with_arguments_does_not_hide_its_member() {
        let model = "structure Annotated {\n    @amazon.datazone#searchable(modes:[\"LEXICAL\"])\n    tableName: String\n\n    @required region: String\n}";
        let members =
            declared_form_members("Annotated", model).expect("the model declares a structure");
        assert_eq!(
            members.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["region", "tableName"],
            "a trait's arguments are not members, got {members:?}"
        );
    }

    /// A bracket, a separator or a colon inside a QUOTED span is text, so it neither nests
    /// nor separates: the members declared after such a trait are still read, and a
    /// document carrying them is admitted rather than refused against a member set that
    /// stopped early.
    #[test]
    fn a_quoted_trait_argument_does_not_hide_the_members_after_it() {
        for (label, model) in [
            (
                "an unbalanced brace in a documentation trait",
                "structure Quoted {\n    @documentation(\"values like { or ( and a, comma: here\")\n    reading: Double\n\n    unit: String\n}",
            ),
            (
                "a bracket inside a trait's own list argument",
                "structure Quoted {\n    @amazon.datazone#searchable(modes:[\"(\"])\n    reading: Double\n\n    unit: String\n}",
            ),
            (
                "an escaped quote inside the argument",
                "structure Quoted {\n    @documentation(\"a \\\" then { \")\n    reading: Double\n\n    unit: String\n}",
            ),
        ] {
            let members =
                declared_form_members("Quoted", model).expect("the model declares a structure");
            assert_eq!(
                members.iter().map(String::as_str).collect::<Vec<_>>(),
                vec!["reading", "unit"],
                "case {label:?}: a quoted trait argument must not hide the members after it, got {members:?}"
            );
            assert!(
                content_schema_refusal("Quoted", model, "{\"reading\":1,\"unit\":\"C\"}").is_none(),
                "case {label:?}: a document of declared members must not be refused, got {:?}",
                content_schema_refusal("Quoted", model, "{\"reading\":1,\"unit\":\"C\"}")
            );
            assert_eq!(
                content_schema_refusal("Quoted", model, "{\"sensor\":\"probe\"}"),
                Some(undeclared_content_member_message("Quoted", "sensor")),
                "case {label:?}: an undeclared member must still be refused"
            );
        }
    }

    #[test]
    fn the_schema_node_drops_the_namespace_and_the_type_suffix() {
        for (form_type, expected) in [
            ("amazon.datazone.DataQualityResultFormType", "DataQualityResultForm"),
            ("amazon.datazone.GlueTableFormType", "GlueTableForm"),
            ("QualityMetricsForm", "QualityMetricsForm"),
            ("Type", "Type"),
        ] {
            assert_eq!(
                form_schema_node(form_type),
                expected,
                "case {form_type:?}: expected node {expected}, got {}",
                form_schema_node(form_type)
            );
        }
    }

    /// A model text this reading cannot place a structure in states no member set, so the
    /// content of a form naming it is left to the rest of the form's resolution instead of
    /// being refused against a schema that was never read. The rows are the ways a stored
    /// model text can be unreadable: empty, truncated mid-declaration, another shape kind,
    /// a body that is never closed, nesting past the bound, and a text far longer than the
    /// member's own ceiling.
    #[test]
    fn an_unreadable_model_states_no_member_set() {
        let deep = format!("structure Deep {{{}", "a: X { ".repeat(MAX_MODEL_NESTING + 2));
        let oversized = format!(
            "structure Big {{\n    member: String\n}}{}",
            " ".repeat(MAX_MODEL_TEXT_LEN)
        );
        for (label, model) in [
            ("an empty model", String::new()),
            ("a keyword with no shape", "structure".to_string()),
            ("a declaration cut off before its body", "structure Cut".to_string()),
            ("another shape kind", "list Names {\n    member: String\n}".to_string()),
            ("a body nothing closes", "structure Open {\n    a: String".to_string()),
            ("nesting past the bound", deep),
            ("a text longer than the ceiling", oversized),
            ("a text of only separators", ",,,\n\n:::".to_string()),
        ] {
            assert!(
                declared_form_members("Whatever", &model).is_none(),
                "case {label:?}: an unreadable model must state no member set, got {:?}",
                declared_form_members("Whatever", &model)
            );
            assert!(
                content_schema_refusal("Whatever", &model, "{\"anything\":1}").is_none(),
                "case {label:?}: nothing is refused against a model that was not read, got {:?}",
                content_schema_refusal("Whatever", &model, "{\"anything\":1}")
            );
        }
    }

    /// A content document this reading cannot take members from is not refused either: the
    /// rows are a content that is not JSON, one truncated mid-document, one that is a JSON
    /// value rather than an object, and one nested far deeper than any form's members.
    #[test]
    fn a_content_that_is_not_a_document_of_members_is_not_refused() {
        let model = "structure Readings {\n    reading: Double\n}";
        let deep = format!("{}{}", "[".repeat(5_000), "]".repeat(5_000));
        for (label, content) in [
            ("not JSON at all", "reading = 1".to_string()),
            ("a truncated document", "{\"reading\":".to_string()),
            ("a JSON value, not an object", "42".to_string()),
            ("a JSON list", "[{\"reading\":1}]".to_string()),
            ("a document nested past any parser's limit", deep),
        ] {
            assert!(
                content_schema_refusal("Readings", model, &content).is_none(),
                "case {label:?}: a content that is no document of members states no undeclared member, got {:?}",
                content_schema_refusal("Readings", model, &content)
            );
        }
        // And the member the model does declare is still read from a document that IS one.
        assert_eq!(
            content_schema_refusal("Readings", model, "{\"reading\":1,\"sensor\":\"probe\"}"),
            Some(undeclared_content_member_message("Readings", "sensor")),
            "an undeclared member of a readable document must be refused"
        );
    }
}
