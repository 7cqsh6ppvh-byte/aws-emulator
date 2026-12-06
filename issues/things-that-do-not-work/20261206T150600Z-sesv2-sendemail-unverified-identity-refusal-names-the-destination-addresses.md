Issue-Source: trace-sweep-divergence
Issue-Trace: email-email-template-create-render-send-update-delete
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: email-email-template-create-render-send-update-delete sesv2-send-email-inline-template-validation
Issue-Shape-Id: com.amazonaws.sesv2#SimpleEmailService_v2
Issue-Key: sesv2|SendEmail|4xx->4xx|$.message
Issue-Commit: 8a592555c668ac806077713e2e16715e7b19fe25

# SendEmail unverified-identity refusal names the destination addresses as failed identities

> _Note: this issue was identified against the code base at commit `8a592555c668ac806077713e2e16715e7b19fe25`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendEmail

## Description
This issue bundles 1 cause; it must be closed before submitting.

Cause 1 of 1 — the MessageRejected message SendEmail returns for a send from an unverified identity lists more identities than AWS's does: the emulator appends the request's Destination recipient address(es) to the From address, where the recorded AWS response's identity list ends at the From address.

AWS: Smithy sesv2 SendEmail (POST /v2/email/outbound-emails, success 200) models the error MessageRejected (client, HTTP 400, "The message can't be sent because it contains invalid content."); input members FromEmailAddress (EmailAddress), Destination (Destination), FeedbackForwardingEmailAddress (EmailAddress). The message text itself is recorded behavior only — the model does not state it. For this error class AWS words it as the fixed text `Email address is not verified. The following identities failed the check in region ` + `<REGION>` + `: ` + the comma-and-space separated list of the identities that actually failed the verification check. Fixed text: everything except the region token and the identity list. Variable parts: the region (upper-cased, e.g. `US-WEST-2`, taken from the endpoint/region the request was signed for) and the identities, which come from the request's own addresses — never from one recording, so the probe-specific local parts in the quoted strings below are fill-ins, not requirements. In the recording the list that AWS returns contains the From identity and stops there: the account the fixture was recorded against has production access, so the verification check weighs only the sending identity, not the addresses the message would be delivered to.

Emulator: for the same request it answers 400 with the same error class but a longer list — `Email address is not verified. The following identities failed the check in region US-WEST-2: sim2real-probe-sesv2-sender-4d4c2072@example.com, sim2real-probe-sesv2-recipient-4d4c2072@example.com`, i.e. the From address followed by the Destination recipient address, where the recorded message's list is reported as ending after the From address (`...sim2real-probe-sesv2-sender-4d4c2072@example.com...`). Hypothesis: the identity gate in ops/send_email.rs treats the account as being in the SANDBOX unconditionally — the handler's own comment says the addresses a message would be mailed to are weighed "while the account is in the sandbox" — so `store.identities_refusing_send(region, from, addressed, feedback_forwarding)` collects the recipients as well and `crate::state::unverified_identities_message` renders them into the list.

Why: the error message is the only place SES tells a client WHICH identities failed, and clients act on it — surfacing it to an operator, or parsing it to decide which identity to verify next. A client is told its recipient address must be verified when AWS does not require that, so it either chases a verification it can never need or concludes the send is unfixable; and a client asserting on the refusal text (an integration test, a log matcher) sees text AWS never produces for an account with production access.

Fix: the SendEmail handler's identity gate and the shared message builder — the account-level production-access/sandbox decision that selects WHICH identities the gate weighs (sending identity only, versus sending identity plus addressed recipients and the feedback-forwarding address), and the failed-identity list that decision feeds into the MessageRejected message. The error class (400 MessageRejected) and the sentence's fixed text are already correct; only the membership of the list is wrong.

Traces: email-email-template-create-render-send-update-delete#task#6 (representative) and sesv2-send-email-inline-template-validation#task#3, both diverging at `$.message` on SendEmail. Code: services/service-com-amazonaws-sesv2-simpleemailservice-v2/src/ops/send_email.rs lines ~465-485 (the identity gate and the MessageRejected construction), and `crate::state::unverified_identities_message`.

Related but not covering: the open issue 20261121T085411Z-sesv2-sendemail-through-a-configuration-set-with-an-sns.md concerns SendEmail through a configuration set being refused 400 with no MessageId, and 20261118T223027Z-sesv2-8-net-new-causes-the-smtp-submission.md concerns SMTP submission and seven control-plane validations; neither names this refusal message or these fixture steps.

## Evidence
Replay of trace set simparity-wire-aws-v1 (68 fixtures, 396 steps, 357 passed, 90.2%).

Cluster `service=sesv2|SendEmail|status=400->400|keys=$.message`, verdict mismatch, expected status 400 / actual status 400, affected_count 2.

detail: `$.message: value_mismatch (expected 'Email address is not verified. The following identities failed the check in region US-WEST-2: sim2real-probe-sesv2-sender-4d4c2072@example.com...', got 'Email address is not verified. The following identities failed the check in region US-WEST-2: sim2real-probe-sesv2-sender-4d4c2072@example.com, sim2real-probe-sesv2-recipient-4d4c2072@example.com')`

So: same HTTP status (400) and same error class (MessageRejected), same fixed text and same region token; the divergence is the membership of the comma-separated identity list — the emulator adds the Destination recipient address, the recorded response's list ends after the From address. The local parts (`sim2real-probe-sesv2-sender-...`, `...-recipient-...`) and the `4d4c2072` suffix are this run's probe values; the requirement is that the list contains exactly the identities AWS's check rejected.

Affected steps: email-email-template-create-render-send-update-delete#task#6, sesv2-send-email-inline-template-validation#task#3.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture `email-email-template-create-render-send-update-delete` and stop at step `task#6`: it calls SendEmail with a From address and a Destination recipient address, neither of which is a verified identity of the account.
3. Observe the 400 MessageRejected body. The emulator's `message` lists the From address AND the Destination recipient; the recorded response's identity list ends after the From address.
4. Replay fixture `sesv2-send-email-inline-template-validation` step `task#3` for the same divergence on an inline-template send.
5. Expected after the fix: 400 MessageRejected with `Email address is not verified. The following identities failed the check in region <REGION>: <identities the check rejected>`, the list containing only the sending identity for an account with production access (the addressed recipients and the feedback-forwarding address join the list only while the account is in the sandbox).
