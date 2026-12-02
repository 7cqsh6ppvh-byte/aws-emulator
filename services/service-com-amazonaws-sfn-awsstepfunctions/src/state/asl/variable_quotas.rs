// SPDX-License-Identifier: CC0-1.0

//! The three quotas the variables a state ASSIGNS are held to, and the sentence each one
//! is reported with.
//!
//! One concern, split out of [`super`]: the other ceilings there bound the DOCUMENTS a
//! walk builds, while a variable is data the EXECUTION holds on past the state that wrote
//! it — "Assign … store values in variables" — so what one assignment may carry is
//! decided by three quotas of its own, each measured over a different scope and each
//! reported with its own sentence:
//!
//! 1. ONE variable's value ([`MAX_VARIABLE_BYTES`]);
//! 2. the variables ONE STATE assigns, together ([`MAX_STATE_VARIABLE_BYTES`]);
//! 3. the variables the EXECUTION holds IN SCOPE, together
//!    ([`MAX_EXECUTION_VARIABLE_BYTES`]).
//!
//! A value's size is the bytes its JSON serialization takes, quotes and separators
//! included ([`variable_bytes`]), so a caller may sit exactly ON a quota: a value of
//! exactly [`MAX_VARIABLE_BYTES`] bytes is assigned and only one past it is refused.
//!
//! The third quota is measured over what the scope HOLDS rather than over everything the
//! run has ever assigned: a variable assigned a second value takes the place of its
//! first, and the variables of a state machine the walk has LEFT — a `Map` iteration, a
//! `Parallel` branch — are not in scope at all, so both free the space they held, which
//! is how the language scopes an `Assign`.
//!
//! Every one of the three is reported with ASL's own [`DATA_LIMIT_ERROR`] and assigns
//! nothing: the block is built on a copy of the scope and installed only once it is
//! whole, so a state the quota stops leaves the variables exactly as it found them
//! ([`super::walk`]).

use super::*;

/// The most bytes ONE variable's value may carry.
///
/// AWS quota, "Maximum size of a variable": a value past it fails the state with ASL's
/// own [`DATA_LIMIT_ERROR`] and [`variable_size_exceeded`].
pub const MAX_VARIABLE_BYTES: usize = 262_144;

/// The most bytes the variables ONE STATE assigns may carry TOGETHER.
///
/// AWS quota, "Maximum size of variables assigned in a state": the same figure as the
/// per-variable one and a quota of its own, because a state's `Assign` block may declare
/// many members — so a block of several values each inside [`MAX_VARIABLE_BYTES`] is
/// stopped at the member that takes the block past this, with
/// [`state_variable_size_exceeded`].
pub const MAX_STATE_VARIABLE_BYTES: usize = 262_144;

/// The most bytes the variables an execution holds IN SCOPE may carry together: 10 MiB,
/// the published ceiling on "the total size of all variables in an execution".
///
/// Two orders of magnitude above the per-state quota, because it bounds what a whole run
/// retains rather than what one state writes: a definition may assign up to this much
/// live variable data over its states, and an assignment that would leave more in scope
/// fails the state with [`execution_variable_size_exceeded`].
pub const MAX_EXECUTION_VARIABLE_BYTES: usize = 10_485_760;

/// The diagnosis an assignment past [`MAX_VARIABLE_BYTES`] fails with.
///
/// RECORDED text: fixed but for the variable the block names, the state that assigned it
/// and the bytes the value carries, so a client that reads the quota it hit off the cause
/// — and the value's own size — reads here what it reads from the service.
fn variable_size_exceeded(variable: &str, state: &str, bytes: usize) -> String {
    format!(
        "Variable size limit exceeded. Variable '{variable}' in state '{state}' was assigned \
         {bytes} bytes."
    )
}

/// The diagnosis an `Assign` block past [`MAX_STATE_VARIABLE_BYTES`] fails with.
///
/// RECORDED text: it names the member that took the block past the quota, the bytes THAT
/// value carries and by how much the block then went over — the three figures a client
/// needs to tell this quota from the per-variable one, which the same member's own size
/// alone cannot.
fn state_variable_size_exceeded(variable: &str, state: &str, bytes: usize, over: usize) -> String {
    format!(
        "State total variable size limit exceeded. Variable '{variable}' in state '{state}' was \
         assigned {bytes} bytes, which caused the size of variables assigned in the state to \
         exceed its limit by {over} bytes."
    )
}

/// The diagnosis an assignment that would leave more than
/// [`MAX_EXECUTION_VARIABLE_BYTES`] in scope fails with.
///
/// RECORDED text: this quota is about the scope the run HOLDS rather than about one
/// value, so the sentence names the state whose assignments went past it and the overage,
/// and no variable of the block.
fn execution_variable_size_exceeded(state: &str, over: usize) -> String {
    format!(
        "Execution total variable size limit exceeded. State '{state}' assigned variables that \
         exceed the total execution limit by {over} bytes."
    )
}

/// The state whose turn is running, read off the context object (`$$.State.Name`) that
/// turn was built.
///
/// The variable quotas' sentences name the state the assignment was written in, and the
/// context object is where the name of the state being executed already travels to every
/// expression of it ([`super::walk::Interpreter::context_for`]) — so it is read from
/// there rather than threaded through the fields of a node a second time. The empty
/// string for a context carrying no state, which is no state's turn.
pub(super) fn executing_state(context: &Value) -> &str {
    context
        .get("State")
        .and_then(|state| state.get("Name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The bytes the value of ONE variable carries, as the quotas above measure it.
///
/// The count is EXACT and not stopped at any of the quotas: the sentence a refusal
/// carries states the size of the value that was assigned, so the whole document is
/// measured before it is judged. What bounds the document is what BUILT it — a payload
/// template's own allowance, an expression's own ceiling
/// ([`super::super::jsonata::Budget::for_variables`]) — and the walk is charged for the
/// bytes measured here exactly as it is charged for every other document it measures.
///
/// A document nested deeper than this emulator carries is reported as such, which is the
/// one refusal measuring a document can raise.
pub(super) fn variable_bytes(value: &Value) -> Result<usize, Failure> {
    measure_unbounded(value)
}

/// What one state's `Assign` block has written, held to the per-variable and the
/// per-state quotas as each member is built.
///
/// The members of a block are evaluated in order and each reads the ones before it, so
/// they are judged in that order too: the FIRST member past either quota is the one the
/// failure names, and the members after it are never evaluated.
#[derive(Debug, Default)]
pub(super) struct AssignedBytes {
    /// What the members built so far carry together, for [`MAX_STATE_VARIABLE_BYTES`].
    in_this_state: usize,
}

impl AssignedBytes {
    /// Hold the assignment of `variable` to `value`, in the state `context` names, to the
    /// per-variable and the per-state quotas.
    pub(super) fn assigned(
        &mut self,
        variable: &str,
        value: &Value,
        context: &Value,
    ) -> Result<(), Failure> {
        let bytes = variable_bytes(value)?;
        let state = executing_state(context);
        if bytes > MAX_VARIABLE_BYTES {
            return Err(named(
                DATA_LIMIT_ERROR,
                variable_size_exceeded(variable, state, bytes),
            ));
        }
        self.in_this_state = self.in_this_state.saturating_add(bytes);
        if let Some(over) = over(self.in_this_state, MAX_STATE_VARIABLE_BYTES) {
            return Err(named(
                DATA_LIMIT_ERROR,
                state_variable_size_exceeded(variable, state, bytes, over),
            ));
        }
        Ok(())
    }
}

/// Hold the scope an `Assign` block would LEAVE to [`MAX_EXECUTION_VARIABLE_BYTES`].
///
/// Measured over the whole scope rather than over what the state wrote, because the quota
/// is the space the execution's variables occupy: see the module docs for what that frees.
pub(super) fn execution_variable_space(
    variables: &BTreeMap<String, Value>,
    context: &Value,
) -> Result<(), Failure> {
    let mut bytes = 0usize;
    for value in variables.values() {
        bytes = bytes.saturating_add(variable_bytes(value)?);
    }
    match over(bytes, MAX_EXECUTION_VARIABLE_BYTES) {
        Some(over) => Err(named(
            DATA_LIMIT_ERROR,
            execution_variable_size_exceeded(executing_state(context), over),
        )),
        None => Ok(()),
    }
}

/// By how much `bytes` is PAST `quota`, or `None` for a figure inside it.
///
/// A quota is a boundary a caller may sit exactly on, so the figure AT it is inside and
/// only one past it is over.
fn over(bytes: usize, quota: usize) -> Option<usize> {
    bytes.checked_sub(quota).filter(|over| *over > 0)
}
