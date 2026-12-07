Issue-Source: trace-sweep-divergence
Issue-Trace: acc-memory-update-and-strategy-round-trip
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: acc-memory-update-and-strategy-round-trip bedrock-agentcore-control-memory-lifecycle bedrock-agentcore-control-catalog-list-evaluators
Issue-Shape-Id: com.amazonaws.bedrockagentcorecontrol#AmazonBedrockAgentCoreControl
Issue-Key: bedrock-agentcore-control|UpdateMemory|4xx->2xx|$.message
Issue-Key: bedrock-agentcore-control|UpdateMemory|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: bedrock-agentcore-control|UpdateMemory|4xx->2xx|status
Issue-Key: bedrock-agentcore-control|UpdateMemory|2xx->2xx|$.memory.eventExpiryDuration
Issue-Key: bedrock-agentcore-control|GetMemory|2xx->2xx|$.memory.extractionHealth
Issue-Key: bedrock-agentcore-control|GetMemory|2xx->2xx|$.memory.eventExpiryDuration
Issue-Key: bedrock-agentcore-control|GetMemory|2xx->2xx|$.memory.strategies[*].extractionHealth
Issue-Key: bedrock-agentcore-control|ListEvaluators|2xx->2xx|$.evaluators[*]
Issue-Commit: 8fe3b62eb8d27d559252a43021994f5a52e3f649

# bedrock-agentcore-control: 3 net-new causes — UpdateMemory skips the eventExpiryDuration ceiling, memory/strategy answers omit extractionHealth, and ListEvaluators serves an empty builtin catalog

> _Note: this issue was identified against the code base at commit `8fe3b62eb8d27d559252a43021994f5a52e3f649`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateMemory

## Description
Three distinct net-new divergences in the bedrock-agentcore-control memory and evaluator-catalog surfaces. A fixer must close ALL THREE before submitting; each is numbered below with its own fixture and step.

Cause 1 of 3: UpdateMemory accepts an eventExpiryDuration above the service's enforced ceiling instead of refusing it with ValidationException.
AWS: UpdateMemory (PUT /memories/{memoryId}/update, success 202) models eventExpiryDuration as Integer with @range min 3 max 3650 and declares ValidationException (httpError 400) (Smithy: UpdateMemory.eventExpiryDuration @range{min:3,max:3650}; error ValidationException -> 400). Recorded behavior shows the live service enforces a TIGHTER ceiling than the model: a value above the maximum is rejected with HTTP 400, error type ValidationException, and the standard AWS constraint message "<n> validation error detected: Value at '<memberName>' failed to satisfy constraint: Member must have value less than or equal to <max>" — here "1 validation error detected: Value at 'eventExpiryDuration' failed to satisfy constraint: Member must have value less than or equal to 365". Fixed text of that message is "<n> validation error detected: Value at '", "' failed to satisfy constraint: Member must have value less than or equal to "; the variable parts are the error count, the offending member name taken from the request ('eventExpiryDuration'), and the limit the service enforces for that member (365). The error type travels in the x-amzn-errortype response header as ValidationException.
Emulator: returns HTTP 202 with a normal UpdateMemory success payload. No 400, no $.message, no x-amzn-errortype header.
Why: a client that relies on AWS refusing an out-of-range retention window believes the update was applied and that its memory retains events for the requested period. Because the request is accepted, the client's error path (catching ValidationException and clamping or re-prompting) is never exercised, and the resource is left configured with a value AWS would never have stored.
Fix: UpdateMemory's input validation in the operation handler — add the range check for eventExpiryDuration against the service-enforced maximum and raise the modeled ValidationException (400) with the constraint message above, before any state mutation.
Traces: acc-memory-update-and-strategy-round-trip#task#7 (expected 400 ValidationException, got 202). The same missing check surfaces again as a state divergence at acc-memory-update-and-strategy-round-trip#task#8, where the UpdateMemory response echoes the rejected value in $.memory.eventExpiryDuration (expected the previously stored value, 60, because AWS refused the update; got the out-of-range value, 366) — AWS leaves the stored retention untouched when it rejects the request, so the accepted write also corrupts the persisted memory record.

Cause 2 of 3: the Memory representation returned by GetMemory and UpdateMemory omits extractionHealth, both on the memory and on each element of strategies.
AWS: recorded behavior only — the on-disk Smithy model's Memory shape (and its MemoryStrategy elements) do not declare an extractionHealth member, so the model says nothing about it, but every recorded GetMemory response carries $.memory.extractionHealth as a structure whose failedMemoryExtractionJobCount member is the number of failed extraction jobs (0 when none have failed), and each recorded strategy element carries its own extractionHealth with the same shape. Status is 200 in the recording; this is a response-shape divergence, not an error one.
Emulator: $.memory.extractionHealth is absent (got None), and $.memory.strategies[0].extractionHealth is absent as well. Status 200 otherwise matches.
Why: a client that reads the extraction health of a memory or of one of its strategies — to decide whether extraction is degraded before trusting retrieved records, or to surface a failed-job count — gets a missing field instead of a counter. Typed SDK clients see an unset optional and cannot distinguish "healthy, zero failures" from "the service did not report health", so health-gated logic silently takes the wrong branch.
Fix: the Memory/MemoryStrategy serializer and the memory state that backs it — carry a per-memory and per-strategy extraction-health record (failed extraction job count, zero on creation) and emit it on every operation that returns a Memory, so GetMemory and UpdateMemory agree.
Traces: acc-memory-update-and-strategy-round-trip#task#6 (GetMemory, $.memory.extractionHealth missing; also reproduced by bedrock-agentcore-control-memory-lifecycle#task#2) and acc-memory-update-and-strategy-round-trip#task#9 (GetMemory, both $.memory.extractionHealth and $.memory.strategies[0].extractionHealth missing; that step additionally shows the Cause 1 state corruption, eventExpiryDuration 366 where AWS still reports 60).

Cause 3 of 3: ListEvaluators returns an empty evaluators list — the service-owned builtin evaluator catalog is not seeded.
AWS: ListEvaluators (POST /evaluators, 200) returns evaluators as a REQUIRED EvaluatorSummaryList (Smithy: ListEvaluators.output.evaluators required, paginated items=evaluators, nextToken/maxResults @range 1..100). In a fresh account with no customer evaluators the list is NOT empty: the service always publishes its builtin, AWS-provided evaluators. Recorded behavior shows the catalog returned on an untouched account: each entry is an EvaluatorSummary with evaluatorType "Builtin", provider "AWS", status "ACTIVE", lockedForModification true, an account-less, region-less ARN of the documented builtin form arn:aws:bedrock-agentcore:::evaluator/Builtin.<Name> (Smithy: EvaluatorArn pattern permits exactly ^arn:aws[a-zA-Z-]*:bedrock-agentcore:::evaluator/(Builtin|ThirdParty)\\.[a-zA-Z0-9._-]+$), an evaluatorId and evaluatorName equal to that Builtin.<Name> token, a level (e.g. TRACE), createdAt/updatedAt timestamps, and a description. The recording asserts a full catalog of 31 such entries, including Builtin.Correctness, Builtin.Faithfulness, Builtin.Helpfulness and Builtin.ResponseRelevance. The individual ARNs, names, descriptions and timestamps of that catalog are the requirement in kind — a fixed set of AWS-owned builtin evaluators present with no customer action — not one run's values; the per-entry timestamps in the recording are a fixed service-publication time, not a per-run clock read.
Emulator: 200 with no entries at all — $.evaluators[0] through $.evaluators[30] are all missing (got None), i.e. the required list is served empty.
Why: a client that enumerates evaluators to choose a builtin metric (correctness, faithfulness, helpfulness, response relevance) for an online-evaluation configuration finds nothing to select, so evaluator-driven workflows cannot be configured at all against the emulator; code that assumes the builtin catalog exists either fails on an empty choice list or falls through to creating a custom evaluator it should not need. Paginating the catalog is likewise untestable.
Fix: the ListEvaluators handler and the evaluator state it reads — seed the service-owned builtin evaluator catalog at service initialization (AWS-provided, locked, ACTIVE, account-less Builtin.<Name> ARNs) and have ListEvaluators return those entries merged with customer-created evaluators, honoring maxResults/nextToken pagination.
Traces: bedrock-agentcore-control-catalog-list-evaluators#task#1.

None of these three is covered by an open issue: the replay reported no owner for any of these clusters. The nearest open bedrock-agentcore-control issues are about different surfaces — 20261207T044831Z-bedrock-agentcore-control-cloudformation-3-net-new-causes.md and 20261206T063012Z-bedrock-agentcore-control-cloudformation-ref-and-fn-getatt.md concern CreateEvaluator input validation and CloudFormation Ref/GetAtt of AWS::BedrockAgentCore::Evaluator (not the builtin catalog ListEvaluators serves), and 20261127T140224Z-bedrock-agentcore-10-net-new-memory-identity-runtime.md is filed against the bedrock-agentcore data plane (memory records/namespaces), not the control-plane Memory resource representation or its update validation.

## Evidence
Replay of trace set simparity-wire-aws-v1 (58 fixtures, 298 steps, 280 passed, score 94.0%, emulator_up=true, bootstrap_signal=false).

Cause 1 — UpdateMemory, fixture acc-memory-update-and-strategy-round-trip step task#7:
  expected status 400, actual 202
  $.message: expected "1 validation error detected: Value at 'eventExpiryDuration' failed to satisfy constraint: Member must have value less than or equal to 365", actual missing (None)
  $headers.x-amzn-errortype: expected a shaped error type (ValidationException), actual missing (None)
Cause 1 (state consequence) — UpdateMemory, same fixture step task#8:
  $.memory.eventExpiryDuration: expected 60 (prior stored value, AWS having refused the update), actual 366

Cause 2 — GetMemory, fixture acc-memory-update-and-strategy-round-trip step task#6 (also bedrock-agentcore-control-memory-lifecycle#task#2):
  $.memory.extractionHealth: expected {"failedMemoryExtractionJobCount": 0}, actual missing (None); status 200 both sides
Cause 2 — GetMemory, same fixture step task#9:
  $.memory.extractionHealth: expected {"failedMemoryExtractionJobCount": 0}, actual missing (None)
  $.memory.strategies[0].extractionHealth: expected {"failedMemoryExtractionJobCount": 0}, actual missing (None)
  (plus $.memory.eventExpiryDuration expected 60, actual 366 — Cause 1)

Cause 3 — ListEvaluators, fixture bedrock-agentcore-control-catalog-list-evaluators step task#1:
  status 200 both sides, but $.evaluators[0]..$.evaluators[30] all missing (actual None). Expected entries include
    {evaluatorId: "Builtin.Correctness", evaluatorName: "Builtin.Correctness", evaluatorArn: "arn:aws:bedrock-agentcore:::evaluator/Builtin.Correctness", evaluatorType: "Builtin", provider: "AWS", level: "TRACE", status: "ACTIVE", lockedForModification: true, description: "Response Quality Metric. Evaluates whether the information in the agent's response is factually accurate"}
  and the same shape for Builtin.Faithfulness, Builtin.Helpfulness, Builtin.ResponseRelevance and 27 further builtins.

Model evidence (smithy_query on services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/smithy-model/com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol.json):
  UpdateMemory: http PUT /memories/{memoryId}/update code 202; input eventExpiryDuration Integer @range{min:3,max:3650}; errors include ValidationException (400). The 365 ceiling the recording shows is recorded behavior only, tighter than the model's range.
  GetMemory: http GET /memories/{memoryId}/details code 200; output memory required -> Memory. Memory shape declares arn/id/name/eventExpiryDuration/status/createdAt/updatedAt/strategies/... and NO extractionHealth member — so extractionHealth is recorded behavior only.
  ListEvaluators: http POST /evaluators code 200; output evaluators REQUIRED EvaluatorSummaryList, paginated(items=evaluators, inputToken/outputToken=nextToken, pageSize=maxResults); EvaluatorArn pattern explicitly admits ^arn:aws[a-zA-Z-]*:bedrock-agentcore:::evaluator/(Builtin|ThirdParty)\\.[a-zA-Z0-9._-]+$, i.e. account-less builtin evaluator ARNs.

## Steps to Reproduce
Replay the simparity-wire-aws-v1 wire corpus against the emulator built from this checkout; all four fixture steps below diverge.

Cause 1 (acc-memory-update-and-strategy-round-trip, task#7 then task#8):
  1. CreateMemory, then wait for the memory to be usable; note its eventExpiryDuration (60 in the fixture).
  2. UpdateMemory on that memoryId with eventExpiryDuration above the service-enforced ceiling (366 > 365).
     Expect HTTP 400, x-amzn-errortype: ValidationException, message "1 validation error detected: Value at 'eventExpiryDuration' failed to satisfy constraint: Member must have value less than or equal to 365".
     Emulator answers HTTP 202 with a success body.
  3. Inspect $.memory.eventExpiryDuration in that UpdateMemory response: AWS still reports the prior stored value (60); the emulator reports 366.

Cause 2 (acc-memory-update-and-strategy-round-trip task#6 and task#9; also bedrock-agentcore-control-memory-lifecycle task#2):
  4. GetMemory on the memoryId (view=full) and read $.memory.extractionHealth — AWS returns {"failedMemoryExtractionJobCount": 0}; the emulator omits the member.
  5. Add/keep at least one memory strategy, GetMemory again and read $.memory.strategies[0].extractionHealth — AWS returns the same structure per strategy; the emulator omits it.

Cause 3 (bedrock-agentcore-control-catalog-list-evaluators, task#1):
  6. On a fresh account with no customer evaluators, call ListEvaluators (POST /evaluators).
     AWS returns 200 with the AWS-owned builtin catalog (31 entries in the recording: Builtin.Correctness, Builtin.Faithfulness, Builtin.Helpfulness, Builtin.ResponseRelevance, ...), each evaluatorType=Builtin, provider=AWS, status=ACTIVE, lockedForModification=true, evaluatorArn arn:aws:bedrock-agentcore:::evaluator/Builtin.<Name>.
     The emulator returns 200 with an empty evaluators list.
