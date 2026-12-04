Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 41a37a33275e51a59c8990b41953ba07fd79f05e

# The only server-error guard tests a condition it cannot detect: an engine without the Signer control-plane store answers 200 with an empty revokedEntities instead of the documented 500

_Filed: 2026-12-04T17:32:06Z_
_Operation: GetRevocationStatus | Class: error-response_

> _Note: this issue was identified against the code base at commit `41a37a33275e51a59c8990b41953ba07fd79f05e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetRevocationStatus` reaches the Signer CONTROL plane's store for the revocation records it reports, and guards that reach with one modelled 500 whose message this crate documents as meaning "the store holding Signer's revocation records ... is not mounted on this engine". The guard cannot observe that condition. The accessor it tests, `signer_revocations::service_state`, only downcasts the engine and then calls `engine::InMemoryEngine::state::<T>()`, which is documented as "initializing with `Default` if absent" — so on the engine the router actually builds (`InMemoryEngine`) the accessor returns `Some` whether or not the control-plane service was ever registered, creating a fresh, empty control-plane store on first touch.

Consequence: the failure mode the crate wrote the message for — the revocation records absent from this engine — is answered 200 with `revokedEntities: []` read out of a store this read itself just defaulted into existence, which is exactly the "fail-open answer" the same handler's doc says the design exists to prevent. The `ok_or_else` branch is reachable only for an engine that is not an `InMemoryEngine`, i.e. never in the assembled emulator, so `crate::state::NO_REVOCATION_RECORDS` describes a condition no caller can ever be told about. No test covers it either: the crate's own harness always mounts both views on one engine.

## Evidence

This crate documents the condition the 500 stands for — `services/service-com-amazonaws-signerdata-signerdataplane/src/state.rs:36-40`:
```
/// The message for the one failure that is not about the request: the store holding
/// Signer's revocation records — the control plane's, the only writer of one — is not
/// mounted on this engine, so there is nothing to report a revocation status from.
pub const NO_REVOCATION_RECORDS: &str =
    "the AWS Signer revocation records are not mounted on this engine";
```
and the handler's only use of it, `services/service-com-amazonaws-signerdata-signerdataplane/src/ops/get_revocation_status.rs:225-226`:
```
let state = signer_revocations::service_state(&*self.engine)
    .ok_or_else(|| server_error(crate::state::NO_REVOCATION_RECORDS))?;
```
The accessor it tests cannot answer `None` for that condition — `services/service-com-amazonaws-signer-wallabyservice/src/state.rs:2890-2895`:
```
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsSignerWallabyserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsSignerWallabyserviceState>)
```
because the engine creates the store on demand — `vendor/engine/src/lib.rs:129-148`:
```
/// Get a handle to a service's state, initializing with `Default` if absent.
...
pub fn state<T: Default + Send + 'static>(&self) -> ServiceState<T> {
    let mut map = self.states.lock()...;
    let arc = map
        .entry(TypeId::of::<T>())
        .or_insert_with(|| Box::new(Arc::new(Mutex::new(T::default()))))
```
And the same handler states why answering "nothing revoked" out of a store nothing wrote is the outcome to avoid — `services/service-com-amazonaws-signerdata-signerdataplane/src/ops/get_revocation_status.rs:116-119`:
```
/// `revoked_entities` reading the control plane's own endpoint answers this route with,
/// rather than through a registry of its own that nothing writes: a store private to
/// this crate could only ever answer that nothing is revoked, which on a revocation
/// check is a fail-open answer.
```
Test coverage: none for a single-mounted engine. Every harness mounts both views on one engine — `services/service-com-amazonaws-signerdata-signerdataplane/tests/all/revocation_status.rs:185-186`:
```
router.register_service(SignerControlPlane::new(Arc::clone(&engine)));
router.register_service(EmulatedService::new(engine));
```
so the branch's condition is never exercised, and `core/router/src/lib.rs:966` registers the data plane on the same `engine.clone()` as the control plane.

## Steps to Reproduce

1. Build one `engine::InMemoryEngine` and a `MultiServiceRouter`, and register ONLY `service_com_amazonaws_signerdata_signerdataplane::EmulatedService::new(engine)` — do NOT register `service_com_amazonaws_signer_wallabyservice::EmulatedService` (the only writer of a Signer revocation, per `src/state.rs:6-14`).
2. Send a well-formed read to the data-plane endpoint, as `tests/all/revocation_status.rs::Emulator::send` does: `GET https://data-signer.us-east-1.amazonaws.com/revocations?signatureTimestamp=2023-11-14T22:13:20Z&platformId=Notation-OCI-SHA384-ECDSA&profileVersionArn=<a well-formed version ARN>&jobArn=<a well-formed job ARN>&certificateHashes=<128 hex chars>` with `authorization: AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/data-signer/aws4_request, ...`.
3. Observe HTTP 200 with `{"revokedEntities":[]}`: `signer_revocations::service_state` returned `Some` for a control-plane store that was never mounted, because `InMemoryEngine::state::<T>()` default-constructed it on this very call (vendor/engine/src/lib.rs:139-148).
4. Observe that the 500 `InternalServiceErrorException` carrying `crate::state::NO_REVOCATION_RECORDS` ("the AWS Signer revocation records are not mounted on this engine") is never answered, although that is exactly the situation its own doc comment describes.
5. Confirm the branch is unreachable on the production engine: `core/router/src/lib.rs:966` mounts this service on an `InMemoryEngine`, for which `service_state` always answers `Some`.
