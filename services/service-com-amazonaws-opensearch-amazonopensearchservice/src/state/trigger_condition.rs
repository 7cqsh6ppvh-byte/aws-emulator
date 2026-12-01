// SPDX-License-Identifier: CC0-1.0

//! Whether a monitor's TRIGGER fires: the condition the caller wrote, evaluated over the
//! results of that monitor's own run.
//!
//! "Triggers define the conditions that, if met, generate alerts" — a query-level trigger's
//! condition is a script the CALLER wrote over the run's context (`ctx.results`, the search
//! responses the monitor's inputs produced), and whether it holds is the whole difference
//! between a notification being published and being withheld. So the condition is EXECUTED
//! rather than read: nothing here matches on its text, and nothing decides a trigger by what
//! the request looked like.
//!
//! The engine is this service's own bounded one ([`super::scripting`]) — the QuickJS
//! interpreter embedded in this process, with the ceilings stated there. A condition the
//! engine cannot compile, or one that does not produce a boolean, is reported as the TRIGGER's
//! own error, exactly as the plugin reports a condition it could not run, and the trigger does
//! not fire: nothing is published for a condition that was not shown to hold. A declaration
//! spelled in the scripting language's own keywords rather than in the expression grammar the
//! engine evaluates is such a source — it is reported as a condition this cluster could not
//! compile, and never read as true.
//!
//! # What the condition can reach
//!
//! ONE engine per run, which is the budget itself ([`Budget`]): every condition of the run is
//! compiled into it and nothing of one RUN is reachable from the next. The context is handed
//! in as a JSON value and the condition is called as a function of it, so the only data it
//! reads is that run's own context.
//!
//! # What bounds it
//!
//! The budget is the whole REQUEST's ([`Budget`]), so a monitor carrying several triggers
//! cannot add its ceilings up: the clock, the step budget, the memory and stack ceilings and
//! the source ceiling are [`super::scripting`]'s, and which bound was breached is latched in
//! host state the condition cannot reach.
//!
//! WHERE IT RUNS: with no store of this service held, and off the async worker serving the
//! request — the caller of this module is what arranges both
//! (`crate::service::domain_rest::monitor_run`), so the condition occupies neither the store
//! every other caller waits on nor the runtime's ability to serve anything else.

use ::serde_json::{json, Value};

pub use super::scripting::Budget;

use super::scripting::{Program, Ran, MAX_SOURCE_BYTES};

/// What evaluating one trigger condition came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evaluated {
    /// The condition produced a boolean: whether the trigger fires.
    Decided(bool),
    /// The condition could not be evaluated, or produced something that is not a boolean.
    /// The text is what the trigger's own error reports.
    Failed(String),
}

impl Budget {
    /// The budget one run of a monitor has — the whole request's, as
    /// [`super::scripting::Budget`] states.
    #[must_use]
    pub fn for_one_run() -> Self {
        Self::for_one_request(CONDITIONS_SUBJECT)
    }
}

/// What a stop of this request's budget calls the scripts it stopped.
const CONDITIONS_SUBJECT: &str = "the trigger conditions of this run";

/// Evaluate `source` over `context` — the `ctx` of the run — and say whether the trigger
/// fires.
///
/// `context` is this emulator's own run context, built from the monitor and the results its
/// inputs produced, so the condition reads the same `ctx` the message template renders.
/// `budget` is the whole REQUEST's ([`Budget`]), so what this evaluation spends is taken off
/// what the rest of the run has left.
#[must_use]
pub fn evaluate(budget: &Budget, source: &str, context: &Value) -> Evaluated {
    if let Some(breach) = budget.breach() {
        // A run whose budget an earlier condition already spent evaluates no further
        // condition: the breach is this one's answer too.
        return Evaluated::Failed(breach);
    }
    if source.trim().is_empty() {
        return Evaluated::Failed("the trigger condition carries no script source".to_string());
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Evaluated::Failed(format!(
            "the trigger condition is longer than the {MAX_SOURCE_BYTES} bytes this \
             cluster evaluates"
        ));
    }
    let program = match Program::compiled(budget, &context_prelude(), source) {
        Ok(program) => program,
        Err(Ran::Raised(raise)) => {
            return Evaluated::Failed(format!(
                "the trigger condition could not be compiled: {raise}"
            ))
        }
        Err(stopped) => return Evaluated::Failed(stop_reported(stopped)),
    };
    match program.ran(budget, &json!({ CONTEXT_PARAMETER: context })) {
        // A trigger condition decides whether the trigger fires, so it has to produce a
        // boolean: anything else is a condition that did not decide, and is reported as the
        // trigger's own error rather than read as true or false.
        Ran::Produced(Value::Bool(decided)) => Evaluated::Decided(decided),
        Ran::Produced(_) => {
            Evaluated::Failed("the trigger condition did not produce a boolean".to_string())
        }
        Ran::Raised(raise) => Evaluated::Failed(format!("the trigger condition raised: {raise}")),
        stopped => Evaluated::Failed(stop_reported(stopped)),
    }
}

/// What a stop — a breached bound, or an engine that could not be stood up — reports.
fn stop_reported(stopped: Ran) -> String {
    match stopped {
        Ran::Stopped(reason) => reason,
        // Unreachable: every other variant is answered where it arises.
        _ => "the trigger condition was not evaluated".to_string(),
    }
}

/// The name the run context is bound to inside the condition — the one the plugin's own
/// trigger conditions read (`ctx.results[0]…`).
const CONTEXT_PARAMETER: &str = "ctx";

/// The engine's own JS that puts the run context in scope under that name, which is what the
/// condition is compiled with in front of it.
fn context_prelude() -> String {
    format!(
        "const {CONTEXT_PARAMETER} = {}.{CONTEXT_PARAMETER};",
        super::scripting::BINDINGS
    )
}
