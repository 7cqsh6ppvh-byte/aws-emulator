Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 780a9e67c2e7faead07d3cdfd31c58b498da2298

# The crate states two opposite precedences for "absent inference payload" vs "JobArn this endpoint does not answer for", and implements both

_Filed: 2026-12-07T10:00:13Z_
_Operation: Sample | Class: error-response_

> _Note: this issue was identified against the code base at commit `780a9e67c2e7faead07d3cdfd31c58b498da2298`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A sampling request can break two of this service's refusals at once: it can carry NO inference payload (`Body`, `@httpPayload` + `@required`), and its `JobArn` can be one this endpoint does not answer for (another partition, another Region, or a job category no job is created under). The crate words the precedence of those two refusals twice, in opposite orders, and implements BOTH orders in two different places:

* the pre-dispatch wrapper (`crate::service::InModelledEnvelope`) collects the absent-payload violation and refuses with it, never consulting `job_arn_scope`, because the ARN-scope rules are only reached inside the handler's shared sampling path;
* the shared sampling path (`crate::state::serve_sampling_turn`) refuses the ARN scope FIRST and only then the absent payload.

Which of the two sentences a caller is answered with therefore depends on a transport detail rather than on the request: `required_payload::absent_payload` fires only when the request body was already buffered (`req.body().bytes()` is `Some` and empty); when the transport has not buffered it, that check says nothing and the same request is answered by the handler path instead, with the ARN-scope sentence. So two requests identical in every modelled value — empty payload plus an ARN addressed to another Region — are refused with two different `Message`s depending on how the body arrived, and neither of the crate's two statements of the order describes both paths.

## Evidence

Statement 1 — payload absence is answered AHEAD of the addressing rules, `services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service/required_payload.rs:21-24`:
```
//! It is read in the layer every operation of this service is served behind
//! ([`super::InModelledEnvelope`]), beside the violations the walk does collect and ahead
//! of what the request ADDRESSES ([`super::job_arn_scope`]) and of the job it names, so a
//! request the model would not admit is answered about its own values first.
```

Statement 2 — the addressing rules are settled FIRST and the payload only after them, `services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/state.rs:1270-1273` (the `serve_sampling_turn` doc):
```
/// In order: HOW the call addressed the job is settled first, because that is a
/// property of the request alone and of nothing it names
/// ([`unservable_job_arn_message`]); then a request carrying no inference
/// request payload is refused; then the `JobArn` is resolved, ...
```

Code side 1 — the envelope refuses the absent payload before any handler runs, so `job_arn_scope` is never consulted, `services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service.rs:518-522`:
```
            violations.extend(required_payload::absent_payload(O::NAME, req));
            if let Some(refusal) = validation_exception(protocol, &violations) {
                return refusal;
            }
            self.operation.run(svc, req, ctx).await
```

Code side 2 — the shared sampling path refuses the ARN scope first and the empty payload second, `services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/state.rs:1303-1308`:
```
    if let Some(message) = unservable_job_arn_message(request.job_arn, region) {
        return Err(SamplingRefusal::invalid(message));
    }
    if request.request_body.is_empty() {
        return Err(SamplingRefusal::invalid(empty_body_message()));
    }
```

What makes which path answers a transport detail, `services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service/required_payload.rs:45-52`:
```
/// A body the transport has not buffered states nothing: this reads the bytes the request
/// carries, and only bytes it has.
pub(super) fn absent_payload(operation: &str, req: &RtRequest) -> Option<Violation> {
    let (_, member, sensitive) = REQUIRED_PAYLOAD_MEMBERS
        .iter()
        .find(|(named, _, _)| *named == operation)?;
    req.body().bytes().filter(|bytes| bytes.is_empty())?;
```

Test coverage: the envelope path's absent-payload sentence is pinned by `tests/all/every_broken_constraint_is_reported.rs` and `tests/all/modelled_rejections.rs`; the ARN-scope sentences by `tests/all/job_arn_is_the_callers_job.rs:361-417` (partition, Region, empty Region field, unknown category). No test drives the two conditions in ONE request, which is why the disagreement is unpinned either way.

## Steps to Reproduce

1. Read services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/service/required_payload.rs:21-24 — the absent payload is stated to be answered ahead of what the request ADDRESSES (job_arn_scope).
2. Read services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/state.rs:1270-1273 — the shared sampling path states the opposite order: the addressing is settled first, the absent payload after it.
3. POST /sample with header X-Amzn-SageMaker-Job-Arn set to a pattern-valid ARN addressed to a Region other than the one the request is signed for, and a buffered EMPTY body: the envelope answers the `@required` body clause (service.rs:518-521) and the region-mismatch rule is never applied.
4. Send the same request with a body the transport does not buffer (so `req.body().bytes()` is None): `required_payload::absent_payload` says nothing, the handler runs, and state.rs:1303-1308 answers the region-mismatch sentence instead.
5. Observe that the two identical requests are refused with two different Message values, and that neither of the crate's two documented orders holds on both paths.
