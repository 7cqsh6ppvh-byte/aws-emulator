Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lightsail.gui-session-on-os-instance-rejected
Issue-Shape-Id: com.amazonaws.lightsail#Lightsail_20161128
Issue-Key: lightsail.gui-session-on-os-instance-rejected|run#15|AssertionError|assert got == ("InvalidInputException", "Requested resource not found."), (
Issue-Commit: a3e5ec18c3a5801156c26b7e69311b52b5beb2ab

# lightsail StartGUISession on a resource that does not exist answers NotFoundException "The Instance does not exist: <name>" instead of InvalidInputException "Requested resource not found." (1 cause)

> _Note: this issue was identified against the code base at commit `a3e5ec18c3a5801156c26b7e69311b52b5beb2ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartGUISession

## Description
One net-new root cause found by replaying the behavioral suite against the Lightsail emulator. It is in the `lightsail` service and must be closed before this issue is submitted.

Context: the GUI-session gate on non-research instances (the three calls refused with `<name> isn't a Lightsail for Research resource.`) now PASSES in this replay, so the check `lightsail.gui-session-on-os-instance-rejected` advanced past it and now fails on its final assertion — the refusal served for a resource name that no longer exists at all. That final assertion is a distinct root cause from the appCategory gate and is the subject of this issue.

=== Cause 1 of 1: StartGUISession's missing-resource refusal uses the wrong error type and a resource-naming message ===
AWS: Smithy (services/service-com-amazonaws-lightsail-lightsail-20161128/smithy-model/com-amazonaws-lightsail-lightsail-20161128.json): StartGUISession.resourceName -> ResourceName, required, @pattern ^\w[\w\-]*\w$; the operation models BOTH InvalidInputException (client, httpError 400) and NotFoundException (client, httpError 404), each with members {code, docs, message, tip}, so which one is served is observable. The message text is recorded behavior only: a resourceName the account does not hold — never created, or already deleted — is refused by StartGUISession with HTTP 400, error code `InvalidInputException`, message `Requested resource not found.` The whole message is FIXED text: it has no variable parts and deliberately names no resource, no resource type and no id. (By contrast GetInstance on the same deleted name does answer `NotFoundException` / `The Instance does not exist: <name>` — fixed text `The Instance does not exist: ` plus the request's instanceName — and that read passed in this replay, so the two operations must not share one not-found construction.)
Emulator: StartGUISession for a name whose instance was just deleted answers error code `NotFoundException` with message `The Instance does not exist: <resourceName>` — the wrong modelled error shape (and one whose own httpError in the model is 404, not the 400 this refusal class carries), a message template AWS does not use on this operation, and it discloses the resource name and the resource-type word "Instance" that AWS's text withholds.
Why: a client that branches on the modelled `InvalidInputException` for a bad/stale resourceName never matches, so a stale GUI-session target falls through to a generic unknown-error path instead of the "re-resolve the resource" repair path; a client that instead matches `NotFoundException` expects the model's HTTP 404 and gets 400. Any client or test pinning AWS's fixed `Requested resource not found.` text sees text AWS never emits on this operation.
Fix: StartGUISession's handler in the lightsail service crate's ops module — its resource-resolution failure branch must raise InvalidInputException with AWS's fixed `Requested resource not found.` message rather than delegating to the crate-wide "The <Type> does not exist: <name>" NotFoundException construction that GetInstance correctly uses. StopGUISession and CreateGUISessionAccessDetails share the same refusal class and should be fixed with it.
Related open issue that does NOT cover this check: 20261127T163509Z-lightsail-missing-resource-refusals-use-notfoundexception-and-precede.md describes the same wire-level refusal for StartGUISession/StopGUISession/CreateGUISessionAccessDetails from the wire corpus; it is still open and carries no behavioral replay key for this check, so this check is recorded here. 20261127T194606Z-lightsail-eight-behavioral-divergences-gui-session-accepted-on.md lists this check id against its Cause 5 (the appCategory gate), which the replay now shows passing; it does not carry this deleted-resource assertion.
Traces: lightsail.gui-session-on-os-instance-rejected.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 26/49 checks passed; service `lightsail` 26/41 (63%), 15 failed. All other lightsail failures, and every cloudformation__lightsail / cloudtrail__lightsail / config__lightsail failure, were marked OWNED by an already-filed issue and are excluded.

Cause 1 — lightsail.gui-session-on-os-instance-rejected [mismatch], verbatim:
  File "check_lightsail_gui_session_on_os_instance_rejected.py", line 132, in run
    assert got == ("InvalidInputException", "Requested resource not found."), (
  AssertionError: StartGUISession on the deleted instance answered ('NotFoundException', 'The Instance does not exist: sim2real-behav-gui-os-7e664be26527')

The check reached line 132 only because the preceding assertions passed: the instance was created from blueprintId amazon_linux_2023, confirmed by GetInstance, and StartGUISession / StopGUISession / CreateGUISessionAccessDetails were each correctly refused with ("InvalidInputException", "<name> isn't a Lightsail for Research resource."). The instance was then deleted (DeleteInstance with forceDeleteAddOns=True) and GetInstance on the name correctly answered ("NotFoundException", "The Instance does not exist: <name>"). Only the subsequent StartGUISession diverged.

Message anatomy: expected message `Requested resource not found.` is entirely fixed text — nothing in it comes from the request or from state. The emulator's `The Instance does not exist: sim2real-behav-gui-os-7e664be26527` is the crate-wide not-found template: fixed text `The Instance does not exist: ` plus the request's resourceName (the hex suffix is this run's unique name and is not part of any requirement).

Model check: StartGUISession errors = AccessDeniedException(403), InvalidInputException(400), NotFoundException(404), RegionSetupInProgressException(428), ServiceException(500), UnauthenticatedException(401); input resourceName -> ResourceName (required, @pattern ^\w[\w\-]*\w$); output = operations: OperationList. The emulator serves NotFoundException for this refusal, matching neither the recorded error code nor that shape's own modelled httpError.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 suite; check lightsail.gui-session-on-os-instance-rejected.
2. CreateInstances with blueprintId amazon_linux_2023 (any active LINUX_UNIX bundle, any available zone of the Region) and wait until GetInstance reports state running.
3. DeleteInstance(instanceName=<name>, forceDeleteAddOns=True) and poll GetInstance until it is refused — it must answer NotFoundException / `The Instance does not exist: <name>` (this part is correct today).
4. Call StartGUISession(resourceName=<the deleted name>). Expect HTTP 400, error code `InvalidInputException`, message exactly `Requested resource not found.` The emulator instead answers error code `NotFoundException` with message `The Instance does not exist: <name>`.
5. Repeat step 4 with StopGUISession(resourceName=<name>) and CreateGUISessionAccessDetails(resourceName=<name>) — the same refusal class applies to those operations.
