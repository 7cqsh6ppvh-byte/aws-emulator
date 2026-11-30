Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: f2626751f29798493e3fb1d6007b1ff2f613f90f

# A call refused by the router's authentication/cross-site check leaves no audit record, although the crate states every call leaves exactly one whatever layer answered it

_Filed: 2026-11-30T02:42:36Z_
_Operation: DeleteConnectionRecordingPreferences | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f2626751f29798493e3fb1d6007b1ff2f613f90f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states, in three places, that serving ONE call of this service leaves EXACTLY ONE structured access record "whatever layer answered it, including a request refused before any handler ran", and it wires that rule at a single seam: `AuditedCall`, the wrapper `Service::override_operation` hands the router around each modelled operation (`src/service.rs:160-163`, `:265`).

That seam only covers responses the OPERATION produced. The router resolves the operation, then runs the cross-site-browser check and request authentication and answers a denial itself — before it ever calls `op.run(...)`. So a routed call of `DeleteConnectionRecordingPreferences` (or of either sibling) that presents a bad or absent signature, or that is refused as a cross-site browser request, is answered 403 with `AuditedCall::run` never executing, `crate::state::audited_call` never entered, and ZERO records emitted on the `emulator::audit` target — exactly the "call nobody can attribute" the crate's own doc says the layer wiring exists to prevent, and for the two state-changing operations "whose effect on the singleton is otherwise invisible after the fact" (`src/state.rs:774-776`).

This is not behaviour the crate never attempts: the helper already exists and already handles this status class — `answered_outcome` maps 403 to `AuditOutcome::AccessDenied` (`src/state.rs:874`) specifically for a response no handler branch recorded — and the crate's SIBLING response-level rule (naming the request a response answers) IS wired at the second seam for precisely this layer: `Service::definition` hands back `RequestIdEnvelopeDefinition`, which `src/service.rs:63-66` says "covers a response NO operation produced: a routing failure, a transport failure detected up front, and a pre-dispatch authentication refusal". The audit rule is applied at one of those two seams only, so the two rules disagree about which layers they cover.

Nothing pins the gap, because every suite in this crate disables request authentication before dispatching (`tests/all/connection_recording_preferences.rs:69`), so no test ever reaches the router's denial path.

(The routing-failure case is explicitly scoped out in code by a comment at `src/service.rs:266-269`; the authentication/cross-site case carries no such justification.)

## Evidence

SIDE A — the rule this crate states for itself.
`services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/state.rs:46-47`:
```
//! * [`audited_call`] — serving one call so that it leaves exactly one such record
//!   whatever layer answered it, including a request refused before any handler ran.
```
`services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/state.rs:776-779`:
```
/// A call answered without any branch of an operation running is recorded by the layer
/// that SERVES it ([`audited_call`]), so which layer answered a call cannot decide
/// whether that call is attributable.
```
and the suite's own statement of the same rule — `services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/tests/all/connection_recording_preferences.rs:1804-1806`:
```
/// Every call this service answers leaves exactly ONE structured access record, whatever
/// LAYER answered it — a request refused against the model's own constraints before any
/// handler ran included, which no handler branch is reached to record.
```

SIDE B — the record is wired at the OPERATION seam only.
`services/service-com-amazonaws-ssmguiconnect-ssmguiconnect/src/service.rs:263-269`:
```
            let served = self.inner.run(svc, req, ctx);
            match operation_named(svc, req) {
                Some(operation) => crate::state::audited_call(operation, ctx, served).await,
```
and that wrapper is reachable only through `override_operation` — `src/service.rs:160-163`:
```
        self.entry
            .routes(req)
            .then_some(&self.served as &dyn ErasedOperation)
```
A grep of the crate confirms `audited_call` has exactly one caller (`src/service.rs:265`) and `audit(` is called only from the three handler bodies and from `audited_call` itself.

THE LAYER THAT ESCAPES IT, named by this crate — `src/service.rs:63-66`:
```
//! * [`RequestIdEnvelopeDefinition::header_and_error_member`], the definition wrapper
//!   [`Service::definition`] hands back, covers a response NO operation produced: a
//!   routing failure, a transport failure detected up front, and a pre-dispatch
//!   authentication refusal.
```
and the dispatcher answers that refusal before the operation runs — `vendor/smithy-server-runtime/src/multi_service_router.rs:258-268` then `:287`:
```
        let admitted = refuse_cross_site_browsers(&parts);
        let admitted =
            admitted.and_then(|()| self.authenticate(svc, wire, op, &rt_req, &parts, &_body));
        if let Err(denied) = admitted {
            ...
            return http_response_from_runtime_api(
                svc.definition().refusal_response(err, chosen, &rt_req),
            );
        }
...
        let rt_resp = op.run(svc, &rt_req, &ctx).await;
```

THE HELPER THAT ALREADY HANDLES THE STATUS — `src/state.rs:870-878`:
```
fn answered_outcome(status: u16) -> AuditOutcome {
    match status {
        400 => AuditOutcome::ValidationRefused,
        402 => AuditOutcome::QuotaExceeded,
        403 => AuditOutcome::AccessDenied,
```

TEST COVERAGE: `tests/all/connection_recording_preferences.rs:1820 a_call_refused_before_any_handler_leaves_one_audit_record` covers only the model-constraint refusals (rows at `:1851-1958`, all `validation-refused`); every router in this crate's suites is built with authentication OFF — `tests/all/connection_recording_preferences.rs:69`:
```
    router.set_request_authentication(false);
```
so no existing test exercises, or pins, the uncovered layer.

## Steps to Reproduce

1. Build a `MultiServiceRouter` over one `engine::InMemoryEngine` and register `EmulatedService::new(engine)` as `tests/all/connection_recording_preferences.rs::router_with_engine` does, but do NOT call `router.set_request_authentication(false)` (line 69) — leave authentication enabled, as a real front door does.
2. Install a tracing subscriber capturing the `emulator::audit` target, the way the suite's `audit_capture()` helper does.
3. Send `POST /DeleteConnectionRecordingPreferences` with a SigV4 credential scope naming `ssm-guiconnect` (so `can_handle` claims it and the routing table resolves the operation) but with a signature the router's `authenticate` rejects.
4. Observe the 403 answered at `vendor/smithy-server-runtime/src/multi_service_router.rs:261-268`, i.e. before `op.run(...)` at `:287`: `AuditedCall::run` never executes, so `crate::state::audited_call` is never entered.
5. Read the capture: zero records on `emulator::audit` for that call — although `src/state.rs:46-47` and the suite's own rule at `tests/all/connection_recording_preferences.rs:1804-1806` state every call leaves exactly one record whatever layer answered it, and `answered_outcome` (`src/state.rs:874`) already maps 403 to `access-denied`.
6. Repeat with `POST /UpdateConnectionRecordingPreferences` and with a cross-site browser request (refused by `refuse_cross_site_browsers`, the same branch) for the same result: a state-changing call to this service answered with no attributable record.
