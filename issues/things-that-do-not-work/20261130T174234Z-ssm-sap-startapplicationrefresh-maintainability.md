Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 3069db1ace9a7ba94176c46f35543ce5e701e748

# Hoist the "registration completed successfully" precondition into one decision site beside the crate's other shared gates

_Filed: 2026-11-30T17:42:34Z_
_Operation: StartApplicationRefresh | Class: maintainability_

> _Note: this issue was identified against the code base at commit `3069db1ace9a7ba94176c46f35543ce5e701e748`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states one convention for a precondition shared by several handlers: the condition is DECIDED in `state.rs` and each handler only lifts the refusal into its own modelled error variant. `application_status_move_available`, `application_control_available`, `listed_applications` and `validate_filters` all follow it, and each says so in its own docs.

The STRONGER precondition — "the registration of this application completed successfully" — does not. Only its message has a single construction site (`not_registered_successfully`); the branch that decides it is written out three times, once per handler. Because the branch itself is copied rather than called, the copies have already drifted in where they sit relative to the in-flight gate: `StartApplicationRefresh` and `StartConfigurationChecks` ask it BEFORE `application_control_available`, while `UpdateApplicationSettings` asks it AFTER, so the three calls answer an application whose registration is still in flight with different ConflictException messages.

The fix is the shape the crate already uses for the sibling rule: a `registration_complete(&StoredApplication) -> Result<(), ConflictException>` in `state.rs`, called at exactly the position each handler calls the branch today. Every response and every existing test stays byte-identical.

## Evidence

The convention, stated on the sibling gate — `services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:4061-4076`:

  4061: /// The ONE place that condition is decided, so every call that moves the application's own
  4062: /// `Status` refuses it with the same code and the same sentence,
  ...
  4069: pub fn application_status_move_available(
  4070:     application: &StoredApplication,
  4071: ) -> Result<(), ValidationException> {
  4072:     if application.registration_failed() {
  4073:         return Err(validation(failed_registration_message(&application.id)));
  4074:     }
  4075:     Ok(())
  4076: }

For the stronger precondition only the MESSAGE is centralised — `services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:4026-4033`:

  4026: /// The ONE construction site for that refusal, so every call that has this precondition
  4027: /// reports the same code and the same sentence ([`NOT_REGISTERED_SUCCESSFULLY_MESSAGE`]),
  ...
  4031: pub fn not_registered_successfully() -> ConflictException {
  4032:     conflict(NOT_REGISTERED_SUCCESSFULLY_MESSAGE)
  4033: }

while the DECISION is copied three times:

`services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_application_refresh.rs:198-203`
  198:        if !application.registered_successfully() {
  199:            return Err(StartApplicationRefreshErrorModeled::ConflictException(
  200:                crate::state::not_registered_successfully(),
  201:            )
  202:            .into());
  203:        }

`services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_configuration_checks.rs:188-193`
  188:        if !application.registered_successfully() {
  189:            return Err(StartConfigurationChecksErrorModeled::ConflictException(
  190:                crate::state::not_registered_successfully(),
  191:            )
  192:            .into());
  193:        }

`services/service-com-amazonaws-ssmsap-ssmsap/src/ops/update_application_settings.rs:235-240`
  235:        if !application.registered_successfully() {
  236:            return Err(UpdateApplicationSettingsErrorModeled::ConflictException(
  237:                crate::state::not_registered_successfully(),
  238:            )
  239:            .into());
  240:        }

The copies have already diverged in placement, each with its own rationale: `start_application_refresh.rs:195-197` ("Asked of the application's own registration outcome and BEFORE the in-flight gate, so concurrent callers are all refused the same way whatever order they arrive in."), `start_configuration_checks.rs:186-187` ("Asked ... BEFORE the in-flight gate, so the answer does not depend on what else is happening to the application.") versus `update_application_settings.rs:229-234` ("Asked AFTER the in-flight gate, because a registration still UNDER WAY is itself the change the clock owes this application").

Existing tests that pin the refusal and would stay unchanged: `tests/all/settings_update_precondition.rs:62`, `tests/all/registration_outcome.rs:94`, `tests/all/configuration_checks_in_flight.rs:52` and `tests/all/application_control_conflict.rs:157`, each asserting the fixed text "The specified application has not been registered successfully".

## Steps to Reproduce

1. Open `services/service-com-amazonaws-ssmsap-ssmsap/src/state.rs:4048-4076` and read the stated convention on `application_status_move_available`: the condition is decided in one place and each handler lifts the refusal.
2. Grep the crate for the stronger precondition: `rg -n 'registered_successfully\(\)' services/service-com-amazonaws-ssmsap-ssmsap/src/ops/` — three handlers each carry their own copy of the branch (start_application_refresh.rs:198, start_configuration_checks.rs:188, update_application_settings.rs:235).
3. Compare the comments above each copy: two state the check must come BEFORE `application_control_available`, the third states it must come AFTER — the copies already disagree about the rule they share.
4. Run the suite (`cargo test -p service-com-amazonaws-ssmsap-ssmsap`): settings_update_precondition, registration_outcome, configuration_checks_in_flight and application_control_conflict all pass today and must keep passing byte-for-byte after the branch is hoisted into one `state.rs` helper called at the same position in each handler.
