Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0939dae0c0661ee7f25705b95f6593548aea8db9

# The tag-input verdict is mapped to a refusal by hand at six sites in four handlers, although the crate shares every other such verdict through a refusal trait

_Filed: 2026-12-05T04:54:43Z_
_Operation: TagResource | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0939dae0c0661ee7f25705b95f6593548aea8db9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate has one home for each shared verdict about an input and one home for the mapping of that verdict onto the calling operation's own error channel: a single-method refusal trait that each handler implements, so a handler supplies ONLY which variant of its channel the refusal travels in and can never classify or word it differently from its neighbour. That is how the cursor verdict (`CursorRefusal`), the environment-resolution verdict (`EnvironmentRefusal`), the ARN verdicts (`ArnRefusal` / `ArnResourceRefusal`) and the attach-point verdicts (`AttachPointRefusal`) all travel, and three already-fixed maintainability issues in this crate are exactly the removal of the hand-written copies those traits replaced.

The TAG-INPUT verdict is the one left hand-mapped. `crate::state::tag_write_violation` and `crate::state::reserved_tag_key_violation` each answer `Option<String>`, and the branch that turns that `Some(message)` into `Err(<Op>ErrorModeled::InterconnectValidationException(InterconnectValidationException { message }).into())` is written out SIX times, in four handlers: CreateConnection (request-level tags), AcceptConnectionProposal (request-level tags, and the merged set under the store lock), TagResource (request-level tags, and the merged set once the resource is resolved) and UntagResource (the reserved-key check on `tagKeys`). All six copies are byte-identical apart from the enum they name, so the class and the wording a tag fault travels in is restated per site and the copies can drift — which is the same way the three fixed issues above described their copies.

The fix is the one the crate already uses four times over: one single-method refusal trait for the tag-input verdict in `state.rs`, implemented once per handler beside the `CursorRefusal` / `ArnRefusal` / `AttachPointRefusal` impls those same files already carry, with the helpers answering `Result<(), E>` through it. Every response stays byte-for-byte the same — same shape, same code, same message, same HTTP 400 — so every existing test keeps passing.

## Evidence

The convention this crate states for exactly this kind of mapping — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:2638-2647 (`EnvironmentRefusal`):
```
/// The refusal an ENVIRONMENT-RESOLUTION verdict can call for, in the error channel of
/// the operation that asked for it.
///
/// Every operation of this service carries its own modelled error enum, so the rule
/// deciding WHICH refusal an `environmentId` (or `GetEnvironment$id`) that resolves to
/// nothing calls for and what it says lives once — in
/// [`environment_in_region_or_refuse`] — and an operation whose SUBJECT is an Environment
/// supplies only this: which variant of its own channel that refusal travels in. A
/// handler therefore cannot classify or word this refusal differently from its
/// neighbour.
```
and the same sentence again for the cursor verdict at state.rs:2363-2370 (`CursorRefusal`), for the ARN verdict at state.rs:1530-1538 (`ArnRefusal`) and for the attach-point verdicts at src/state/direct_connect.rs:196-205 (`AttachPointRefusal`).

The six hand-written copies of the tag-input mapping:

1. src/ops/create_connection.rs:208-217
```
    if let Some(message) = input
        .tags
        .as_ref()
        .and_then(|tags| crate::state::tag_write_violation(None, tags))
    {
        return Err(CreateConnectionErrorModeled::InterconnectValidationException(
            InterconnectValidationException { message },
        )
        .into());
    }
```

2. src/ops/accept_connection_proposal.rs:207-218
```
    if let Some(message) = input
        .tags
        .as_ref()
        .and_then(|tags| crate::state::tag_write_violation(None, tags))
    {
        return Err(
            AcceptConnectionProposalErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into(),
        );
    }
```

3. src/ops/accept_connection_proposal.rs:352-363 (the merged set)
```
    if let Some(message) = input
        .tags
        .as_ref()
        .and_then(|tags| crate::state::tag_write_violation(connection.tags.as_ref(), tags))
    {
        return Err(
            AcceptConnectionProposalErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into(),
        );
    }
```

4. src/ops/tag_resource.rs:217-222
```
        if let Some(message) = crate::state::tag_write_violation(None, &input.tags) {
            return Err(TagResourceErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into());
        }
```

5. src/ops/tag_resource.rs:251-258 (the merged set)
```
        if let Some(message) =
            crate::state::tag_write_violation(stored.connection.tags.as_ref(), &input.tags)
        {
            return Err(TagResourceErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into());
        }
```

6. src/ops/untag_resource.rs:215-222 (the sibling reserved-key half of the same rule)
```
        if let Some(message) =
            crate::state::reserved_tag_key_violation(input.tag_keys.iter().map(String::as_str))
        {
            return Err(UntagResourceErrorModeled::InterconnectValidationException(
                InterconnectValidationException { message },
            )
            .into());
        }
```

That the verdict itself is already shared (so only its MAPPING is duplicated) — state.rs:1713-1726 (`tag_write_violation`): "Both of this service's tag writers (tag-on-create and the tagging operation) judge their input here, so one rule decides what a stored tag set can be however it was reached" and state.rs:1635-1642 (`reserved_tag_key_violation`): "Every tagging path judges its keys here — tag-on-create, the tagging operation and the untagging one — so the reservation holds however a key reached the request".

For contrast, the same four handlers already route their OTHER verdicts through the shared traits: src/ops/create_connection.rs:124-157 (`impl AttachPointRefusal` + `impl EnvironmentRefusal`), src/ops/accept_connection_proposal.rs:116-139, src/ops/tag_resource.rs:109-125 and src/ops/untag_resource.rs:110-126 (`impl ArnRefusal` + `impl ArnResourceRefusal`) — so each of the six sites above sits in a file that already carries the idiom it does not use.

Test coverage a fix must leave unchanged (all of it asserts the code and the message, neither of which changes):
* tests/all/reserved_tag_keys.rs:22, :37-38 — `const VALIDATION_ERROR: &str = "InterconnectValidationException";`, the reserved-key refusal across every tagging path;
* tests/all/tag_merge_is_shared.rs:484-485 and :547-548 — the merged-bound refusal asserted for TagResource and for AcceptConnectionProposal;
* tests/all/tag_set_has_one_representation.rs:540-541 — the tag-length/representation refusals;
* tests/all/request_faults_precede_resource_verdicts.rs:46-47 (`const VALIDATION_CODE: &str = "InterconnectValidationException";`) — tag faults, per operation, refused ahead of every resource verdict;
* tests/all/resource_tags.rs:376 and tests/all/tag_resource.rs:437 — which code each tagging fault carries.

## Steps to Reproduce

1. Read services/service-com-amazonaws-interconnect-interconnect/src/state.rs:2638-2647, :2363-2370, :1530-1538 and src/state/direct_connect.rs:196-205: four refusal traits, each stating that the rule deciding WHICH refusal a shared verdict calls for 'lives once' and that a handler 'supplies only this: which variant of its own channel that refusal travels in'.
2. Read src/ops/create_connection.rs:208-217, src/ops/accept_connection_proposal.rs:207-218 and :352-363, src/ops/tag_resource.rs:217-222 and :251-258, src/ops/untag_resource.rs:215-222: six copies of the same branch turning the tag-input verdict's `Some(message)` into `InterconnectValidationException { message }`, differing only in the enum they name.
3. Note that the verdict they map is already shared (state.rs:1713-1726 'Both of this service's tag writers … judge their input here'; state.rs:1635-1642 'Every tagging path judges its keys here'), so what is duplicated is only the mapping the crate elsewhere puts behind a trait.
4. Note that each of those four handler files already implements one or more of those traits (create_connection.rs:124-157, accept_connection_proposal.rs:116-139, tag_resource.rs:109-125, untag_resource.rs:110-126), so the idiom is present in the very files that bypass it for this verdict.
5. Confirm the fix is response-preserving: every site builds the identical shape, code and message, and the tests listed above (reserved_tag_keys.rs:37-38, tag_merge_is_shared.rs:484-485/:547-548, tag_set_has_one_representation.rs:540-541, request_faults_precede_resource_verdicts.rs:46-47) assert exactly those, so routing the verdict through one trait changes no byte on the wire.
