Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 8cf6cd0331615f449dff08065aaaf9bfbc40d066

# CreateConfigurationSet decides the refusal layer at its own call site, the one handler that bypasses refusal_wording::unusable_parameters

_Filed: 2026-12-04T06:41:51Z_
_Operation: CreateConfigurationSet | Class: maintainability_

> _Note: this issue was identified against the code base at commit `8cf6cd0331615f449dff08065aaaf9bfbc40d066`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`refusal_wording` is this crate's single home of the bad-request sentences, and its module header states that WHICH of the two sentences a refused request gets (the request-binding layer's `missing_request_parameters` or this service's own validation layer's `invalid_parameters`) is decided in ONE place — `unusable_parameters` — "rather than per handler". Seven of the eight handlers obey that: they record `Unusable` findings and hand them to `refusal_wording::unusable_parameters` (or to `unusable_required_labels`, which is that same function for the label-only operations). `CreateConfigurationSet` is the exception: it skips the finding/layer machinery entirely and formats the validation-layer sentence itself by calling `refusal_wording::invalid_parameters` directly, so the layer decision for this operation's only own-validation parameter is hard-coded at the call site instead of being derived from a finding. The two copies of that decision can drift: a change to how `unusable_parameters` splits the layers (or to the sentence a given finding earns) would be picked up by every handler except this one, which would keep answering the sentence it spells out itself. There is no behavioural difference today — the single finding this handler can record would classify as `Unusable::Unreadable`, which `unusable_parameters` words with the very same `invalid_parameters(["ConfigurationSetName"])` call — so routing it through the shared decision leaves every response byte-for-byte identical and every existing test unchanged.

## Evidence

The rule, stated in the module that owns both sentences — services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/types/refusal_wording.rs:22-26:
```
//! [`unusable_parameters`] is which of the two a request gets, so the layer split is decided
//! in one place rather than per handler. It is handed a finding ([`Unusable`]) for EVERY
//! parameter the request could not be served on before it words anything, because a sentence
//! names every parameter the request failed on, not merely the first one a handler looked at
```

The handler that decides it itself — services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/create_configuration_set.rs:165-174:
```
        let name = input
            .configuration_set_name
            .filter(|name| super::types::member_form::is_word_characters_with_delimiters(name))
            .ok_or_else(|| {
                CreateConfigurationSetErrorModeled::BadRequestException(BadRequestException {
                    message: Some(super::types::refusal_wording::invalid_parameters(&[
                        "ConfigurationSetName",
                    ])),
                })
            })?;
```
(`invalid_parameters` is the validation-layer sentence itself — refusal_wording.rs:68-77 — not the layer decision.)

Every other handler goes through the one decision instead:
- create_configuration_set_event_destination.rs:192 `let message = super::types::refusal_wording::unusable_parameters(&unusable)`
- send_voice_message.rs:250 `let message = super::types::refusal_wording::unusable_parameters(&unusable)`
- list_configuration_sets.rs:244 `if let Some(refusal) = refusal_wording::unusable_parameters(&unusable) {`
- delete_configuration_set.rs:139, get_configuration_set_event_destinations.rs:147, delete_configuration_set_event_destination.rs:142, update_configuration_set_event_destination.rs:146 all call `refusal_wording::unusable_required_labels(...)`, which refusal_wording.rs:248-257 documents as "[`unusable_parameters`] stated for the operations whose only own-validation parameters are their labels" and implements by building findings and calling `unusable_parameters(&findings)`.

The responses the fix must leave unchanged are pinned by: tests/all/configuration_set_names.rs:164-185 ("RULE: a name carrying anything the shape does not admit is refused as invalid input, with the sentence that names the member", asserting `__type` `BadRequestException` and `message` == `INVALID_CONFIGURATION_SET_NAME`), tests/all/configuration_set_lifecycle.rs:261 ("RULE: a create that names no configuration set is refused as invalid input"), and tests/all/parameter_refusal_wording.rs:737 (the same member, for every error this service's model declares). The shared decision itself is pinned by refusal_wording.rs:341-412 and :422-503.

## Steps to Reproduce

1. Open services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops/types/refusal_wording.rs and read lines 22-26: the layer split is stated to be decided in one place, `unusable_parameters`, rather than per handler.
2. grep the crate for the call sites: `rg 'unusable_parameters|unusable_required_labels|invalid_parameters' services/service-com-amazonaws-pinpointsmsvoice-pinpointsmsvoice/src/ops` — seven handlers reach `unusable_parameters`/`unusable_required_labels`; create_configuration_set.rs:170 is the only handler that calls `invalid_parameters` directly.
3. Read create_configuration_set.rs:165-174: the handler formats the validation-layer sentence itself instead of recording a `refusal_wording::Unusable` finding and letting `unusable_parameters` word it.
4. Confirm the behaviour is identical today: a single `Unusable::Unreadable` finding makes `unusable_parameters` emit `invalid_parameters(["ConfigurationSetName"])` (refusal_wording.rs:165-179), the same string the handler builds — so the refusal body asserted in tests/all/configuration_set_names.rs:180-184 does not change when the call site is routed through the shared decision.
