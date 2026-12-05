Issue-Source: trace-sweep-divergence
Issue-Trace: pinpoint-send-to-deleted-app-not-found
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: pinpoint-send-to-deleted-app-not-found
Issue-Shape-Id: com.amazonaws.pinpoint#Pinpoint
Issue-Key: pinpoint|SendOTPMessage|4xx->4xx|$.Message
Issue-Key: pinpoint|VerifyOTPMessage|4xx->4xx|$.Message
Issue-Commit: c03305746ae637ea1cf6fcc99b79c32bd9e5d08d

# pinpoint OTP operations author their own NotFoundException message text

> _Note: this issue was identified against the code base at commit `c03305746ae637ea1cf6fcc99b79c32bd9e5d08d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendOTPMessage

## Description
Both OTP operations on the pinpoint application resource refuse a request whose path application id does not exist with the correct HTTP 404 / NotFoundException, but the exception's Message member carries an emulator-authored sentence instead of Pinpoint's fixed refusal text. The two operations share one root cause: the application-lookup miss path that builds NotFoundException uses the emulator's own wording rather than the service's. This bundle carries 2 distinct causes; both must be closed.

Cause 1 of 2: SendOTPMessage on a non-existent (deleted) application returns the wrong NotFoundException message.
AWS: SendOTPMessage is bound to POST /v1/apps/{ApplicationId}/otp and models NotFoundException with httpError 404 (Smithy: SendOTPMessage errors include NotFoundException(404); NotFoundException members Message, RequestID). When the application id in the path does not resolve, Pinpoint answers 404 with NotFoundException whose Message is the entirely fixed text 'Resource not found' — there is no variable part: the application id from the request does NOT appear in it, and the only request/state-derived field in the body is RequestID. (The exact wording is recorded behavior only; the model documents Message merely as 'The message that's returned from the API.')
Emulator: answers 404 but with Message 'Application not found' — an emulator-authored sentence that is not Pinpoint's text.
Why: a client or negative test that matches Pinpoint's refusal text, or that surfaces the message to a user/log, sees a different string than AWS produces; error-path assertions that pass against AWS fail here, and message-based branching in client code does not fire even though the status and error code look right.
Fix: the SendOTPMessage handler's application-lookup miss path (the NotFoundException construction / its message template) — the Message must be the fixed 'Resource not found'.
Traces: pinpoint-send-to-deleted-app-not-found#task#6.

Cause 2 of 2: VerifyOTPMessage on a non-existent (deleted) application returns the wrong NotFoundException message.
AWS: VerifyOTPMessage is bound to POST /v1/apps/{ApplicationId}/verify-otp and models NotFoundException with httpError 404 (Smithy: VerifyOTPMessage errors include NotFoundException(404)). An unresolvable path application id yields 404 NotFoundException with the same fixed Message 'Resource not found' — fixed text in full, no value taken from the request or from state.
Emulator: answers 404 with Message 'Application not found'.
Why: same client impact as cause 1 — the verification error path reports a non-AWS sentence, so a caller that distinguishes Pinpoint failures by message text mis-classifies the refusal.
Fix: the VerifyOTPMessage handler's application-lookup miss path (the NotFoundException construction / its message template); if the two handlers share a not-found helper, that helper's text is the single edit, but both operations must be re-replayed.
Traces: pinpoint-send-to-deleted-app-not-found#task#7.

Related: the open issue 20261127T095051Z-pinpoint-sendmessages-request-gating-diverges-unvalidated-destination-maps.md covers SendMessages' admission path (including its own 404 cluster on the same fixture); it does not cover the OTP operations, which are filed here.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator (service pinpoint), fixture pinpoint-send-to-deleted-app-not-found:

Cause 1 — step task#6, operation SendOTPMessage: expected status 404, actual 404 (correct); $.Message value_mismatch — expected 'Resource not found', got 'Application not found'. affected_count 1. No stub_path, no owned_by (this cluster is not carried by any open issue).

Cause 2 — step task#7, operation VerifyOTPMessage: expected status 404, actual 404 (correct); $.Message value_mismatch — expected 'Resource not found', got 'Application not found'. affected_count 1. No stub_path, no owned_by.

Message anatomy: 'Resource not found' is 100% fixed text for this error class — no request value, id, name, limit or timestamp is interpolated. The emulator's 'Application not found' is a different fixed string, so the divergence is not a per-run value difference.

Model evidence: services/service-com-amazonaws-pinpoint-pinpoint/smithy-model/com-amazonaws-pinpoint-pinpoint.json — SendOTPMessage http POST /v1/apps/{ApplicationId}/otp, VerifyOTPMessage http POST /v1/apps/{ApplicationId}/verify-otp; both list NotFoundException (client, httpError 404) among their errors; com.amazonaws.pinpoint#NotFoundException = {Message: __string, RequestID: __string}.

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from that checkout.
2. Replay the wire corpus (replay_wire_corpus) for trace set simparity-wire-aws-v1.
3. Cause 1: fixture pinpoint-send-to-deleted-app-not-found, step task#6 — create a Pinpoint application, delete it, then call SendOTPMessage POST /v1/apps/{deleted-ApplicationId}/otp. Observe 404 with $.Message 'Application not found' instead of 'Resource not found'.
4. Cause 2: same fixture, step task#7 — call VerifyOTPMessage POST /v1/apps/{deleted-ApplicationId}/verify-otp. Observe 404 with $.Message 'Application not found' instead of 'Resource not found'.
5. Both steps must pass on re-replay before the issue is closed.
