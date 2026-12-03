Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connectparticipant.message-processor-error-marks-withheld-message-failed
Issue-Shape-Id: com.amazonaws.connectparticipant#AmazonConnectParticipantServiceLambda
Issue-Key: connectparticipant.message-processor-error-marks-withheld-message-failed|run#18|AssertionError|assert got == expected, f"read {read + 1} of 4: expected statuses {expected!r}, got {got!r}"
Issue-Commit: 01fac2ba01941daa85c43971fdd2de46d0ed7fc6

# connectparticipant: MESSAGE_PROCESSOR outcome is never consulted — GetTranscript marks every message FAILED under DO_NOT_DELIVER_UNPROCESSED_MESSAGE

> _Note: this issue was identified against the code base at commit `01fac2ba01941daa85c43971fdd2de46d0ed7fc6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTranscript

## Description
Cause 1 of 1: the emulator sets Item.MessageMetadata.MessageProcessingStatus from the contact's FailureMode alone and never from the result of invoking the contact's MESSAGE_PROCESSOR Lambda, so under DO_NOT_DELIVER_UNPROCESSED_MESSAGE every message is reported FAILED — including the ones the processor approved.

AWS: Smithy (connectparticipant) models Item.MessageMetadata.MessageProcessingStatus as enum MessageProcessingStatus with values PROCESSING | FAILED | REJECTED; the member is optional and GetTranscript omits it for a message that was processed normally. Per Connect's message-processing behavior (https://docs.aws.amazon.com/connect/latest/adminguide/redaction-message-processing.html), when a contact has a MESSAGE_PROCESSOR integration associated and StartContactMediaProcessing was called with FailureMode=DO_NOT_DELIVER_UNPROCESSED_MESSAGE, a message whose processor invocation FAILS (the function raises) is withheld and GetTranscript reports that single message with MessageProcessingStatus=FAILED. A message the same processor returns {"status":"APPROVED"} for carries NO MessageProcessingStatus at all. Under FailureMode=DELIVER_UNPROCESSED_MESSAGE neither message carries a status: the unprocessed message is delivered as-is. The per-message status is therefore a function of that message's own processor invocation, not of the contact-level FailureMode. The behavior for the non-failing message beyond the model's optionality is recorded behavior only.

Emulator: across two chats on one instance, each with the same MESSAGE_PROCESSOR Lambda associated and StartContactMediaProcessing called with the two FailureMode values, two messages were sent per chat — one the processor approves ("routine question <uuid>") and one it raises on ("unprocessable request <uuid>"). GetTranscript returned, keyed (FailureMode, message): {('DELIVER_UNPROCESSED_MESSAGE','routine'): '', ('DELIVER_UNPROCESSED_MESSAGE','unprocessable'): '', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE','routine'): 'FAILED', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE','unprocessable'): 'FAILED'}. AWS returns '' (member absent) for the DO_NOT_DELIVER routine message. The status is stable across four reads spaced by the observed processing latency, so this is not a settling artifact: the approved message is permanently FAILED. The two DELIVER_UNPROCESSED_MESSAGE cases match, which is consistent with the emulator keying on FailureMode and never on the invocation result. (The named message bodies are per-run values filling the template; the requirement is that the approved message has no status and the raising one has FAILED.)

Why: a client reading GetTranscript cannot tell a withheld message from a delivered one. Agent-side and customer-side chat UIs, and transcript archivers, use MessageProcessingStatus to decide whether to render a message, retry it or surface a processing failure to the user; the emulator makes every message in a DO_NOT_DELIVER contact look withheld, so correct client code hides or flags traffic that AWS delivers normally. It also makes the integration itself untestable: a processor that approves everything is indistinguishable from one that rejects everything.

Note: this is NOT covered by the open issue 20261128T064726Z-connectparticipant-file-scanner-verdict-is-never-applied-gettranscript.md — that one is the FILE_SCANNER integration and Attachment.Status; this one is the MESSAGE_PROCESSOR integration and MessageMetadata.MessageProcessingStatus, a different integration type, a different Lambda invocation and a different response member. Fixing the attachment path leaves this one failing.

Fix: the message-processing path behind SendMessage/GetTranscript. The per-message processing outcome must be recorded from the actual MESSAGE_PROCESSOR invocation for that message (success vs. the function erroring), stored on the chat item in the emulator's chat state, and only then combined with the contact's FailureMode when GetTranscript serializes Item.MessageMetadata: on invocation failure, FAILED under DO_NOT_DELIVER_UNPROCESSED_MESSAGE and no member under DELIVER_UNPROCESSED_MESSAGE; on invocation success, omit MessageProcessingStatus entirely under either mode. Today the FailureMode appears to be applied to every item unconditionally, with no per-item invocation result in state.

Traces: connectparticipant.message-processor-error-marks-withheld-message-failed (assertion at read 1 of 4).

## Evidence
Check: connectparticipant.message-processor-error-marks-withheld-message-failed [mismatch]

AssertionError: read 1 of 4: expected statuses {('DELIVER_UNPROCESSED_MESSAGE', 'routine'): '', ('DELIVER_UNPROCESSED_MESSAGE', 'unprocessable'): '', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE', 'routine'): '', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE', 'unprocessable'): 'FAILED'}, got {('DELIVER_UNPROCESSED_MESSAGE', 'routine'): '', ('DELIVER_UNPROCESSED_MESSAGE', 'unprocessable'): '', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE', 'routine'): 'FAILED', ('DO_NOT_DELIVER_UNPROCESSED_MESSAGE', 'unprocessable'): 'FAILED'}

Expected (AWS): GetTranscript item for the processor-approved message has no MessageMetadata.MessageProcessingStatus member ('' in the check's reading); only the message whose processor invocation raised carries MessageProcessingStatus='FAILED', and only when the contact's FailureMode is DO_NOT_DELIVER_UNPROCESSED_MESSAGE.

Actual (emulator): both messages in the DO_NOT_DELIVER_UNPROCESSED_MESSAGE contact carry MessageProcessingStatus='FAILED', stably across 4 reads spaced by the observed processing latency.

Model grounding: Smithy connectparticipant — Item.MessageMetadata is optional; MessageMetadata.MessageProcessingStatus targets enum MessageProcessingStatus with values [PROCESSING, FAILED, REJECTED].

## Steps to Reproduce
1. Create a CONNECT_MANAGED Connect instance and wait for InstanceStatus=ACTIVE.
2. Create a Lambda whose handler returns {"status": "APPROVED"} for every message except one whose content starts with "unprocessable", where it raises; allow connect.amazonaws.com to invoke it.
3. connect.create_integration_association(InstanceId=..., IntegrationType="MESSAGE_PROCESSOR", IntegrationArn=<that function>).
4. Publish a simple greeting contact flow; for each FailureMode in (DELIVER_UNPROCESSED_MESSAGE, DO_NOT_DELIVER_UNPROCESSED_MESSAGE): connect.start_chat_contact, then connect.start_contact_media_processing(ContactId=..., ProcessorArn=<that function>, FailureMode=<mode>), then connectparticipant.create_participant_connection(Type=["CONNECTION_CREDENTIALS"]) to get a ConnectionToken.
5. In each chat, connectparticipant.send_message(ContentType="text/plain", Content="routine question <uuid>") and send_message(ContentType="text/plain", Content="unprocessable request <uuid>"); keep both returned Ids.
6. Poll connectparticipant.get_transcript(ConnectionToken=..., SortOrder="ASCENDING", MaxResults=100) on each chat until the withheld message shows MessageProcessingStatus=FAILED, then read each transcript 4 more times and read MessageMetadata.MessageProcessingStatus for all four message Ids.
7. Observe the DO_NOT_DELIVER_UNPROCESSED_MESSAGE chat's "routine" message carries FAILED; AWS leaves MessageProcessingStatus absent on it.
