Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 4c9afe7601947bacc9237cc2d62bf24f108e7ff6

# state.rs and the missing-resource suite document a per-kind status override (`MissingResource::status_override`) that does not exist — `MissingResource::status` answers 400 for every kind

_Filed: 2026-12-04T04:36:33Z_
_Operation: StartVirtualMachinesMetadataSync | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `4c9afe7601947bacc9237cc2d62bf24f108e7ff6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` documents the HTTP status of a missing-resource refusal twice, and both places describe a rule the code does not implement.

1. The doc of `MAPPINGS_NOT_CONFIGURED_STATUS` (the status `StartVirtualMachinesMetadataSync`'s handler answers its precondition refusal with) justifies overriding the modelled 403 by pointing at `[`MissingResource::status_override`]` and says that method overrides "for a missing hypervisor" — i.e. per kind. There is no such method: `grep -n status_override` over the whole crate returns exactly one hit, that doc link. `MissingResource` exposes `status(self) -> u16`, whose body is the literal `400` for every variant, with no kind dispatch at all. So the doc link is dangling (rustdoc reports a broken intra-doc link for it) and the sentence describes a kind-specific override that was flattened away.

2. The suite that is supposed to hold every handler to that one answer restates the same non-existent branch in its own module doc: "answered at the status this service overrides with where it states one and at the status the error shape declares otherwise" — i.e. some kinds are claimed to fall through to `ResourceNotFoundException`'s modelled 404. The very same file then states the opposite 80 lines later: 404 is "the status no refusal of this suite carries", and its only expected-refusal constructor hardcodes `status: 400`.

The consequence for a maintainer is concrete: a reader who trusts either sentence will look for (or add) a per-kind status decision on `MissingResource`, and a reader following the doc link gets nowhere. The two sentences are the stale half — `status()` answers 400 for all four kinds, and that is what the suite pins — so they should name `MissingResource::status` and state the one answer it gives.

## Evidence

The doc that names a method the crate does not have — `services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/src/state.rs:448-455`:
```
/// The status this service answers the [`MAPPINGS_NOT_CONFIGURED`] refusal with.
///
/// NOT the status `AccessDeniedException`'s `@httpError` declares (403): AWS is recorded
/// answering this precondition refusal 400, so the handler overrides the modelled status
/// exactly as [`MissingResource::status_override`] does for a missing hypervisor — and the
/// choice is stated here, beside this service's other refusal statuses, rather than in the
/// handler.
pub const MAPPINGS_NOT_CONFIGURED_STATUS: u16 = 400;
```
`grep -n "status_override" services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/` returns exactly one line — `src/state.rs:452`, the doc link above — so no such item exists.

The method that really exists, with no per-kind branch — `src/state.rs:3503-3511`:
```
    /// The status this service answers the refusal with, which is NOT the one
    /// `ResourceNotFoundException`'s `@httpError` declares (404).
    ///
    /// Every kind of resource this service names is answered 400: that is the status AWS
    /// is recorded giving these refusals, and it is one answer for the condition rather
    /// than one per operation.
    pub fn status(self) -> u16 {
        400
    }
```
and the one place it is consumed — `src/state.rs:3524-3535` (`MissingResource::refusal`), which passes `self.status()` to `Scaffolded::modeled_with_status` for all of `Hypervisor`, `PropertyMappings`, `Gateway`, `VirtualMachine` (`src/state.rs:3455-3478`).

The suite that restates the non-existent branch — `tests/all/missing_resource_refusal_has_one_constructor.rs:3-7`:
```
//! End-to-end tests for ONE rule: this service's missing-resource refusal is built in ONE
//! place for every operation that can reach it — the modelled `ResourceNotFoundException`
//! carrying the `ErrorCode` and the sentence the KIND of missing resource states, answered
//! at the status this service overrides with where it states one and at the status the
//! error shape declares otherwise.
```
and the same file contradicting it — `tests/all/missing_resource_refusal_has_one_constructor.rs:73-89`:
```
/// The refusal for a kind of resource this service names: the modelled shape at the status
/// this service answers these refusals with, the `ErrorCode` naming the kind, and that
/// kind's fixed sentence.
fn named_kind(error_code: &str, message: &str) -> Refusal {
    Refusal {
        status: 400,
...
/// The status `ResourceNotFoundException`'s own `@httpError` declares
/// (`smithy_query(query="operation",operation="GetVirtualMachine")` lists the shape as
/// `httpError: 404`), which this service overrides with 400 for every kind of resource it
/// names — asserted here as the status no refusal of this suite carries.
const MODELLED_NOT_FOUND_STATUS: u16 = 404;
```

Test coverage of the behaviour (all 400, no 404): `tests/all/missing_resource_refusal_has_one_constructor.rs` and `tests/all/missing_resource_refusal_is_one_answer.rs`.

## Steps to Reproduce

1. Run `grep -rn "status_override" services/service-com-amazonaws-backupgateway-backuponpremises-v20210101/` — exactly one hit, `src/state.rs:452`, inside a doc comment as an intra-doc link `[`MissingResource::status_override`]`.
2. Open `src/state.rs:3503-3511`: the only status accessor on `MissingResource` is `status(self) -> u16 { 400 }` — no `status_override`, and no per-kind branch, so the sentence at :452 ("exactly as `MissingResource::status_override` does for a missing hypervisor") describes neither an existing item nor an existing rule.
3. Open `src/state.rs:3524-3535`: `MissingResource::refusal` feeds `self.status()` to `Scaffolded::modeled_with_status`, so all four variants at `src/state.rs:3455-3478` are answered 400.
4. Open `tests/all/missing_resource_refusal_has_one_constructor.rs:3-7`: the suite doc claims some refusals are "answered ... at the status the error shape declares otherwise" (404).
5. Open the same file at `:73-89`: the only expected-refusal constructor hardcodes `status: 400`, and `MODELLED_NOT_FOUND_STATUS = 404` is documented as "the status no refusal of this suite carries" — the opposite of the module doc four lines of code earlier.
6. Conclude the two doc sentences are stale: they should name `MissingResource::status` and state the single 400 it answers for every kind, so a maintainer is not sent looking for a per-kind override that no code implements.
