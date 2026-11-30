// SPDX-License-Identifier: CC0-1.0

//! The TEMPLATE a registered maintenance-window task's parameters are, and the live ids one
//! dispatch of that task resolves them against.
//!
//! "The parameters that the task should use during execution"
//! (`MaintenanceWindowTask$TaskInvocationParameters`) are registered once and dispatched many
//! times — once per occurrence the window's schedule names, and once per target inside each of
//! those runs — so a parameter value stating `{{WINDOW_EXECUTION_ID}}` cannot be a constant:
//! what it names is the run being dispatched, which the registration cannot know. Systems
//! Manager therefore rewrites those parameter values as it hands them to the target, replacing
//! each `{{…}}` placeholder it knows with the id of the dispatch being made, and the target
//! sees real ids. This module is that rewrite; WHICH call carries the rewritten parameters is
//! [`super::maintenance_window_task_calls`]'s.
//!
//! Only the DELIVERED copy is rewritten. The registration itself is what a read of the task
//! reports (`GetMaintenanceWindowTask`, `DescribeMaintenanceWindowTasks`), so the template is
//! stored and read back exactly as it was registered, and the expansion lives only in the
//! document one dispatch carries.
//!
//! A placeholder this dispatch holds NO id for is left standing as written: the text is handed
//! on verbatim rather than replaced with a value nothing minted, and so is anything else in
//! `{{…}}` — a target's own templating, a `{{ssm:…}}` reference — which is the target's to
//! resolve and not this service's.
//!
//! WHAT a reference is, where it ends and how much a substitution may grow are not decided
//! here: `{{ Name }}` is the one reference form this service reads everywhere, so the scan and
//! the substitution are [`super::document_references`]' and this module supplies only the ids
//! and the policy for a name it holds none for ([`super::document_references::resolved_leaving_unheld`]).

use super::document_references::resolved_leaving_unheld;

/// The pseudo parameter naming "the ID of the maintenance window"
/// (`MaintenanceWindowIdentity$WindowId`).
const WINDOW_ID: &str = "WINDOW_ID";

/// The one naming "the task ID" of the registered task being dispatched
/// (`MaintenanceWindowTask$WindowTaskId`).
const WINDOW_TASK_ID: &str = "WINDOW_TASK_ID";

/// The one naming "the ID of the target definition in this maintenance window"
/// (`MaintenanceWindowTarget$WindowTargetId`) this dispatch is for.
const WINDOW_TARGET_ID: &str = "WINDOW_TARGET_ID";

/// The one naming "the ID of the maintenance window execution"
/// (`MaintenanceWindowExecution$WindowExecutionId`) — the RUN being dispatched.
const WINDOW_EXECUTION_ID: &str = "WINDOW_EXECUTION_ID";

/// The one naming "the ID of the specific task execution in the maintenance window execution"
/// (`MaintenanceWindowExecutionTaskIdentity$TaskExecutionId`).
const TASK_EXECUTION_ID: &str = "TASK_EXECUTION_ID";

/// The one naming "the ID of the task invocation"
/// (`MaintenanceWindowExecutionTaskInvocationIdentity$InvocationId`).
const INVOCATION_ID: &str = "INVOCATION_ID";

/// The fewest bytes of a template one reference can take up (`{{x}}` minus the name), which is
/// what bounds how many of them a template of a given length can hold.
const SHORTEST_REFERENCE: usize = 4;

/// The live ids ONE dispatch of a registered maintenance-window task resolves its parameter
/// templates against.
///
/// Every id here is one the run that opened the dispatch minted or the registration it
/// dispatches holds ([`super::maintenance_window_runs`]), so an expansion names the records a
/// caller can read the dispatch back through and nothing else.
#[derive(Debug, Clone, Copy)]
pub struct InvocationIds<'ids> {
    /// The window whose schedule opened the run.
    pub window_id: &'ids str,
    /// The registered task being dispatched.
    pub window_task_id: &'ids str,
    /// The run the dispatch belongs to.
    pub window_execution_id: &'ids str,
    /// The task execution of that run this dispatch is part of.
    pub task_execution_id: &'ids str,
    /// The invocation itself.
    pub invocation_id: &'ids str,
    /// The registered target this invocation is for, or `None` for one against the node
    /// criteria the task itself names — which holds no target registration to name.
    pub window_target_id: Option<&'ids str>,
}

impl InvocationIds<'_> {
    /// `template` with every pseudo parameter this dispatch holds an id for replaced by that
    /// id, and every other reference left exactly as written.
    #[must_use]
    pub fn expanded(&self, template: &str) -> String {
        let mut budget = self.expansion_ceiling(template);
        resolved_leaving_unheld(
            template,
            &|stated| self.resolved(stated.trim()).map(str::to_string),
            &mut budget,
        )
        // The ceiling is this template's own worst case, so the shared scan cannot run over
        // it; a text it could not resolve is handed to the target as it was registered.
        .unwrap_or_else(|_| template.to_string())
    }

    /// The most the expansion of `template` can come to, which is what the shared scan is
    /// given as its budget.
    ///
    /// COMPUTED from this dispatch rather than chosen: a reference is at least four bytes of
    /// the template, so the template holds at most one per four, and each one this dispatch
    /// resolves grows by no more than the longest of its own ids.
    fn expansion_ceiling(&self, template: &str) -> usize {
        let longest = [
            self.window_id.len(),
            self.window_task_id.len(),
            self.window_execution_id.len(),
            self.task_execution_id.len(),
            self.invocation_id.len(),
            self.window_target_id.map_or(0, str::len),
        ]
        .into_iter()
        .max()
        .unwrap_or_default();
        template
            .len()
            .saturating_add(template.len() / SHORTEST_REFERENCE * longest)
    }

    /// The live id the pseudo parameter `stated` names, or `None` for one this dispatch holds
    /// no id for — including one that names no record of a window run at all.
    fn resolved(&self, stated: &str) -> Option<&str> {
        match stated {
            WINDOW_ID => Some(self.window_id),
            WINDOW_TASK_ID => Some(self.window_task_id),
            WINDOW_TARGET_ID => self.window_target_id,
            WINDOW_EXECUTION_ID => Some(self.window_execution_id),
            TASK_EXECUTION_ID => Some(self.task_execution_id),
            INVOCATION_ID => Some(self.invocation_id),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    //! The expansion rule over a SET of templates rather than one. What a whole dispatch
    //! delivers — a window's `RUN_COMMAND` and `AUTOMATION` tasks, and its `STEP_FUNCTIONS`
    //! task across services — is driven through real requests in
    //! `tests/all/maintenance_window_pseudo_parameters.rs` and
    //! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`.

    use super::*;

    /// The ids every row below resolves against, shaped like the ids a run really mints.
    fn ids() -> InvocationIds<'static> {
        InvocationIds {
            window_id: "mw-0123456789abcdef0",
            window_task_id: "11111111-1111-1111-1111-111111111111",
            window_execution_id: "22222222-2222-2222-2222-222222222222",
            task_execution_id: "33333333-3333-3333-3333-333333333333",
            invocation_id: "44444444-4444-4444-4444-444444444444",
            window_target_id: Some("55555555-5555-5555-5555-555555555555"),
        }
    }

    /// RULE: each pseudo parameter the dispatch holds an id for is replaced by that id, wherever
    /// in the value it stands and however often; everything else is handed on verbatim. The rows
    /// differ along which parameter is stated, where in the text it stands, how many stand in
    /// one value, and what surrounds it.
    #[test]
    fn every_pseudo_parameter_a_dispatch_holds_an_id_for_is_replaced() {
        // (case, the registered template, the expansion)
        let rows: [(&str, &str, String); 10] = [
            ("a value that is nothing but the window", "{{WINDOW_ID}}", "mw-0123456789abcdef0".to_string()),
            (
                "the registered task",
                "{{WINDOW_TASK_ID}}",
                "11111111-1111-1111-1111-111111111111".to_string(),
            ),
            (
                "the registered target",
                "{{WINDOW_TARGET_ID}}",
                "55555555-5555-5555-5555-555555555555".to_string(),
            ),
            (
                "the run",
                "{{WINDOW_EXECUTION_ID}}",
                "22222222-2222-2222-2222-222222222222".to_string(),
            ),
            (
                "the task execution",
                "{{TASK_EXECUTION_ID}}",
                "33333333-3333-3333-3333-333333333333".to_string(),
            ),
            (
                "the invocation",
                "{{INVOCATION_ID}}",
                "44444444-4444-4444-4444-444444444444".to_string(),
            ),
            (
                "one embedded in surrounding text",
                "run of {{WINDOW_ID}} now",
                "run of mw-0123456789abcdef0 now".to_string(),
            ),
            (
                "whitespace inside the braces",
                "{{ WINDOW_ID }}",
                "mw-0123456789abcdef0".to_string(),
            ),
            (
                "several in one value, one of them twice",
                r#"{"a":"{{WINDOW_ID}}","b":"{{INVOCATION_ID}}","c":"{{WINDOW_ID}}"}"#,
                r#"{"a":"mw-0123456789abcdef0","b":"44444444-4444-4444-4444-444444444444","c":"mw-0123456789abcdef0"}"#.to_string(),
            ),
            ("a value stating none at all", "plain text", "plain text".to_string()),
        ];

        for (case, template, expected) in rows {
            let actual = ids().expanded(template);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: text this dispatch holds no id for is left standing as written — a name that is no
    /// pseudo parameter, another service's templating, an unclosed opening — so nothing is
    /// replaced with a value nothing minted. The rows differ along what the braces hold and
    /// WHERE in the value they stand — at its start, after ordinary text, or with text on both
    /// sides — because an opening that delimits nothing must leave the text around it alone
    /// too.
    #[test]
    fn text_no_id_stands_for_is_left_as_written() {
        // (case, the registered template)
        let rows: [(&str, &str); 9] = [
            ("a name that is no pseudo parameter", "{{NOT_A_PSEUDO_PARAMETER}}"),
            ("a parameter reference of another surface", "{{ssm:/app/version}}"),
            ("a document parameter the target resolves", "{{ Command }}"),
            ("the same name in lower case", "{{window_id}}"),
            ("an opening with no close", "{{WINDOW_ID"),
            ("an opening with no close, after ordinary text", "echo {{WINDOW_ID"),
            (
                "an opening with no close, with text on both sides",
                "echo {{WINDOW_ID and more",
            ),
            (
                "a name no id stands for, after ordinary text",
                "echo {{NOT_A_PSEUDO_PARAMETER}} and more",
            ),
            ("empty braces", "{{}}"),
        ];

        for (case, template) in rows {
            let actual = ids().expanded(template);
            assert_eq!(
                actual, template,
                "case {case:?}: expected the text handed on verbatim, got {actual:?}"
            );
        }
    }

    /// RULE: where a reference BEGINS is the shared scan's answer and not this module's
    /// ([`crate::state::document_references`]), so a doubled opening is a reference starting at
    /// the inner one — the brace before it is ordinary text, as it is for every other reader of
    /// this form in the service.
    #[test]
    fn where_a_reference_begins_is_the_shared_scans_answer() {
        // (case, the registered template, the expansion)
        let rows: [(&str, &str, String); 2] = [
            (
                "an opening doubled before a name an id stands for",
                "{{{{WINDOW_ID}}",
                "{{mw-0123456789abcdef0".to_string(),
            ),
            (
                "an opening doubled before a name none stands for",
                "{{{{NOT_A_PSEUDO_PARAMETER}}",
                "{{{{NOT_A_PSEUDO_PARAMETER}}".to_string(),
            ),
        ];

        for (case, template, expected) in rows {
            let actual = ids().expanded(template);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a pseudo parameter naming a record this dispatch has none of — a target
    /// registration, for an invocation against the task's own node criteria — is left standing
    /// too, while the ids the dispatch does hold still resolve.
    #[test]
    fn a_dispatch_against_no_registered_target_leaves_that_parameter_standing() {
        let mut ids = ids();
        ids.window_target_id = None;
        // (case, the registered template, the expansion)
        let rows: [(&str, &str, String); 3] = [
            (
                "the target parameter it holds no id for",
                "{{WINDOW_TARGET_ID}}",
                "{{WINDOW_TARGET_ID}}".to_string(),
            ),
            (
                "an id it does hold, beside it",
                "{{WINDOW_TARGET_ID}}/{{INVOCATION_ID}}",
                "{{WINDOW_TARGET_ID}}/44444444-4444-4444-4444-444444444444".to_string(),
            ),
            (
                "an id it does hold, followed by an opening with no close",
                "{{INVOCATION_ID}} tail {{UNCLOSED",
                "44444444-4444-4444-4444-444444444444 tail {{UNCLOSED".to_string(),
            ),
        ];

        for (case, template, expected) in rows {
            let actual = ids.expanded(template);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
