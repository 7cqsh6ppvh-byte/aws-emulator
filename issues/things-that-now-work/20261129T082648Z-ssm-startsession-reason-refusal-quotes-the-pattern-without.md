Issue-Source: trace-sweep-divergence
Issue-Trace: ssm-start-session-reason-length-bounds
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ssm-start-session-reason-length-bounds
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm|StartSession|4xx->4xx|$.message
Issue-Commit: 16d61922316618398712fcd2e5d9543719dc5794

# SSM StartSession reason refusal quotes the pattern without anchors

> _Note: this issue was identified against the code base at commit `16d61922316618398712fcd2e5d9543719dc5794`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSession

## Description
One cause.

Cause 1 of 1: StartSession's ValidationException body renders the Reason @pattern constraint un-anchored, so the regular expression the refusal quotes is not the one AWS quotes.

AWS: Smithy StartSession.Reason targets SessionReason with @length(min:1, max:256) and @pattern "^.{1,256}$" (services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json). A Reason that violates both constraints is refused with HTTP 400, __type ValidationException, and the standard multi-error template: "<n> validation errors detected: Value at '<member path>' failed to satisfy constraint: Member must <constraint>; Value at '<member path>' failed to satisfy constraint: Member must <constraint>". For this request the recorded body is "2 validation errors detected: Value at 'reason' failed to satisfy constraint: Member must have length less than or equal to 256; Value at 'reason' failed to satisfy constraint: Member must satisfy regular expression pattern: ^.{1,256}$". Fixed text: "<n> validation errors detected: ", "Value at '", "' failed to satisfy constraint: Member must have length less than or equal to ", "Member must satisfy regular expression pattern: ", the "; " separator. Variable parts: the error count, the member path (here the lowercase-initial input member path 'reason'), the modeled length bound (256) and the modeled pattern text, which is taken from the model and is therefore the ANCHORED form including the leading ^ and trailing $. AWS does not echo the submitted Reason value for this member.

Emulator: answers the same 400 with the same two clauses but renders the pattern clause as "Member must satisfy regular expression pattern: .{1,256}" — the ^ and $ anchors are stripped from the modeled pattern before it is interpolated into the message. Everything else in the body matches.

Why: the message is the only place a client or an operator learns which grammar the service enforces. A caller that reads the refusal and builds a validator from the quoted regex gets an un-anchored expression, which matches on any substring and therefore accepts inputs the real service refuses; test suites and SDK-level assertions that compare the refusal body against AWS's text also fail against the emulator while passing against AWS.

Fix: the SSM input-validation message renderer — the component that formats a @pattern violation into the ValidationException message must interpolate the modeled pattern verbatim (anchors included) rather than a normalized or stripped form. The length clause in the same body is already correct, so only the pattern-clause formatting needs changing.

Traces: ssm-start-session-reason-length-bounds#task#2 (representative) and ssm-start-session-reason-length-bounds#task#3 in the same cluster.

Related: open issue 20261127T234429Z-ssm-validationexception-rendering-diverges-on-ten-document-tag.md describes this same validation-message-rendering family and even mentions StartSession, but the replay reports this cluster UNOWNED because that issue's replay pointer names the fixture without a step binding, so re-replaying it does not exercise this step. This issue carries the step-bound key.

## Evidence
Replay of simparity-wire-aws-v1, cluster service=ssm|StartSession|status=400->400|keys=$.message (verdict: mismatch, affected_count 2).

Step ssm-start-session-reason-length-bounds#task#2 — StartSession with a Reason longer than 256 characters:
  Expected (recorded AWS): HTTP 400, $.message = "2 validation errors detected: Value at 'reason' failed to satisfy constraint: Member must have length less than or equal to 256; Value at 'reason' failed to satisfy constraint: Member must satisfy regular expression pattern: ^.{1,256}$"
  Actual (emulator):       HTTP 400, $.message = "2 validation errors detected: Value at 'reason' failed to satisfy constraint: Member must have length less than or equal to 256; Value at 'reason' failed to satisfy constraint: Member must satisfy regular expression pattern: .{1,256}"

The status (400) and error code (ValidationException) agree; the sole difference is the pattern clause, which drops the ^ and $ anchors present in the modeled @pattern "^.{1,256}$". Same divergence at step task#3 of the same fixture.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Replay fixture ssm-start-session-reason-length-bounds and inspect step task#2: an ssm StartSession call whose Reason exceeds the modeled 256-character bound.
3. Diff the 400 response body's $.message against the recorded AWS body: the second clause reads "regular expression pattern: .{1,256}" instead of "regular expression pattern: ^.{1,256}$".
4. Step task#3 of the same fixture reproduces it identically.
