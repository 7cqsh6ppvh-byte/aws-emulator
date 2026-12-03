// SPDX-License-Identifier: CC0-1.0

//! Reading the DOCUMENT one GraphQL request carries: which operation of it is executed, the
//! fields that operation selects once its fragments are expanded, and the arguments and values
//! those selections state.
//!
//! Moved out of [`super`] unchanged, so the execution that walks a selection and the reading
//! that produced it are each one file with one concern.

use super::*;

/// Which root operation type an operation's fields belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Query,
    Mutation,
    Subscription,
}

impl OperationKind {
    /// The ROOT OPERATION TYPE this operation is of, as GraphQL names the three of them: the
    /// key an operation-level enhanced series is dimensioned on
    /// ([`super::metrics::OPERATION_DIMENSION`]), which names the operation type and not
    /// whatever one document happened to call its operation.
    pub(super) fn root_operation_type(self) -> &'static str {
        match self {
            Self::Query => "Query",
            Self::Mutation => "Mutation",
            Self::Subscription => "Subscription",
        }
    }
}

/// One operation of a document: which kind it is, the variables it is parameterised by, and
/// the fields it selects.
pub(super) struct Operation {
    pub(super) kind: OperationKind,
    /// The variable definitions the operation declares, which the request's own `variables`
    /// are coerced against ([`variable_values`]), and `None` for an operation that declares
    /// none.
    pub(super) variable_definitions: Option<::apollo_parser::cst::VariableDefinitions>,
    pub(super) selection_set: Option<::apollo_parser::cst::SelectionSet>,
}

/// The operation to execute: the one the request named, or — for a request that names none —
/// the document's only operation, which is the only case GraphQL leaves unambiguous
/// ("if `operationName` is null ... the document is expected to contain only one
/// operation").
pub(super) fn selected_operation(
    document: &::apollo_parser::cst::Document,
    operation_name: Option<&str>,
) -> Option<Operation> {
    use ::apollo_parser::cst;
    let mut operations: Vec<cst::OperationDefinition> = document
        .definitions()
        .filter_map(|definition| match definition {
            cst::Definition::OperationDefinition(operation) => Some(operation),
            _ => None,
        })
        .collect();
    let chosen = match operation_name {
        Some(wanted) => operations.into_iter().find(|operation| {
            operation
                .name()
                .is_some_and(|name| name.text().as_str() == wanted)
        })?,
        None if operations.len() == 1 => operations.remove(0),
        None => return None,
    };
    let kind = match chosen.operation_type() {
        None => OperationKind::Query,
        Some(declared) => {
            if declared.mutation_token().is_some() {
                OperationKind::Mutation
            } else if declared.subscription_token().is_some() {
                OperationKind::Subscription
            } else {
                OperationKind::Query
            }
        }
    };
    Some(Operation {
        kind,
        variable_definitions: chosen.variable_definitions(),
        selection_set: chosen.selection_set(),
    })
}

/// One selected field of a selection set: the key it is reported under, the field it
/// selects, the arguments it carries and its own sub-selection.
#[derive(Debug, Clone)]
pub struct SelectedField {
    /// The response key: the alias where the selection carries one, and the field's own name
    /// otherwise ("the response key of a selection is its alias if one is defined").
    pub key: String,
    pub name: String,
    pub arguments: JsonMap<String, Json>,
    pub selections: Vec<SelectedField>,
    /// WHERE in the request's document this selection was written, which is the position a
    /// validation error about it states ([`DocumentLocation`]), and `None` for a selection
    /// the reading could not place in the document.
    pub location: Option<DocumentLocation>,
}

/// Reading ONE request's document into the fields it selects: what the reading needs, and
/// what bounds how much of it the document may ask for.
///
/// The budget is what makes the expansion safe. A selection set's own width
/// ([`MAX_SELECTED_FIELDS`]) and the depth it may nest to ([`MAX_SELECTION_DEPTH`]) bound
/// each LEVEL, and their product does not bound the total — a chain of fragments each
/// spreading the next multiplies one level's width by the next's — so the number of NODES the
/// whole document expands to is counted down from [`MAX_SELECTED_NODES`] across every level
/// and every splice: every field read and every fragment spliced spends one, so a document
/// whose fragments select no field at all is bounded too. A document that asks for more is
/// refused before the expansion is built, so one request cannot choose how much work or
/// memory reading it costs.
pub(super) struct Expansion<'a> {
    pub(super) document: &'a ::apollo_parser::cst::Document,
    /// The document's own TEXT, which the position of each selection it reads is counted in
    /// ([`DocumentLocation::of`]).
    pub(super) source: &'a str,
    pub(super) variables: &'a JsonMap<String, Json>,
    /// How many more fields this document may expand to, all levels together.
    pub(super) remaining: usize,
    /// How many more bytes of substituted ARGUMENT this document may hold, which
    /// [`MAX_ARGUMENT_BYTES`] starts at ([`read_arguments`] states why it is counted).
    pub(super) held: usize,
    /// The fragments being spliced right now, innermost last: a spread that re-enters one is
    /// refused rather than expanded, so a cyclic fragment is reported instead of fanning
    /// out until a bound stops it.
    pub(super) spreading: Vec<String>,
}

impl Expansion<'_> {
    /// Read one selection set into the fields it selects, splicing in the selections of
    /// every fragment it spreads.
    pub(super) fn selection_set(
        &mut self,
        selection_set: Option<&::apollo_parser::cst::SelectionSet>,
        depth: usize,
    ) -> Result<Vec<SelectedField>, String> {
        use ::apollo_parser::cst;
        if depth >= MAX_SELECTION_DEPTH {
            return Err(format!("{TOO_DEEP} {MAX_SELECTION_DEPTH}."));
        }
        let Some(selection_set) = selection_set else {
            return Ok(Vec::new());
        };
        let mut fields: Vec<SelectedField> = Vec::new();
        for selection in selection_set.selections() {
            if fields.len() >= MAX_SELECTED_FIELDS {
                return Err(format!("{TOO_MANY_FIELDS} {MAX_SELECTED_FIELDS}."));
            }
            match selection {
                cst::Selection::Field(selected) => {
                    let Some(name) = selected.name().map(|name| name.text().to_string()) else {
                        continue;
                    };
                    let key = selected
                        .alias()
                        .and_then(|alias| alias.name())
                        .map(|alias| alias.text().to_string())
                        .unwrap_or_else(|| name.clone());
                    // Spent BEFORE the field is read, so the sub-selection below is read
                    // under what is left rather than past it.
                    self.spend()?;
                    let arguments =
                        read_arguments(selected.arguments(), self.variables, &mut self.held)?;
                    let selections =
                        self.selection_set(selected.selection_set().as_ref(), depth + 1)?;
                    fields.push(SelectedField {
                        key,
                        name,
                        arguments,
                        selections,
                        location: DocumentLocation::of(
                            self.source,
                            cst::CstNode::syntax(&selected),
                        ),
                    });
                }
                // An inline fragment selects on the same object its parent does, so its own
                // selections are the parent's. The type condition decides nothing here: what
                // a field resolves to is the resolver attached to it, not the document's
                // guess at the object's type.
                cst::Selection::InlineFragment(inline) => {
                    // Spent for the SPLICE as well as for the fields it produces: a spread
                    // that selects no field at all is still work this document asked for, so
                    // it is counted against the same budget.
                    self.spend()?;
                    let spliced = self.selection_set(inline.selection_set().as_ref(), depth + 1)?;
                    fields.extend(spliced);
                    self.within_width(fields.len())?;
                }
                cst::Selection::FragmentSpread(spread) => {
                    self.spend()?;
                    let Some(name) = spread
                        .fragment_name()
                        .and_then(|fragment| fragment.name())
                        .map(|name| name.text().to_string())
                    else {
                        continue;
                    };
                    if self.spreading.contains(&name) {
                        return Err(format!("{CYCLIC_FRAGMENT} {name}."));
                    }
                    let Some(definition) = fragment_definition(self.document, &name) else {
                        return Err(format!("{NO_SUCH_FRAGMENT} {name}."));
                    };
                    self.spreading.push(name);
                    let spliced = self.selection_set(Some(&definition), depth + 1);
                    self.spreading.pop();
                    fields.extend(spliced?);
                    self.within_width(fields.len())?;
                }
            }
        }
        Ok(fields)
    }

    /// Spend one node of this document's budget, or refuse the document for asking for more
    /// than [`MAX_SELECTED_NODES`] nodes in all.
    pub(super) fn spend(&mut self) -> Result<(), String> {
        if self.remaining == 0 {
            return Err(format!("{TOO_MANY_NODES} {MAX_SELECTED_NODES}."));
        }
        self.remaining -= 1;
        Ok(())
    }

    /// Refuse a selection set that `selected` fields wide: the width is checked again after
    /// a splice, because a fragment's own selections land in the set all at once and so can
    /// carry it past [`MAX_SELECTED_FIELDS`] rather than up to it.
    pub(super) fn within_width(&self, selected: usize) -> Result<(), String> {
        if selected > MAX_SELECTED_FIELDS {
            return Err(format!("{TOO_MANY_FIELDS} {MAX_SELECTED_FIELDS}."));
        }
        Ok(())
    }
}

/// The selection set the fragment `name` defines, or `None` when the document defines no
/// such fragment.
pub(super) fn fragment_definition(
    document: &::apollo_parser::cst::Document,
    name: &str,
) -> Option<::apollo_parser::cst::SelectionSet> {
    use ::apollo_parser::cst;
    document.definitions().find_map(|definition| {
        let cst::Definition::FragmentDefinition(fragment) = definition else {
            return None;
        };
        let defined = fragment
            .fragment_name()
            .and_then(|fragment| fragment.name())
            .map(|name| name.text().to_string())?;
        (defined == name).then(|| fragment.selection_set())?
    })
}

/// The arguments one selected field carries, as the document writes them and with the
/// request's own variables substituted for every variable it references.
///
/// `held` is what the whole document may hold in its substituted arguments, counted down
/// across every field it selects: a variable's value is substituted by COPY into each
/// argument that references it, so what the expansion retains is not bounded by the size of
/// the document. `Err` once that is spent, so a document that would expand its own body into
/// more than this is refused before anything is resolved.
pub(super) fn read_arguments(
    arguments: Option<::apollo_parser::cst::Arguments>,
    variables: &JsonMap<String, Json>,
    held: &mut usize,
) -> Result<JsonMap<String, Json>, String> {
    let mut read = JsonMap::new();
    let Some(arguments) = arguments else {
        return Ok(read);
    };
    for argument in arguments.arguments() {
        let Some(name) = argument.name().map(|name| name.text().to_string()) else {
            continue;
        };
        let Some(value) = argument.value() else {
            continue;
        };
        read.insert(name, read_value(&value, variables, 0, held)?);
    }
    Ok(read)
}

/// One GraphQL value as the document writes it, in the JSON a resolver reads it as.
///
/// A variable takes the value the request's `variables` gives it, and one the request does
/// not carry is `null` — "if a variable is not provided, it is considered to have no value".
/// Every value this produces is charged against `held` ([`read_arguments`] states why),
/// weighed through the mapping-template runtime's own reading of what a value occupies, so
/// one service weighs a held value one way.
pub(super) fn read_value(
    value: &::apollo_parser::cst::Value,
    variables: &JsonMap<String, Json>,
    depth: usize,
    held: &mut usize,
) -> Result<Json, String> {
    use ::apollo_parser::cst::{CstNode, Value};
    if depth >= MAX_SELECTION_DEPTH {
        return Ok(Json::Null);
    }
    let read = match value {
        // A variable is substituted by the value the REQUEST carries for it, which is the one
        // value here that the document's own nesting bound does not reach: it is read no deeper
        // than this endpoint reads a selection set, so a value nested past that bound is refused
        // with the sentence the document's own nesting is refused with rather than walked.
        Value::Variable(variable) => {
            let carried = variable
                .name()
                .and_then(|name| variables.get(name.text().as_str()).cloned())
                .unwrap_or(Json::Null);
            if nests_deeper_than(&carried, MAX_SELECTION_DEPTH.saturating_sub(depth)) {
                return Err(format!("{TOO_DEEP} {MAX_SELECTION_DEPTH}."));
            }
            carried
        }
        Value::StringValue(text) => Json::String(String::from(text.clone())),
        Value::ListValue(list) => {
            // A composite is charged for ITS OWN node before its elements are read: a list or
            // an object is retained whatever its elements weigh, so a literal of empty
            // composites costs budget rather than nothing ([`COMPOSITE_NODE_BYTES`]).
            spend(held, COMPOSITE_NODE_BYTES)?;
            let mut elements: Vec<Json> = Vec::new();
            for element in list.values() {
                elements.push(read_value(
                    &element,
                    variables,
                    depth.saturating_add(1),
                    held,
                )?);
            }
            return Ok(Json::Array(elements));
        }
        Value::ObjectValue(object) => {
            spend(held, COMPOSITE_NODE_BYTES)?;
            let mut members = JsonMap::new();
            for member in object.object_fields() {
                let (Some(name), Some(value)) = (member.name(), member.value()) else {
                    continue;
                };
                members.insert(
                    name.text().to_string(),
                    read_value(&value, variables, depth.saturating_add(1), held)?,
                );
            }
            return Ok(Json::Object(members));
        }
        // An enum value is a name, which is how a resolver reads one; every remaining form
        // is a JSON literal already — an integer, a float, a boolean or `null` — so it is
        // read as the document wrote it.
        Value::EnumValue(enumerated) => enumerated
            .name()
            .map(|name| Json::String(name.text().to_string()))
            .unwrap_or(Json::Null),
        other => {
            let text = other.syntax().text().to_string();
            ::serde_json::from_str(text.trim()).unwrap_or(Json::Null)
        }
    };
    // A list and an object are charged for their own node and then through their elements
    // above, so only the values that are read whole are weighed here — which is where a
    // substituted variable lands.
    let weight = mapping_template::weigh(&read, 0)
        .map_err(|_| format!("{TOO_MUCH_ARGUMENT} {MAX_ARGUMENT_BYTES} bytes."))?;
    spend(held, weight)?;
    Ok(read)
}
