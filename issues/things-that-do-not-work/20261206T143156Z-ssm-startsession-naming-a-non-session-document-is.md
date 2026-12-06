Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.start-session-command-document-rejected
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.start-session-command-document-rejected|run#11|AssertionError|assert got == ("InvalidDocument", unsupported), (
Issue-Commit: 33b0187a5a8dda02d4b7c422ba14d959c72050dd

# ssm: StartSession naming a non-Session document is refused with an emulator-authored InvalidDocument message instead of AWS's "Document type: 'Command' is not supported..." wording

> _Note: this issue was identified against the code base at commit `33b0187a5a8dda02d4b7c422ba14d959c72050dd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSession

## Description
Cause 1 of 1: StartSession's InvalidDocument refusal for a document whose DocumentType is not Session carries emulator-authored wording.

AWS: StartSession takes an optional DocumentName (Smithy: StartSession input DocumentName -> DocumentARN, pattern ^[a-zA-Z0-9_\-.:/]{3,128}$) and models InvalidDocument as a client error, httpError 400 (Smithy: StartSession errors = InternalServerError, InvalidDocument, TargetNotConnected; InvalidDocument doc: "The specified SSM document doesn't exist." / "The SSM document doesn't exist or the document isn't available to the user."). The model does not fix the message text, so the requirement comes from the recorded behavior: when the named document EXISTS and is Active but its DocumentType is not Session, AWS answers HTTP 400 with error code InvalidDocument and the message

  Document type: '<DocumentType>' is not supported. Only type: 'Session' is supported for session manager.

In that message the fixed text is "Document type: '" ... "' is not supported. Only type: 'Session' is supported for session manager." and the only variable part is <DocumentType> — the type of the document the request named, read from the emulator's own document state (here 'Command'). Nothing in the message names the document, the target, or any id. The refusal must also be inert: no session is opened, so the Active session list for that target is unchanged.

Emulator: the call is refused with the right code but a different message. Replay shows the emulator answering ('InvalidDocument', "A document exists with the name '<document-name>', but it is not of type 'Session'.") — i.e. it reports the document NAME and omits both the offending document type and the "Only type: 'Session' is supported for session manager." sentence AWS uses for this class.

Why: a client that branches on the refusal text — SDK/CLI users, Session Manager wrappers, and test suites that assert the documented session-manager wording, and operators reading the error to learn that the document's TYPE (not its existence or its name) is the problem — gets a message that neither matches AWS nor identifies the unsupported type. A caller matching on "is not supported. Only type: 'Session'" sees no match and mis-classifies a type error as a missing/unavailable document.

Fix: the StartSession handler's document-type validation in the SSM service crate — the branch that resolves DocumentName, finds the document and rejects it for a non-Session DocumentType must raise InvalidDocument with AWS's message template, interpolating the resolved document's type rather than its name. Only the message text is wrong; the code (InvalidDocument), the 400 status and the no-session-opened side effect are already right.

Traces: ssm.start-session-command-document-rejected (the check creates one Session document and one Command document on an Online instance, opens a session with the Session document, then calls StartSession with the Command document and asserts the InvalidDocument message). Not covered by any open issue: 20261117T140330Z-ec2-ssm-the-session-manager-data-channel-is.md and 20261204T170000Z-ssm-session-manager-data-plane-stream-is-not-routable.md concern the data-plane stream/WebSocket of an ACCEPTED session, not this control-plane refusal message.

## Evidence
Check ssm.start-session-command-document-rejected, [mismatch]:

AssertionError: StartSession naming a Command document answered ('InvalidDocument', "A document exists with the name 'sim2real-behav-scd-command-8036717d27b4', but it is not of type 'Session'.")

Expected (code, message):
  ('InvalidDocument', "Document type: 'Command' is not supported. Only type: 'Session' is supported for session manager.")

Actual (code, message):
  ('InvalidDocument', "A document exists with the name '<the request's DocumentName>', but it is not of type 'Session'.")

Status/code agree (HTTP 400, InvalidDocument — Smithy: InvalidDocument errorKind client, httpError 400); only the message diverges. The document name in the recorded actual message is a per-run generated name and is not part of any requirement; the document type ('Command' here) is the one value AWS's message template takes from the request/state.

## Steps to Reproduce
1. Launch an instance that comes Online in Systems Manager (instance profile with AmazonSSMManagedInstanceCore).
2. CreateDocument a Session document (schemaVersion 1.0, sessionType Standard_Stream) and a Command document (schemaVersion 2.2, mainSteps with aws:runShellScript).
3. Confirm DescribeDocument on the Command document reports DocumentType=Command, Status=Active.
4. StartSession(Target=<instance>, DocumentName=<session document>) — accepted; the session appears in DescribeSessions(State=Active).
5. StartSession(Target=<instance>, DocumentName=<command document>).
   Expected: ClientError InvalidDocument, HTTP 400, message "Document type: 'Command' is not supported. Only type: 'Session' is supported for session manager."
   Actual: ClientError InvalidDocument with message "A document exists with the name '<name>', but it is not of type 'Session'."
6. DescribeSessions(State=Active) still lists only the session from step 4 (this part already matches).
