Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue.get-statement-nonexistent-rejected
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue.get-statement-nonexistent-rejected|_retry_get_statement_error#11|Timeout|time.sleep(interval_s)
Issue-Commit: bc83987fcdf03d7311a2589b04471b3215da6fcf

# glue: REOPENS 20261121T093122Z-glue-the-getstatement-refusal-check-on-an-interactive.md — the interactive-session GetStatement refusal check still reaches no verdict; the CreateSession -> READY -> RunStatement -> GetStatement sequence does not complete inside the budget

> _Note: this issue was identified against the code base at commit `bc83987fcdf03d7311a2589b04471b3215da6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetStatement

## Description
REOPENS 20261121T093122Z-glue-the-getstatement-refusal-check-on-an-interactive.md: its fix left this check reaching no verdict — the replay detail is still byte-for-byte `Error: Check timed out after 60.0s` for the same check id.

Cause 1 of 1: the Glue interactive-session statement flow does not complete inside the per-check budget, so the modeled GetStatement refusal for a statement id the session never issued is never graded. Failing check: glue.get-statement-nonexistent-rejected (verdict: mismatch, detail `Error: Check timed out after 60.0s`).

AWS: the flow is five plain Glue session calls, each of which answers promptly on real AWS. Smithy (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json):
  * CreateSession(Id, Role, Command={Name: glueetl, PythonVersion: 3}, GlueVersion, Timeout, IdleTimeout, Tags) -> 200 with `Session`; a role Glue can assume is accepted (InvalidInputException is reserved for a role Glue cannot assume), and the session then leaves PROVISIONING so GetSession reports Session.Status == "READY".
  * RunStatement(SessionId, Code) -> 200 with `Id`, and that statement then reaches a terminal StatementState (AVAILABLE, else ERROR) readable through GetStatement.
  * GetStatement(SessionId, Id) for an Id the session minted -> 200 with `Statement`, Statement.Id equal to the requested Id.
  * GetStatement(SessionId, Id) for an Id this session never issued but lying inside the session's own id space -> HTTP 400 `IllegalSessionStateException` (NOT EntityNotFoundException; GetStatement models AccessDeniedException, EntityNotFoundException, IllegalSessionStateException, InvalidInputException, OperationTimeoutException, InternalServiceException). Its message is this refusal's fixed text and has NO variable part: `Illegal Session Status` — neither the session id nor the statement id appears in it.
  * DeleteSession(Id) -> 200, after which GetSession(Id) is refused 400 EntityNotFoundException.
Emulator: the replay reports `Error: Check timed out after 60.0s`; the check never reached a verdict, so none of the five answers above was observed. The final refusal's classification IS present in the handler (services/service-com-amazonaws-glue-awsglue/src/ops/get_statement.rs serves IllegalSessionStateException with the fixed `Illegal Session Status` text for an id inside `SessionEntry::statement_id_in_live_space`, and EntityNotFoundException outside it), so what diverges is that the sequence does not progress far enough inside the budget for any of it to be graded. Hypothesis (neither the model nor the recording states where the stall is; the replay detail carries no frame): the budget is spent inside one of the flow's bounded waits — (a) CreateSession refused InvalidInputException for the freshly created glue.amazonaws.com-trusted role, which the client retries every 5 s (`crate::state::glue_role_is_unassumable` never converging to assumable), (b) the session never leaving PROVISIONING for READY so the 5 s GetSession poll never ends, (c) the statement RunStatement minted never settling into AVAILABLE/ERROR so the 3 s GetStatement poll never ends, or (d) the bounded refusal poll at the end never getting enough remaining wall clock to return. The prior issue's recorded replay key placed the expiry inside that last bounded refusal poll (`_retry_get_statement_error`), so a fixer should replay the check and watch which call is being re-issued when the budget expires before changing anything, and should confirm the sequence completes well inside the budget rather than only that the final refusal is classified correctly — that classification was already present when the prior issue was closed.
Why: a client using Glue interactive sessions — notebooks, the Glue sessions CLI/SDK, any driver that creates a session, waits for READY, runs a cell and reads the statement back — hangs instead of progressing, and never observes the refusal that tells it a statement id belongs to no statement of the session. Code that retries or waits cannot recover, because nothing it waits for ever arrives.
Fix: the interactive-session flow handlers and the state that advances them — CreateSession's role-assumability gate (services/service-com-amazonaws-glue-awsglue/src/ops/create_session.rs), the session status settle GetSession reads, and the statement execution/settle path behind RunStatement/GetStatement in the service's session state. Every call in the sequence must answer promptly, the session must reach READY, the statement must reach a terminal state, and GetStatement must then serve both the 200 echo and the 400 IllegalSessionStateException `Illegal Session Status` refusal, with the whole sequence completing inside the suite's per-check budget.
Traces: glue.get-statement-nonexistent-rejected.

## Evidence
Failing check (verdict: mismatch): glue.get-statement-nonexistent-rejected
Replay output: `Error: Check timed out after 60.0s` — no assertion in the check body was reached.

Expected (real AWS, per the recording and the Smithy model): CreateSession 200 -> GetSession reports Status READY -> RunStatement 200 with Id -> GetStatement(SessionId, Id) 200 with Statement.Id == Id -> GetStatement(SessionId, Id+1) refused HTTP 400 IllegalSessionStateException with message exactly `Illegal Session Status` (fixed text, no variable parts) -> DeleteSession 200 and GetSession then 400 EntityNotFoundException. The sequence completes inside the suite's per-check budget.
Actual (emulator): `Error: Check timed out after 60.0s` — no status, error code or message was produced for any step of the sequence. Nothing in the flow waits on an external resource; only Glue's own session and statement progress is awaited.

Prior filing: 20261121T093122Z-glue-the-getstatement-refusal-check-on-an-interactive.md carried this identical check id and this identical replay detail and is marked fixed; the check still reaches no verdict, so the flow still does not complete.

## Steps to Reproduce
Boot the emulator and replay glue.get-statement-nonexistent-rejected from suite simparity-behavioral-aws-v1, or by hand:
1. iam.create_role with a trust policy allowing glue.amazonaws.com to sts:AssumeRole; attach arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole and arn:aws:iam::aws:policy/AmazonS3FullAccess.
2. glue.create_session(Id=<new id>, Role=<that role ARN>, Command={Name: 'glueetl', PythonVersion: '3'}, GlueVersion='5.0', Timeout=15, IdleTimeout=15).
3. Poll glue.get_session(Id=<id>) until Session.Status == 'READY'.
4. glue.run_statement(SessionId=<id>, Code='1 + 1'); poll glue.get_statement(SessionId=<id>, Id=<minted id>) until Statement.State is AVAILABLE or ERROR, and assert the 200 echoes the requested Id.
5. glue.get_statement(SessionId=<id>, Id=<minted id> + 1). AWS: HTTP 400 IllegalSessionStateException, message exactly `Illegal Session Status`.
6. glue.delete_session(Id=<id>), then glue.get_session(Id=<id>). AWS: HTTP 400 EntityNotFoundException.
Observed: the sequence does not complete — the check is killed at 60 s with no verdict, so neither step 5's refusal nor step 6's post-delete miss is ever graded.
