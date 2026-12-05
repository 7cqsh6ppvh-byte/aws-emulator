// SPDX-License-Identifier: CC0-1.0

//! Nothing of its own: a maintenance window whose service role holds the AWS-managed
//! maintenance-window policy's statements INLINE starting its `STEP_FUNCTIONS` task's state
//! machine is one row of the four-service rule in
//! `core/router/tests/all/ssm_maintenance_window_starts_its_state_machine.rs`
//! (`a_window_role_holding_the_managed_statements_inline_runs_the_whole_flow`), beside the rows
//! for the same policy attached and for an inline grant of the start alone, so the harness the
//! rule needs lives there once.
