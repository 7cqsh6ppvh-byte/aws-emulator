// SPDX-License-Identifier: CC0-1.0

//! The FUNCTIONS one container's program defines, held for the rest of the run.
//!
//! A container definition's `command` is the argument vector the image runs, and when that
//! vector hands a program to a shell the whole of the shell language that shell admits is
//! what runs — a FUNCTION DEFINITION (`name() COMPOUND-COMMAND`) included. POSIX states
//! what one is and what calling it does: "a function is a user-defined name that is used as
//! a simple command to call a compound command with new positional parameters", and "when
//! the function is named as a simple command, the commands in the compound command shall be
//! executed". So the definition is a command that CHANGES THE SESSION — it binds the name —
//! and a later simple command naming it runs the body the definition bound, which is why
//! both halves live here: the store the definition writes into, and the body a call reads
//! out of it.
//!
//! The body is kept as the grammar's own tree, cloned out of the parse so it outlives the
//! program text it was read from: a call performs it through the SAME walk every other
//! compound command of the program goes through
//! ([`super::ContainerShell::run_compound_command`]), under the same step, nesting and byte
//! budgets, so a function is no way around any bound this session runs under.
//!
//! The store is bounded like every other thing a session holds: a program may define at most
//! [`MAX_DEFINED_FUNCTIONS`] names, and a definition past that is a command this container
//! did not perform rather than unbounded memory held per run.

use ::std::collections::BTreeMap;
use ::std::sync::Arc;

/// How many function names ONE session holds.
///
/// A capacity bound of this emulator, not a shell limit: no shell publishes a ceiling on how
/// many functions a program may define, and this one is wide enough for any program a task
/// definition carries while keeping what one run holds bounded.
pub(crate) const MAX_DEFINED_FUNCTIONS: usize = 128;

/// The body one defined name is bound to: the compound command the definition wrote, shared
/// rather than copied per call.
pub(crate) type DefinedFunction = Arc<::brush_parser::ast::FunctionBody>;

/// The functions a session's program has defined, by the name each was defined under.
#[derive(Debug, Default)]
pub(crate) struct ShellFunctions {
    /// The body each defined name is bound to.
    defined: BTreeMap<String, DefinedFunction>,
}

impl ShellFunctions {
    /// BIND `name` to `body`, answering `false` when this session is already holding as many
    /// functions as it may ([`MAX_DEFINED_FUNCTIONS`]).
    ///
    /// A name defined a second time is bound to the body defined LAST — "the function
    /// definition shall replace any previous definition of the same name" — which costs no
    /// room and is therefore taken whatever the store holds.
    pub(crate) fn define(
        &mut self,
        name: &str,
        body: &::brush_parser::ast::FunctionBody,
    ) -> bool {
        if !self.defined.contains_key(name) && self.defined.len() >= MAX_DEFINED_FUNCTIONS {
            return false;
        }
        self.defined.insert(name.to_string(), Arc::new(body.clone()));
        true
    }

    /// The body `name` is bound to, and `None` for a name this session has no function for —
    /// which is what makes such a command one resolved against the utilities the container
    /// provides instead.
    pub(crate) fn defined(&self, name: &str) -> Option<DefinedFunction> {
        self.defined.get(name).cloned()
    }
}
