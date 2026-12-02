Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 816da1061790e9014a4e776652f27c857b23e45c

# StartConfigurationChecks judges the application it names before the ConfigurationCheckIds list it carries, the opposite order of every sibling handler in the crate

_Filed: 2026-12-02T16:30:01Z_
_Operation: StartConfigurationChecks | Class: error-response_

> _Note: this issue was identified against the code base at commit `816da1061790e9014a4e776652f27c857b23e45c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartConfigurationChecks` is the only handler in this crate that resolves the resource a request NAMES before validating what the request CARRIES.

Its handler body runs, in order:

1. resolve `ApplicationId` -> `ResourceNotFoundException` (404)
2. `registered_successfully()` -> `ConflictException` (409)
3. `application_control_available(..)` -> `ConflictException` (409)
4. `configuration_checks_within_bounds(..)` -> `ValidationException` (400)
5. `values_within_catalogue("ConfigurationCheckIds", ..)` -> `ValidationException` (400)

Every other handler of this crate does the reverse, and two of them state that as a crate-wide rule in a comment. The consequence is observable, because step 4 is the ONLY check on the size of `ConfigurationCheckIds`: `ConfigurationCheckTypeList` carries no `@length` in the model, so the boundary validator cannot refuse an over-long list and the handler's own 100-entry ceiling is the only thing that does. A request carrying 101 entries (all of them legal `ConfigurationCheckType` values, so the boundary walk passes it through) is therefore answered:

- 404 `ResourceNotFoundException` when the `ApplicationId` names no registered application, instead of the 400 `ValidationException` the crate's own constant documents for that list;
- 409 `ConflictException` when the application's registration has not completed or a change is in flight, instead of that same 400.

So the one input-shape refusal this operation owns is reachable only for a request that already happens to name a healthy, idle, registered application. A caller fixing its request is told to fix the application id, or to wait, rather than to shorten the list it sent.

The fix is to move steps 4 and 5 ahead of step 1, which is where the four filtered listings of this same crate already put the structurally identical `validate_filters`/`filters_within_bounds` call.

## Evidence

The handler's order, `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/start_configuration_checks.rs`:

    165    let Some(application) = state
    166        .region(&region)
    167        .applications
    168        .get(&input.application_id)
    169        .cloned()
    170    else {
    171        return Err(
    172            StartConfigurationChecksErrorModeled::ResourceNotFoundException(
    ...
    188    if !application.registered_successfully() {
    189        return Err(StartConfigurationChecksErrorModeled::ConflictException(
    ...
    199    crate::state::application_control_available(
    ...
    205    // How many checks one request may name, re-stated in this crate before the
    206    // checks are resolved or any record is filed, so the work this request causes is
    207    // bounded by a check here rather than by the request body's size.
    208    crate::state::configuration_checks_within_bounds(input.configuration_check_ids.as_deref())
    209        .map_err(StartConfigurationChecksErrorModeled::ValidationException)?;
    ...
    217    crate::state::values_within_catalogue(
    218        "ConfigurationCheckIds",
    219        CONFIGURATION_CHECK_TYPE_VALUES,
    220        input.configuration_check_ids.as_deref().unwrap_or_default(),
    221    )
    222    .map_err(StartConfigurationChecksErrorModeled::ValidationException)?;

The crate-wide rule it breaks, stated in a comment at `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/tag_resource.rs:157-159`:

    // (`crate::state::tags_within_modelled_form` says why). Stated FIRST, like every
    // other constraint on what the request carries: a request the service will not
    // read is refused for what it holds rather than for the resource it names.

and repeated verbatim at `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/untag_resource.rs:160-163`:

    // (`crate::state::named_tag_keys_within_modelled_form` says why). Stated FIRST,
    // like every other constraint on what the request carries: a request the service
    // will not read is refused for what it holds rather than for the resource it
    // names.

The siblings that follow it, with the resource refusal AFTER the request-shape refusal:

- `src/ops/stop_application.rs:268-273` (`value_within_catalogue("StopConnectedEntity", ..)`) precedes the application lookup at `:276-288` (404).
- `src/ops/update_application_settings.rs:167-201` (`MISSING_SETTINGS_MESSAGE`, `value_within_catalogue("BackintMode", ..)`, `credential_types_within_catalogue(..)`) precede the application lookup at `:203-217` (404).
- `src/ops/list_operations.rs:171-176` (`validate_filters(..)`, which calls the same kind of re-stated list bound) precedes the application-existence refusal at `:187-192`.
- `src/ops/list_configuration_check_operations.rs:192-197` (`validate_filters(..)`) precedes the application-existence refusal at `:203-212` (404).
- `src/ops/list_operation_events.rs:184-189` (`validate_filters(..)`) precedes the operation lookup at `:191-200`.
- `src/ops/register_application.rs:212-267` (every catalogue, conditional-requirement, `components_within_bounds` and tag-form check) precede the duplicate-id `ConflictException` at `:271-282` and the quota `ValidationException` at `:289-295`.

That the 100-entry bound is reachable at all — i.e. that this ordering is observable and not dead code — is proven by the model: `smithy_query(query="shape", shape="ConfigurationCheckTypeList")` returns

    {"shape_id": "com.amazonaws.ssmsap#ConfigurationCheckTypeList", "type": "list",
     "member": {"target": "ConfigurationCheckType", "type": "enum"}}

with no `length` trait, while `services/service-com-amazonaws-ssmsap-ssmsap/src/state/configuration_checks.rs:1021` and `:1029-1040` hold the only bound there is:

    1021 pub const MAX_CONFIGURATION_CHECKS_PER_REQUEST: usize = 100;
    ...
    1029 pub fn configuration_checks_within_bounds(
    1030     requested: Option<&[String]>,
    1031 ) -> Result<(), ValidationException> {
    1032     let named = requested.unwrap_or(&[]);
    1033     if named.len() > MAX_CONFIGURATION_CHECKS_PER_REQUEST {
    1034         return Err(validation(format!(
    1035             "ConfigurationCheckIds holds at most {MAX_CONFIGURATION_CHECKS_PER_REQUEST} entries, but {} were given",

and whose constant doc states the channel it is meant to be reported on (`:1019-1020`): "It is reported with `ValidationException`, which `StartConfigurationChecks` models."

Test coverage: `tests/all/list_element_validation_messages.rs:198-227` drives `/start-configuration-checks` with lists of 0..3 known checks and asserts they are NOT refused, and `:231-246` asserts a malformed `ApplicationId` is refused by the BOUNDARY walk — so no existing test pins the handler-level order of steps 1 and 4. `tests/all/application_control_conflict.rs:77` and `tests/all/registration_outcome.rs:527,555` exercise the 409/404 paths with well-formed lists only.

## Steps to Reproduce

1. Start the emulator with the ssm-sap service mounted; register no application at all.
2. POST /start-configuration-checks with body {"ApplicationId": "no-such-app", "ConfigurationCheckIds": ["SAP_CHECK_01", ... 101 entries total, every one a legal ConfigurationCheckType]}. The list passes the boundary walk because ConfigurationCheckTypeList declares no @length.
3. Observe 404 ResourceNotFoundException (application_not_found_message), not the 400 ValidationException "ConfigurationCheckIds holds at most 100 entries, but 101 were given" that state/configuration_checks.rs:1019-1035 documents for that list.
4. Now register an application and, while its registration is still in flight (or after it FAILED), repeat the same 101-entry request against it: observe 409 ConflictException instead of the same 400.
5. Compare with the sibling that holds the structurally identical re-stated list bound: POST /list-operations with {"ApplicationId": "no-such-app", "Filters": [11 filters]} — validate_filters runs first (list_operations.rs:171-176) and the request is refused 400 for what it carries, before the application-existence refusal at :187.
