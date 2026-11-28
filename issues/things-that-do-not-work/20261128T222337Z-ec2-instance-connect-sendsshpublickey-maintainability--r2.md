Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# The refusal-to-answer and blocked-state-to-answer translations are implemented twice, once per handler

_Filed: 2026-11-28T22:23:37Z_
_Operation: SendSSHPublicKey | Class: maintainability_

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Two decision rules this crate owns are written out twice, once in each of the two handlers, and each copy's own comment states that it is a second copy of the other.

1. Which of the gate's two refusals becomes which answer (an invalid credential -> the modelled `AuthException`; a policy refusal -> the synthetic 403 `AccessDeniedException`). `crate::state::authorization::Refusal` already carries WHICH refusal happened out to the handler, but the mapping from that enum to the answer is re-written in a private `refused()` in each handler file. The two copies are identical apart from the modelled-error enum they name, so a change to the rule (e.g. a third `Refusal` variant, or a different channel for one of them) has to be made twice and can be made in only one place.

2. The translation of `crate::state::ConnectBlocked` into the operation's error variant and the message it carries. The state-to-outcome decision was already hoisted onto `InstanceState::blocks_connect` (a previous maintainability fix did the same for the instance-resolution fallback rule, now `InstanceLookup::resolve`), but the second half of that rule — which variant each outcome becomes and the two sentences it carries — is still duplicated verbatim in both handlers.

The fix is the same shape as the already-accepted `InstanceLookup::resolve` consolidation: give the crate one place that states each rule (for example a helper parameterised by the per-operation variant constructor), and have both handlers call it. Every response byte and every existing test stays unchanged — both copies produce identical codes, statuses and message text today.

## Evidence

Copy 1 of the refusal rule — services/.../src/ops/send_ssh_public_key.rs:197-216:
```
/// This operation's answer for a push IAM withheld, so the two steps of the gate word the
/// same refusal the same way.
fn refused(refusal: crate::state::authorization::Refusal) -> SendSSHPublicKeyError {
    match refusal {
        crate::state::authorization::Refusal::InvalidCredential(message) => {
            SendSSHPublicKeyErrorModeled::AuthException(AuthException { message: Some(message) }).into()
        }
        crate::state::authorization::Refusal::NotAuthorized(message) => {
            crate::scaffolded::Scaffolded::access_denied(message)
        }
    }
}
```
Copy 2, which names itself a copy — services/.../src/ops/send_serial_console_ssh_public_key.rs:211-230:
```
/// This operation's answer for a push IAM withheld, so the two steps of the gate word the
/// same refusal the same way. Same rule, and the same two answers, as `SendSSHPublicKey`.
fn refused(refusal: crate::state::authorization::Refusal) -> SendSerialConsoleSSHPublicKeyError {
```
(the two `match` arms below it are character-for-character the same decision, only the enum name differs).

Copy 1 of the blocked-state translation — send_ssh_public_key.rs:345-373:
```
if let Some(blocked) = instance.state.blocks_connect() {
    return Err(match blocked {
        crate::state::ConnectBlocked::NotYetAvailable => { ... EC2InstanceUnavailableException { message: Some(format!(
            "Instance {} is {} and is currently unavailable. Wait a few minutes and try again.", ...
```
Copy 2 — send_serial_console_ssh_public_key.rs:360-390:
```
// ... and it must be in a state a connection can be made to. Same rule, and the same
// shared mapping, as `SendSSHPublicKey`.
if let Some(blocked) = instance.state.blocks_connect() {
    return Err(match blocked {
        crate::state::ConnectBlocked::NotYetAvailable => { ... message: Some(format!(
            "Instance {} is {} and is currently unavailable. Wait a few minutes and try again.", ...
```
Precedent in this crate that such a rule belongs in one place — services/.../src/state/ec2.rs:46-52: "This is the fallback rule, in one place for both pushes ... so the rule lives here rather than once per handler, the way the state-to-outcome rule lives on [`InstanceState::blocks_connect`]."

Tests that pin the behaviour both copies must keep producing, unchanged by a consolidation:
- tests/all/instance_connect_key_push.rs:288 `the_instance_lifecycle_state_decides_the_outcome_of_both_operations` (runs every lifecycle state against BOTH targets and asserts the status and `__type`).
- tests/all/credential_validity_auth_exception.rs:505 `a_credential_that_is_not_valid_is_refused_as_the_modelled_auth_exception` (rows for both targets).
- tests/all/identity_policy_authorization.rs:877 `each_operation_is_authorized_under_its_own_action` (the `AccessDeniedException` branch for both targets).

## Steps to Reproduce

1. Open services/service-com-amazonaws-ec2instanceconnect-awsec2instanceconnectservice/src/ops/send_ssh_public_key.rs and read `fn refused` (lines 197-216) and the `blocks_connect()` match (lines 345-373).
2. Open src/ops/send_serial_console_ssh_public_key.rs and read `fn refused` (lines 211-230) and the `blocks_connect()` match (lines 360-390).
3. Compare: both pairs are the same two-branch decision and the same two message templates, differing only in the per-operation error enum name; the second copy's own comments say "Same rule, and the same two answers, as `SendSSHPublicKey`" and "Same rule, and the same shared mapping, as `SendSSHPublicKey`".
4. Note that the crate already hoists the sibling rules it shares (`InstanceState::blocks_connect`, `InstanceLookup::resolve` in src/state/ec2.rs:56) into one place, so a change to either duplicated rule has to be applied twice by hand.
