Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: efad759bb5040dbc9a13f661d2266ea45eb1507c

# Two constants claim every 4xx refusal of this service carries one error code, which the crate's own refusal table and its own test disprove

_Filed: 2026-11-29T23:14:13Z_
_Operation: BatchGetMetrics | Class: maintainability_

> _Note: this issue was identified against the code base at commit `efad759bb5040dbc9a13f661d2266ea45eb1507c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states the same rule twice — once beside the envelope's `VALIDATION_EXCEPTION` and once beside the `BatchGetMetrics` handler's `INVALID_RESOURCE_ARN_CODE` — that `ValidationException` is "the same code every other 4xx refusal of this restJson1 service carries, so a client keeps branching on one code".

That rule is false in this crate's own code, and the contradiction is 10 lines away from one of the two copies: the envelope's deserialization refusal is a 400 that carries `SerializationException`, and the authorization refusal is a 403 that carries `AccessDeniedException`. The crate's own unit test is named `every_envelope_refusal_has_its_own_status_and_code` and pins exactly that: two different codes at status 400.

The defect is the duplicated, incorrect rule statement, not a response. It is actively misleading for the next maintainer: a reader who takes either comment at face value would conclude that the 400 `SerializationException` arm of `Refusal::code()` is a bug and "correct" it to `ValidationException`, which would change the wire of every unreadable-member refusal this service answers (the behaviour the deserialization suite in `tests/all/envelope_and_per_item_reporting.rs` and `tests/all/body_member_order.rs` pins). Because the claim is written in two places, a correction applied in one file still leaves the other asserting it.

The fix is to state in both places what the code does — `ValidationException` is the code of this service's constraint-style 4xx refusals, while a value the codec never read carries `SerializationException` and a caller IAM refuses carries `AccessDeniedException` — leaving every status, code, body member, sentence and existing assertion exactly as they are.

## Evidence

Copy 1 of the claim — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs:107-110`:
```
/// The error code the refusal of a request that names no resource carries: the same code
/// every other 4xx refusal of this restJson1 service carries, so a client keeps branching
/// on one code.
pub const VALIDATION_EXCEPTION: &str = "ValidationException";
```

Copy 2 of the same claim, in the handler of this operation — `src/ops/batch_get_metrics.rs:147-150`:
```
/// The error code a value outside [`SAGEMAKER_RESOURCE_ARN_PATTERN`] is refused under —
/// the same code every other boundary refusal of this restJson1 service carries, so a
/// client keeps branching on one code.
pub const INVALID_RESOURCE_ARN_CODE: &str = "ValidationException";
```

The code immediately above copy 1, which is the counterexample — `src/service/envelope.rs:99-105`:
```
/// The error code a request body this service cannot READ is refused with.
///
/// Not one of this service's modelled shapes: the request never became an input, so no
/// operation ran to answer with an error of its own. It is the code the framework itself
/// names for a JSON body it cannot process (`pre_dispatch.rs`'s catch-all arm), which is
/// the same refusal one unreadable member earns.
pub const SERIALIZATION_EXCEPTION: &str = "SerializationException";
```
and the refusal table that pairs it with a 4xx status — `src/service/envelope.rs:193-207`:
```
    fn status(&self) -> u16 {
        match self {
            Self::Unreadable(_) | Self::InvalidResource => 400,
            Self::UnhandledInternalFailure | Self::NoDetail => 500,
        }
    }
...
    fn code(&self) -> &'static str {
        match self {
            Self::Unreadable(_) => SERIALIZATION_EXCEPTION,
            Self::InvalidResource => VALIDATION_EXCEPTION,
```
so two of this service's 400 refusals carry two different codes.

A second counterexample, a 4xx refusal of this service with a third code — `src/scaffolded.rs:184-188`:
```
pub const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The HTTP status of that refusal: 403 is the status of an authorization failure, as
/// opposed to the 400 of a `ValidationException`, which says the request itself was wrong.
pub const ACCESS_DENIED_STATUS: u16 = 403;
```
reached from this operation's handler at `src/ops/batch_get_metrics.rs:609-613` (`Scaffolded::access_denied`).

The crate's own test that states the opposite rule and pins it — `src/service/envelope.rs:842-867`:
```
    /// RULE: which refusal a member earns is a fact about the MEMBER, and each carries its
    /// own status and error code.
    #[test]
    fn every_envelope_refusal_has_its_own_status_and_code() {
        // (case, the refusal, its status, its code)
        let rows: [(&str, Refusal, u16, &str); 4] = [
            (
                "an unreadable member",
                Refusal::Unreadable("x".to_string()),
                400,
                SERIALIZATION_EXCEPTION,
            ),
            (
                "no trial component",
                Refusal::InvalidResource,
                400,
                VALIDATION_EXCEPTION,
            ),
```

Test coverage a reword must leave untouched (none of these asserts on the comments, all of them pin the two distinct 400 codes): `src/service/envelope.rs:845` `every_envelope_refusal_has_its_own_status_and_code`; `tests/all/envelope_and_per_item_reporting.rs:298` ("RULE: a value whose JSON type its modelled shape cannot be read from never became a …", the `SerializationException` path) and `:154` ("RULE: a call that carries no value for a member its operation needs is refused at the …", the `ValidationException`/`InternalFailure` paths); `tests/all/body_member_order.rs:178`; `tests/all/resource_arn_refusal.rs:214-252` (the `INVALID_RESOURCE_ARN_CODE` path); `tests/all/envelope_refusal_authorization.rs:659,709` (the 403 `AccessDeniedException` path).

This is distinct from the two already-fixed maintainability issues on this crate: `20261129T044245Z-sagemaker-metrics-batchgetmetrics-maintainability` was about the wire-name pairing being derived twice (now routed through `declared_members`/`submitted_value`), and `20261122T000917Z-sagemaker-metrics-batchputmetrics-maintainability` was about a duplicated `VALIDATION_ERROR` paragraph in the put handler's prose.

## Steps to Reproduce

1. Read src/service/envelope.rs:107-110: the doc on VALIDATION_EXCEPTION asserts it is "the same code every other 4xx refusal of this restJson1 service carries, so a client keeps branching on one code".
2. Read src/service/envelope.rs:99-105 and :193-207 directly above it: Refusal::Unreadable is a 400 whose code() is SERIALIZATION_EXCEPTION ("SerializationException"), so a 4xx refusal of this same service carries a different code.
3. Read src/scaffolded.rs:184-188 with src/ops/batch_get_metrics.rs:609-613: the authorization refusal this operation answers is a 403 carrying "AccessDeniedException" — a third code on a 4xx refusal of this service.
4. Run the crate's own unit test src/service/envelope.rs:845 every_envelope_refusal_has_its_own_status_and_code: its rows assert 400/SerializationException and 400/ValidationException, i.e. the rule the comment states is false for this service.
5. Read src/ops/batch_get_metrics.rs:147-150: the same false rule is stated a second time ("the same code every other boundary refusal of this restJson1 service carries"), so correcting one copy leaves the other claiming it.
6. Confirm the fix is doc-only: rewording both comments to name the code each refusal class actually carries touches no status, no error code, no body member and no sentence, so every test listed in the evidence passes unchanged.
