Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: fae0c67b8c06c9c1125c673b7170a03b52d5355f

# UpdateApplicationSettings re-checks the BackintMode it stores against the model's catalogue but not the CredentialType it stores

_Filed: 2026-11-30T20:40:10Z_
_Operation: UpdateApplicationSettings | Class: validation_

> _Note: this issue was identified against the code base at commit `fae0c67b8c06c9c1125c673b7170a03b52d5355f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate's stated convention is that a handler never persists a value outside the catalogue the API defines for it, and that the re-check is made through the one helper `crate::state::value_within_catalogue`. `UpdateApplicationSettings` applies that convention to ONE of the two enum members it stores and skips it for the other, inside the same handler.

`Backint.BackintMode` is re-checked against `BACKINT_MODE_VALUES` before anything is written, with a comment that states the rule explicitly. The `CredentialType` carried by every `CredentialsToAddOrUpdate` entry is also STORED by this call — `credentials_after` computes the credential list, `file_pending` files it as `PendingSettings.credentials`, and `StoredApplication::settle` writes it into the record (`self.credentials = settings.credentials;`) — yet it is never passed through `value_within_catalogue` against `CREDENTIAL_TYPE_VALUES`. The stored value then reaches responses: `Database$Credentials` is projected straight from it (`StoredApplication::database_view`), the operation record's `Properties` name it (`named_credentials`), and the credential-identity rule compares on it (`same_credential`).

The same handler therefore enforces the convention for the mode it stores and not for the credential type it stores. (`RegisterApplication` has the identical shape: it re-checks `ApplicationType` and stores `Credentials[].CredentialType` unchecked — but that operation already carries an open validation issue, so this is filed against the handler where both halves sit side by side.) As the crate's own comment says, the boundary validator normally refuses an off-catalogue enum first, so the convention is defence in depth and this gap has no behavioural impact today — which is why it is LOW; the defect is that one of the two members this handler persists is left outside the rule the handler states for the other.

## Evidence

The convention applied to the mode this call stores, `services/service-com-amazonaws-ssmsap-ssmsap/src/ops/update_application_settings.rs:174-186`:
```rust
        if let Some(backint) = input.backint.as_ref() {
            // `BackintMode` is an enum in the model, so the boundary validator has
            // already refused a value outside it; this re-states the refusal against the
            // model's own catalogue (`BACKINT_MODE_VALUES`) so the handler never stores a
            // mode the API does not define. Worded in the ONE place this service refuses
            // a value outside a catalogue.
            crate::state::value_within_catalogue(
                "BackintMode",
                BACKINT_MODE_VALUES,
                &backint.backint_mode,
            )
            .map_err(UpdateApplicationSettingsErrorModeled::ValidationException)?;
        }
```

The same handler storing the other enum member with no such check, `src/ops/update_application_settings.rs:245-247`:
```rust
        let credentials = application
            .credentials_after(credentials_to_add_or_update, credentials_to_remove)
            .map_err(UpdateApplicationSettingsErrorModeled::ValidationException)?;
```
and `src/ops/update_application_settings.rs:330-337`, which files exactly that list:
```rust
        application.file_pending(
            now,
            crate::state::PendingChange::Settings(crate::state::PendingSettings {
                credentials,
```
which is written into the record at `src/state.rs:912-913`:
```rust
            PendingChange::Settings(settings) => {
                self.credentials = settings.credentials;
```

The catalogue that is never consulted exists in the crate, `src/ops/types/shared_types.rs:161`:
```rust
pub const CREDENTIAL_TYPE_VALUES: &[&str] = &["ADMIN"];
```
and the one helper the convention names, `src/state.rs:3429-3431`:
```rust
/// `Ok(())` when `value` is one of `catalogue`. This is the ONE place this service
/// refuses a value outside a catalogue, so every member checked this way is refused with
/// the same sentence
```

The sibling handlers that do apply it to what they store: `src/ops/register_application.rs:212-217` (`ApplicationType`, while `src/ops/register_application.rs:392-395` stores `Credentials[].CredentialType` unchecked) and `src/ops/stop_application.rs:268-273` (`StopConnectedEntity`).

Test coverage: `tests/all/update_application_settings.rs:708` exercises the off-catalogue mode refusal (`"Backint": {"BackintMode": "NotAMode", "EnsureNoBackupInProcess": true}`), and `tests/all/update_application_settings.rs:52-60` hard-codes the single modelled credential type (`"CredentialType": ADMIN`) — no row sends an off-catalogue `CredentialType`, so nothing pins the current absence of the check.

## Steps to Reproduce

1. Read src/ops/update_application_settings.rs:174-186 — the handler re-states the enum catalogue for `Backint.BackintMode` before writing anything, with a comment saying the handler must never store a value the API does not define.
2. Read src/ops/update_application_settings.rs:245-247 and :330-337 — the handler computes and files `CredentialsToAddOrUpdate` (each entry carrying a `CredentialType`) with no call to `crate::state::value_within_catalogue` against `CREDENTIAL_TYPE_VALUES` (src/ops/types/shared_types.rs:161).
3. Read src/state.rs:912-913 — the filed list is written verbatim into `StoredApplication::credentials`, which src/state.rs:1455-1476 (`database_view`) projects into `Database$Credentials` and src/state.rs:3330-3336 (`named_credentials`) writes into the operation record's `Properties`.
4. Compare with src/ops/register_application.rs:212-217 and src/ops/stop_application.rs:268-273: both re-check the enum member they store, so this handler is the only place where one stored enum member is inside the rule and another is outside it.
