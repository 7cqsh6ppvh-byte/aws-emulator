// SPDX-License-Identifier: CC0-1.0

//! What RENDERING one of a step's mapping templates came to.
//!
//! A template renders the JSON document of a value — the request configuration its data source
//! is handed, or the value the field takes — so the text it produced is read back as that
//! document ([`super::read_rendered`]). An early `#return` is the other way a template ends:
//! "#return(data)" ends the evaluation there and makes the value it names the template's own
//! result, so what the step takes is that VALUE as it stands rather than text to be parsed —
//! a returned string is the string, which is no JSON document — and the step the template
//! belongs to is OVER, exactly as `runtime.earlyReturn(value)` ends the step of a resolver
//! written in APPSYNC_JS ([`super::Evaluated`]).

use super::*;

/// One rendered mapping template: the text it produced, and how it ended.
#[derive(Debug, Clone)]
pub(super) struct Rendered {
    /// The text the run rendered.
    pub(super) text: String,
    /// Whether an early `#return` ended the run: the step the template belongs to is over, so
    /// nothing after it in that step runs.
    pub(super) early: bool,
    /// The value that `#return` named, where it named one — `None` for a run no `#return`
    /// ended and for one whose `#return` named no value, which ends with the text rendered up
    /// to that point.
    pub(super) returned: Option<Json>,
    /// Whether the run READ `$ctx.error`, the failure a data-source call that did not answer
    /// was handed to this half as: a half that never names it has decided nothing about such a
    /// failure, so the call's own refusal is still what the field reports
    /// ([`Execution::run_templates`]).
    pub(super) read_the_error: bool,
}

impl Rendered {
    /// The value this rendering stands for: the value an early `#return` named, and otherwise
    /// the JSON document the text renders.
    pub(super) fn value(&self) -> Result<Json, Failure> {
        match &self.returned {
            Some(returned) => Ok(returned.clone()),
            None => read_rendered(&self.text),
        }
    }
}
