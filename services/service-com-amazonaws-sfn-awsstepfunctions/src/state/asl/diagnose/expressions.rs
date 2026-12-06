// SPDX-License-Identifier: CC0-1.0

//! What the EXPRESSIONS a state writes are judged against: the fields each query
//! language declares, and the terms its expressions may read, for [`super`].

use super::*;

/// The rules a state written in JSONata must satisfy: it carries none of the other
/// language's data-flow members, and each reserved term of its own outcome is read
/// only where the language binds it ([`out_of_scope_terms`]).
pub(super) fn diagnose_jsonata_state(
    state: &Map<String, Value>,
    state_type: &str,
    here: &str,
    into: &mut Diagnosis,
) {
    for member in into.order().names(here, state) {
        // A `"<name>.$"` member is a JSONPath reference field, which is how that
        // language — and only that one — spells a member read from the state's data. A
        // member outside the state type's own set is already reported as the field the
        // language does not declare there ([`super::diagnose_state`]), in these very
        // words, so it is not reported twice: what is left here is a member the TYPE
        // declares and this query language does not.
        if !state_fields(state_type).contains(&member.as_str()) {
            continue;
        }
        if JSONPATH_ONLY_MEMBERS.contains(&member.as_str()) || member.ends_with(".$") {
            // A field the language does not declare at the position it was written at is
            // stated and located as every other such field is: the sentence names the
            // field, and the object that carries it is what the location says. WHICH
            // query language leaves it undeclared there is not part of that sentence.
            into.push(error(
                SCHEMA_VALIDATION_FAILED,
                at(here, ""),
                field_not_supported_message(member),
            ));
        }
    }
    if state_type == "Choice" {
        if let Some(rules) = state.get("Choices").and_then(Value::as_array) {
            for (index, rule) in rules.iter().enumerate() {
                diagnose_jsonata_rule(
                    rule,
                    &element_at(here, "Choices", index),
                    MAX_EXPRESSION_DEPTH,
                    into,
                );
            }
        }
    }
    for (member, value) in into.order().members(here, state) {
        if NESTED_MACHINE_MEMBERS.contains(&member.as_str()) {
            continue;
        }
        let shown = echoed(member);
        // A member the language declares ONE SHAPE for carries a value of that shape,
        // or one JSONata expression that evaluates to one: "Arguments […] used to pass
        // information to the API actions of connected resources" is a document, `Items`
        // the array a `Map` iterates, and a value of any other shape declares work the
        // language cannot do with it. A STRING counts as the declared shape only where
        // it IS an expression: a string that opens no expression is the literal it is
        // written as, which is a document and an array in neither case.
        if let Some(declared) = declared_member_shape(member) {
            if let Some(why) = declared.unsatisfied(member, value) {
                into.push(error(
                    SCHEMA_VALIDATION_FAILED,
                    at(here, &format!("/{shown}")),
                    why,
                ));
            }
        }
        // Every field of this member whose text OPENS a JSONata expression without
        // being one: the language embeds an expression as the WHOLE value of a field,
        // between `{%` and `%}`, so a value that carries those marks anywhere else is
        // neither the expression it reads as nor the literal it would otherwise be.
        // Reported before the parse below, which is about the expression INSIDE those
        // marks. A member whose value NAMES something — a state, a type, a language, a
        // comment — holds no expression at all, so its text is left as written.
        if !NAMING_MEMBERS.contains(&member.as_str()) {
            for (field, text) in malformed_expressions(
                value,
                &nested_at(here, format_args!("/{shown}")),
                into.order(),
            ) {
                into.push(error(
                    SCHEMA_VALIDATION_FAILED,
                    at(here, &format!("/{shown}{field}")),
                    malformed_expression_message(&text),
                ));
            }
        }
        // The expressions of this member are PARSED first: a field whose text the
        // language cannot parse at all could never be evaluated, whatever data a run
        // reaches it with, so it is a defect of the submitted definition rather than an
        // outcome of running it. One diagnostic per FIELD, which is the granularity
        // `location` documents, located at that field.
        let unparsed = unparsed_fields(value, &nested_at(here, format_args!("/{shown}")), into);
        for (field, why) in unparsed {
            into.push(error(
                INVALID_JSONATA_EXPRESSION,
                at(here, &format!("/{shown}{field}")),
                why,
            ));
        }
        for term in out_of_scope_terms(state_type, member) {
            // One diagnostic per FIELD that reads the term, which is the granularity
            // `location` documents (`/States/<StateName>/<FieldName>`): a member
            // carrying several such fields is several problems to fix, each at its own
            // place in the caller's document, reported in the order the member writes
            // those fields.
            let reading = fields_reading(value, term, &nested_at(here, format_args!("/{shown}")), into.order());
            for (field, read) in reading {
                into.push(error(
                    UNSUPPORTED_JSONATA_EXPRESSION,
                    at(here, &format!("/{shown}{field}")),
                    field_does_not_exist(&read),
                ));
            }
        }
    }
}

/// One `Choice` rule of a JSONata state, and every rule nested in its `And`, `Or`
/// and `Not`: each one tests a `Condition`, never a JSONPath `Variable`.
///
/// `depth` bounds the nesting this follows, as every other expression tree here is
/// bounded: the rule tree is caller-shaped.
pub(super) fn diagnose_jsonata_rule(
    rule: &Value,
    here: &str,
    depth: usize,
    into: &mut Diagnosis,
) {
    let Some(depth) = depth.checked_sub(1) else {
        return;
    };
    let Some(rule) = rule.as_object() else {
        return;
    };
    for (member, value) in into.order().members(here, rule) {
        // A member outside the rule's own closed set is already reported as the field
        // the language does not declare there ([`super::diagnose_choice_rules`]), in
        // these very words, so it is not reported twice: what is left here is a member
        // a rule declares and this query language does not.
        if member == CHOICE_VARIABLE_MEMBER {
            into.push(error(
                SCHEMA_VALIDATION_FAILED,
                at(here, ""),
                field_not_supported_message(member),
            ));
        }
        match member.as_str() {
            CONDITION_MEMBER => {
                // "Condition — A JSONata expression that evaluates to true or false":
                // the member states the TEST the rule holds by, so it carries a boolean
                // or the expression that evaluates to one, judged by the same rule every
                // other member of a declared shape is ([`DeclaredShape`]).
                if let Some(why) = DeclaredShape::Boolean.unsatisfied(member, value) {
                    into.push(error(
                        SCHEMA_VALIDATION_FAILED,
                        at(here, &format!("/{}", echoed(member))),
                        why,
                    ));
                }
            }
            "And" | "Or" => {
                if let Some(nested) = value.as_array() {
                    for (index, rule) in nested.iter().enumerate() {
                        diagnose_jsonata_rule(
                            rule,
                            &element_at(here, echoed(member), index),
                            depth,
                            into,
                        );
                    }
                }
            }
            "Not" => diagnose_jsonata_rule(value, &nested_at(here, "/Not"), depth, into),
            _ => {}
        }
    }
}

/// Every FIELD inside `value` whose text the language cannot PARSE as the expression it
/// is written as: the path from the member that carries `value` down to that field — the
/// empty path for a member that is itself such a field — paired with the parser's own
/// diagnostic for it ([`super::super::jsonata::parse_diagnostic`]).
///
/// A field is one the language PARSES when its whole value is one expression; a value
/// carrying anything else is the literal it is written as, so there is nothing to parse
/// in it. The list is in the order the definition writes those fields, read off
/// `into`'s order for the member at `member_at`, exactly as [`fields_reading`]'s is.
///
/// Each parse is spent from this walk's own budget ([`Diagnosis::spend_parse`]), so the
/// parsing one request asks for is bounded however many such fields the definition
/// declares.
pub(super) fn unparsed_fields(value: &Value, member_at: &str, into: &mut Diagnosis) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut parses_left = true;
    walk_fields(vec![(String::new(), value, false)], |path, text, _| {
        if !parses_left {
            return;
        }
        if !crate::state::jsonata::is_expression(text) {
            return;
        }
        if !into.spend_parse() {
            parses_left = false;
            return;
        }
        if let Some(why) = crate::state::jsonata::parse_diagnostic(text) {
            found.push((path.to_string(), why));
        }
    });
    found.sort();
    into.order().paths(member_at, &mut found);
    found
}

/// Every FIELD inside `value` whose JSONata expression reads `term`: the path from the
/// member that carries `value` down to that field — the empty path for a member that is
/// itself such an expression — paired with the field expression that read the term
/// there ([`field_read`]).
///
/// The list is in the order the definition writes those fields, read off `order` for
/// the member at `member_at`: a field the order does not carry falls after the ones it
/// does, in the lexicographic order that makes the per-field list of one member
/// deterministic whatever shape the document has.
pub(super) fn fields_reading(
    value: &Value,
    term: &str,
    member_at: &str,
    order: &MemberOrder,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    walk_fields(vec![(String::new(), value, false)], |path, text, _| {
        // One field is one problem to fix, so it is reported once: the field
        // expression reported for it is the FIRST its expressions read the term
        // through.
        if let Some(read) = jsonata_expressions(text)
            .iter()
            .find_map(|expression| field_read(expression, term))
        {
            found.push((path.to_string(), read));
        }
    });
    found.sort();
    order.paths(member_at, &mut found);
    found
}

/// The SHAPE the Amazon States Language declares for the value of one member of a
/// JSONata state, of which it carries a value — or one JSONata expression, which
/// evaluates to one.
///
/// A member whose value may be any JSON value at all (a state's own `Output`) declares
/// no shape and carries none of these.
#[derive(Clone, Copy)]
pub(super) enum DeclaredShape {
    /// A JSON OBJECT: the document the member builds.
    Document,
    /// A JSON ARRAY: the items the member holds.
    Array,
    /// A BOOLEAN: the test the member states.
    Boolean,
}

impl DeclaredShape {
    /// Why `value` does not satisfy this shape at the member `member`, or `None` when it
    /// does — and `None` too for the one defect reported on its own: a string that
    /// CARRIES the marks an expression is embedded between without being one is the
    /// malformed expression it is written as ([`malformed_expressions`]), reported there
    /// and not twice.
    ///
    /// The sentence a defect is stated by is the one its own value calls for. A STRING at
    /// such a member is only ever the expression it is written as — a string carrying no
    /// expression is a literal, which is of none of these shapes — so it is stated by the
    /// sentence this service states every value that is no expression by
    /// ([`malformed_expression_message`]); a value of any OTHER JSON type is judged by the
    /// SHAPE the language declares ([`Self::message`]).
    pub(super) fn unsatisfied(self, member: &str, value: &Value) -> Option<String> {
        if let Some(text) = value.as_str() {
            if crate::state::jsonata::is_expression(text) || is_malformed_expression(text) {
                return None;
            }
            return Some(malformed_expression_message(&echoed(text)));
        }
        (!self.admits(value)).then(|| self.message(member))
    }

    /// Whether `value` is of this shape, or is the one form the language evaluates TO a
    /// value — a whole JSONata expression, whose own value no walk of the definition
    /// can know.
    ///
    /// A string is admitted ONLY as such an expression: a string carrying no expression
    /// is the literal it is written as, which is of none of these shapes. Whether the
    /// expression itself is well formed and parses is judged on its own
    /// ([`malformed_expressions`], [`unparsed_fields`]), so a value is not reported
    /// twice.
    pub(super) fn admits(self, value: &Value) -> bool {
        if let Some(text) = value.as_str() {
            return crate::state::jsonata::is_expression(text);
        }
        match self {
            Self::Document => value.is_object(),
            Self::Array => value.is_array(),
            Self::Boolean => value.is_boolean(),
        }
    }

    /// What a schema diagnostic says about a member the definition wrote as something
    /// else: the member, and the two shapes the language declares for it.
    pub(super) fn message(self, member: &str) -> String {
        let shape = match self {
            Self::Document => "a JSON object",
            Self::Array => "a JSON array",
            Self::Boolean => "a boolean",
        };
        format!(
            "'{}' must be {shape} or a JSONata expression",
            echoed(member)
        )
    }
}

/// The shape the language declares for the member `member` of a JSONata state, or
/// `None` for a member whose value it leaves open.
///
/// `Arguments` is the member a JSONata `Task`, `Map` or `Parallel` hands its work
/// ("Arguments […] used to pass information to the API actions of connected
/// resources") and `ItemSelector` the document a `Map` projects each item through, so
/// each builds a JSON object; `Items` is "the array that the Map state iterates over".
/// `Assign` is absent because its own rule ([`diagnose_assignments`]) is the stricter
/// one, and `Output` because "Output … can be any JSON value".
pub(super) fn declared_member_shape(member: &str) -> Option<DeclaredShape> {
    match member {
        ARGUMENTS_MEMBER | ITEM_SELECTOR_MEMBER => Some(DeclaredShape::Document),
        ITEMS_MEMBER => Some(DeclaredShape::Array),
        _ => None,
    }
}

/// The member a JSONata `Map` state holds the array it iterates in: "Items".
pub(super) const ITEMS_MEMBER: &str = "Items";

/// The member a JSONata `Choice` rule states its test in: "Condition".
pub(super) const CONDITION_MEMBER: &str = "Condition";

/// Every FIELD inside `value` whose text CARRIES the marks a JSONata expression is
/// embedded between without BEING one such expression: the path from the member that
/// carries `value` down to that field, paired with the text itself.
///
/// The language embeds an expression as the WHOLE value of a field, opened with `{%`
/// and closed with `%}` — so text that opens one and does not close it, closes one it
/// never opened, carries anything outside the marks, or carries a second pair inside
/// them is a defect of the language's SCHEMA for that field and not the literal the
/// field would otherwise hold. It is told from [`unparsed_fields`], which is about the
/// expression INSIDE a well-formed pair.
///
/// The list is in the order the definition writes those fields, read off `order` for
/// the member at `member_at`, exactly as [`fields_reading`]'s is.
pub(super) fn malformed_expressions(
    value: &Value,
    member_at: &str,
    order: &MemberOrder,
) -> Vec<(String, String)> {
    let mut found = Vec::new();
    walk_fields(vec![(String::new(), value, false)], |path, text, _| {
        if is_malformed_expression(text) {
            found.push((path.to_string(), echoed(text)));
        }
    });
    found.sort();
    order.paths(member_at, &mut found);
    found
}

/// Whether `text` carries the marks an embedded JSONata expression is delimited by
/// without being one whole expression between them.
pub(super) fn is_malformed_expression(text: &str) -> bool {
    let text = text.trim();
    let opens = text.contains(EXPRESSION_OPEN);
    if !opens && !text.contains(EXPRESSION_CLOSE) {
        return false;
    }
    let Some(inner) = text
        .strip_prefix(EXPRESSION_OPEN)
        .and_then(|rest| rest.strip_suffix(EXPRESSION_CLOSE))
    else {
        return true;
    };
    inner.contains(EXPRESSION_OPEN) || inner.contains(EXPRESSION_CLOSE)
}

/// The marks the Amazon States Language embeds a JSONata expression between.
pub(super) const EXPRESSION_OPEN: &str = "{%";
pub(super) const EXPRESSION_CLOSE: &str = "%}";

/// What a diagnostic says about a value that is no embedded JSONata expression: the
/// text, quoted, and the form an embedded expression takes.
///
/// The one sentence every such value is stated by — the text that carries the marks
/// without being one expression ([`malformed_expressions`]) and the literal string
/// written at a member whose value the language evaluates
/// ([`DeclaredShape::unsatisfied`]) — so one rule is not worded two ways.
pub(super) fn malformed_expression_message(text: &str) -> String {
    format!(
        "'{text}' is not a JSONata expression: an expression is the whole value of the field, \
         opened with '{EXPRESSION_OPEN}' and closed with '{EXPRESSION_CLOSE}'"
    )
}

/// Visit every string `roots` carries, with the path from its root down to it and
/// whether it is the value of a JSONPath reference field (a member whose name ends in
/// `.$`), which is what makes a string a reference rather than a literal.
///
/// The one walk of a caller-shaped document this module reads a state's fields with,
/// so the path a field is reported at cannot differ between what reads it. It is
/// ITERATIVE: the document is a caller's, so it carries its own stack rather than the
/// thread's, and each path is built through [`nested_at`], so it is bounded as it
/// grows.
pub(super) fn walk_fields(roots: Vec<(String, &Value, bool)>, mut visit: impl FnMut(&str, &str, bool)) {
    let mut pending = roots;
    while let Some((path, value, reference_field)) = pending.pop() {
        match value {
            Value::String(text) => visit(&path, text, reference_field),
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    pending.push((indexed_at(&path, index), item, reference_field));
                }
            }
            Value::Object(members) => {
                for (member, child) in members {
                    pending.push((
                        nested_at(&path, format_args!("/{}", echoed(member))),
                        child,
                        member.ends_with(".$"),
                    ));
                }
            }
            _ => {}
        }
    }
}

/// The FIELD a JSONata `expression` reads `term` through, or `None` when it reads it
/// nowhere.
///
/// A field expression is the term together with the member accessors written after it:
/// the language reads a member of a value by a `.` followed by that member's name, so
/// the field runs from the term through every such step that follows it and ends at the
/// first character that can be part of neither. A term that is itself only the start of
/// a longer name is read to the end of that name, since what was written there is a
/// different field and not the term at all.
///
/// The result is [`echoed`]: the accessors are the caller's own text.
pub(super) fn field_read(expression: &str, term: &str) -> Option<String> {
    let read = &expression[expression.find(term)?..];
    let bytes = read.as_bytes();
    let mut end = term.len();
    while bytes.get(end).is_some_and(|byte| is_member_byte(*byte)) {
        end += 1;
    }
    while bytes.get(end) == Some(&b'.') {
        let mut step = end + 1;
        let name = step;
        while bytes.get(step).is_some_and(|byte| is_member_byte(*byte)) {
            step += 1;
        }
        if step == name {
            break;
        }
        end = step;
    }
    Some(echoed(&read[..end]))
}

/// Whether `byte` can be part of a name written without quoting: what bounds the field
/// expression [`field_read`] reads, and the `$name` term
/// [`super::scan_expression`] reads.
pub(crate) fn is_member_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The payload templates a JSONPath state renders: every member of one is a LITERAL
/// unless its name ends in `.$`, which is what makes its value a path.
pub(super) const PAYLOAD_TEMPLATE_MEMBERS: &[&str] = &["ItemSelector", "Parameters", "ResultSelector"];

/// Members whose string value names something — a state, a type, a language — rather
/// than holding the state's data, so a `$` in one is part of that name.
pub(super) const NAMING_MEMBERS: &[&str] = &[
    "Comment",
    "Default",
    "Next",
    "QueryLanguage",
    "StartAt",
    "Type",
];

/// The WARNINGS a state written in JSONPath can carry — each one is a value that
/// READS as a path or an intrinsic invocation where the language takes a literal, so
/// the definition is created and the value is used verbatim — and the one ERROR about
/// the other direction: a field whose NAME makes its value a path, holding text that is
/// neither a path nor an intrinsic invocation ([`diagnose_reference_fields`]).
pub(super) fn diagnose_jsonpath_state(
    name: &str,
    state: &Map<String, Value>,
    state_type: &str,
    here: &str,
    into: &mut Diagnosis,
) {
    // A `"<name>.$"` member is READ from the state's data, so what it holds has to be
    // something the language can read: the payload templates the state renders and the
    // variables it assigns are where such a member is written.
    for member in into.order().names(here, state) {
        if !PAYLOAD_TEMPLATE_MEMBERS.contains(&member.as_str()) && member != ASSIGN_MEMBER {
            continue;
        }
        if let Some(declared) = state.get(member) {
            diagnose_reference_fields(
                declared,
                &nested_at(here, format_args!("/{}", echoed(member))),
                into,
            );
        }
    }
    // The blocks of assignments the state declares beside its own, which are read from
    // the state's data exactly as that one is ([`nested_assignment_blocks`]).
    for (at_block, block) in nested_assignment_blocks(state, here) {
        diagnose_reference_fields(block, &at_block, into);
    }
    // PASS_RESULT_IS_STATIC: "Attempt to use a path in the result of a pass state".
    if state_type == "Pass" {
        if let Some(result) = state.get("Result").and_then(Value::as_str) {
            if looks_like_a_path(result) {
                into.push(warning(
                    PASS_RESULT_IS_STATIC,
                    at(here, "/Result"),
                    format!(
                        "the 'Result' of state '{name}' holds '{}', which reads as a path, \
                         but a 'Result' is the state's literal result: 'Parameters' or \
                         'ResultPath' read a path",
                        echoed(result)
                    ),
                ));
            }
        }
    }
    // NO_DOLLAR: "No `.$` on a field that appears to be a JSONPath or Intrinsic
    // Function".
    // NO_DOLLAR: "No `.$` on a field that appears to be a JSONPath or Intrinsic
    // Function". The state's own members are read in the order the definition writes
    // them, as everywhere here, so a state carrying two payload templates reports the
    // one it writes first first.
    for (member, declared) in into.order().members(here, state) {
        if !PAYLOAD_TEMPLATE_MEMBERS.contains(&member.as_str()) {
            continue;
        }
        let Some(template) = declared.as_object() else {
            continue;
        };
        let members = into
            .order()
            .members(&nested_at(here, format_args!("/{member}")), template);
        for (key, value) in members {
            let Some(text) = value.as_str() else {
                continue;
            };
            if key.ends_with(".$") || !(looks_like_a_path(text) || looks_like_an_intrinsic(text)) {
                continue;
            }
            let key = echoed(key);
            let text = echoed(text);
            into.push(warning(
                NO_DOLLAR,
                at(here, &format!("/{member}/{key}")),
                format!(
                    "'{key}' of the '{member}' of state '{name}' holds '{text}', which reads as a \
                     path or an intrinsic function, but a member evaluated as one is named \
                     '{key}.$'"
                ),
            ));
        }
    }
    // NO_PATH: "Field value looks like a path, but field name does not end with
    // 'Path'".
    for (member, value) in into.order().members(here, state) {
        let Some(text) = value.as_str() else {
            continue;
        };
        if NAMING_MEMBERS.contains(&member.as_str())
            || member.ends_with("Path")
            || member.ends_with(".$")
            || (state_type == "Pass" && member == "Result")
            || !looks_like_a_path(text)
        {
            continue;
        }
        let member = echoed(member);
        let text = echoed(text);
        into.push(warning(
            NO_PATH,
            at(here, &format!("/{member}")),
            format!(
                "the '{member}' of state '{name}' holds '{text}', which reads as a path, but \
                 '{member}' does not end in 'Path', so it is used as the literal it is"
            ),
        ));
    }
}
