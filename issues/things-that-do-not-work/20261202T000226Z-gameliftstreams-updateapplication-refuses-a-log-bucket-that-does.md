Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: gameliftstreams.update-application-log-bucket-without-write-policy-rejected
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams.update-application-log-bucket-without-write-policy-rejected|run#15|AssertionError|assert (code, _sans_internal_id(message)) == (
Issue-Commit: 27d7fe77f882e5e17a45b9b52ec5ee77c98741ff

# gameliftstreams UpdateApplication refuses a log bucket that does not grant the service s3:PutObject with AccessDeniedException (403) instead of AWS's ValidationException (400) and wording

> _Note: this issue was identified against the code base at commit `27d7fe77f882e5e17a45b9b52ec5ee77c98741ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateApplication

## Description
REOPENS 20261127T103056Z-gameliftstreams-updateapplication-stub.md: its fix left the call refused.

UpdateApplication now answers, but the log-destination precondition it added refuses the configuration of a log output URI with the wrong error class, status and message, so the operation is still refused where AWS refuses it differently. One cause.

Cause 1 of 1: the refusal for a log output bucket whose policy does not open s3:PutObject to the service is raised as AccessDeniedException (HTTP 403) with the emulator's own sentence, where AWS raises ValidationException (HTTP 400) naming the service principal and the action.
  AWS: Smithy (com.amazonaws.gameliftstreams#UpdateApplication, PATCH /applications/{Identifier}) models both AccessDeniedException (@httpError 403) and ValidationException (@httpError 400); the member doc for UpdateApplicationInput$ApplicationLogOutputUri states "The log bucket must have permissions that give Amazon GameLift Streams access to write the log files" and links the Developer Guide's "Application log bucket permission policy". The recorded AWS refusal for a destination bucket that exists but carries no such grant is HTTP 400 / ValidationException with the message template: fixed text "The 'gameliftstreams.amazonaws.com' service does not have permission to perform s3:PutObject actions at the specified output URI", followed by this service's per-request fixed suffix " (Internal ID: <uuid>)". Everything before that suffix is fixed text for this error class — the service principal and the s3 action are the service's own, not values taken from the request; only the uuid is a per-request value and is not part of the template. AWS also stores nothing on a refused update, and once the documented bucket policy is attached the identical update is accepted (the refusal is retryable as a ValidationException while the policy propagates).
  Emulator: the same condition is answered with code AccessDeniedException and message "Access was denied for s3:PutObject action on the specified log output URI (Internal ID: <uuid>)" — a different error shape (403 rather than 400), a different code, and a sentence that names neither the service principal nor AWS's phrasing. ops/update_application.rs maps LogDestination::Unwritable to UpdateApplicationErrorModeled::AccessDeniedException(crate::state::log_output_uri_access_denied()).
  Why: a client branching on the error class gets the wrong answer in both directions. AccessDeniedException is the model's "you don't have the required permissions" (caller-identity) error, so a caller concludes its own IAM principal lacks UpdateApplication rights and never looks at the destination bucket policy; conversely code that treats ValidationException as the transient, retry-while-the-bucket-policy-propagates case (the documented remediation is to attach the bucket policy and resend the identical update) sees a 403 it will not retry and fails permanently. Error-class based retry/alarm policies and message scrapers both diverge.
  Fix: the refusal builder for this precondition — crate::state::log_output_uri_access_denied(), as selected in the UpdateApplication handler's log-destination branch — must raise the operation's ValidationException with AWS's template, not AccessDeniedException. The destination evaluation itself (state/log_destination.rs) is not what diverges here; only the error class, status and message it is turned into.
  Traces: gameliftstreams.update-application-log-bucket-without-write-policy-rejected.

## Evidence
Check gameliftstreams.update-application-log-bucket-without-write-policy-rejected: an S3 bucket was created with NO bucket policy, a READY application was created from a second bucket, and UpdateApplication(Identifier=<appArn>, ApplicationLogOutputUri=s3://<logBucket>/streams, ApplicationLogPaths=["diagnostics/"]) was sent.
  expected (AWS): HTTP 400, code 'ValidationException', message "The 'gameliftstreams.amazonaws.com' service does not have permission to perform s3:PutObject actions at the specified output URI (Internal ID: <uuid>)"
  actual (emulator): code 'AccessDeniedException' (HTTP 403 per the model), message "Access was denied for s3:PutObject action on the specified log output URI (Internal ID: <uuid>)"
  AssertionError: unexpected refusal: ('AccessDeniedException', 'Access was denied for s3:PutObject action on the specified log output URI (Internal ID: daba199b-546c-4d87-124a-ca341faf0624)')
  (The uuid is the only per-request value; the sentence around it is fixed text for the error class. Handler site: services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/ops/update_application.rs lines 319-337.)

## Steps to Reproduce
1. CreateBucket <src> and PutObject <src>/app/go.sh; CreateBucket <log> and attach NO bucket policy to it.
2. CreateApplication(RuntimeEnvironment={Type:UBUNTU,Version:22_04_LTS}, ExecutablePath="go.sh", ApplicationSourceUri=s3://<src>/app) and poll GetApplication until Status=READY.
3. Call UpdateApplication(Identifier=<appArn>, ApplicationLogOutputUri="s3://<log>/streams", ApplicationLogPaths=["diagnostics/"]).
4. Observe the refusal: the emulator answers AccessDeniedException / "Access was denied for s3:PutObject action on the specified log output URI (Internal ID: ...)" instead of AWS's ValidationException / "The 'gameliftstreams.amazonaws.com' service does not have permission to perform s3:PutObject actions at the specified output URI (Internal ID: ...)".
5. PutBucketPolicy on <log> granting Principal {Service: gameliftstreams.amazonaws.com} s3:PutObject on arn:aws:s3:::<log>/* with Condition aws:SourceAccount=<account>, then resend the identical UpdateApplication: it is accepted and GetApplication reports the stored URI and paths (so only the refusal's class/status/message diverge).
